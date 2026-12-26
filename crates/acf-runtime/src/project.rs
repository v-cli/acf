//! Shared node declarations, source grants and text bounds. Filesystem access
//! is implemented separately for each supported platform.
#[cfg(target_os = "linux")]
mod btrfs;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::Project;
#[cfg(target_os = "linux")]
pub(crate) use linux::{VIEW_PATH, ViewTarget};
#[cfg(windows)]
pub use windows::Project;

use acf_core::{Evidence, Grant, Result, err, hash};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
use uuid::Uuid;

pub(crate) const LIMIT: usize = 128 * 1024;
pub(crate) const STATUS_SUMMARY_NAME: &str = "status.local.md";
pub(crate) const DECLARATION_NAME: &str = "node.toml";
pub(crate) const DECLARATION_PATH: &str = ".acf/node.toml";
const NODE_SCHEMA: u32 = 1;

#[derive(PartialEq, Eq, Serialize)]
pub(crate) enum RestoreTarget {
    NewDirectory,
    ExistingDirectory(String),
}
fn io(e: impl std::fmt::Display) -> acf_core::Error {
    err("filesystem", format!("Project I/O: {e}"))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub schema_version: u32,
    pub node_id: Uuid,
}

impl Node {
    pub(crate) fn declaration(node_id: Uuid) -> Self {
        Self {
            schema_version: NODE_SCHEMA,
            node_id,
        }
    }

    pub(crate) fn render(&self) -> String {
        format!(
            "schema_version = {}\nnode_id = \"{}\"\n",
            self.schema_version, self.node_id
        )
    }

    fn parse(text: &str) -> Result<Self> {
        let node: Self =
            toml::from_str(text).map_err(|_| err("node_conflict", "Unknown node format"))?;
        if node.schema_version != NODE_SCHEMA {
            return Err(err("incompatible", "Unsupported node schema"));
        }
        Ok(node)
    }
}

impl Project {
    pub fn node(&self) -> Result<Option<Node>> {
        if !self.has_acf()? {
            return Ok(None);
        }
        let text = self.read_raw(DECLARATION_PATH, false).map_err(|_| {
            err(
                "node_conflict",
                "Existing .acf is not a readable Rust node; refusing takeover",
            )
        })?;
        Node::parse(&text).map(Some)
    }

    pub fn source(&self, path: &str) -> Result<(String, Evidence)> {
        validate_path(path)?;
        let text = self.read_raw(path, true)?;
        let evidence = Evidence {
            path: path.into(),
            sha256: hash(text.as_bytes()),
        };
        Ok((text, evidence))
    }
}

// Preserve file metadata and restore the reviewed bytes on a reported write failure.
// The caller holds an exclusive (advisory on Linux) lock and has compared the bytes.
fn replace_text(file: &mut std::fs::File, before: &str, after: &str) -> Result<()> {
    use std::io::{Seek, Write};
    let mut put = |s: &str| -> std::io::Result<()> {
        file.rewind()?;
        file.write_all(s.as_bytes())?;
        file.set_len(s.len() as u64)?;
        file.sync_all()
    };
    if let Err(e) = put(after) {
        return Err(match put(before) {
            Ok(()) => io(format!("Write failed; original restored: {e}")),
            Err(restore) => io(format!("Write failed: {e}; restoration failed: {restore}")),
        });
    }
    Ok(())
}

fn read_text(file: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > LIMIT || bytes.contains(&0) {
        return Err(err(
            "source_unavailable",
            "Source exceeds limit or is not text",
        ));
    }
    String::from_utf8(bytes).map_err(|_| err("source_unavailable", "Source must be UTF-8"))
}

pub const DEFAULT_SOURCES: [&str; 3] = ["README.md", "docs/", ".docs/"];

pub fn directory_grant(path: &str) -> bool {
    matches!(path, "docs/" | ".docs/")
}

pub fn is_granted(grants: &[Grant], path: &str) -> bool {
    validate_path(path).is_ok()
        && grants
            .iter()
            .any(|g| g.path == path || (directory_grant(&g.path) && path.starts_with(&g.path)))
}

pub fn validate_path(p: &str) -> Result<()> {
    if p == crate::routes::PATH {
        return Ok(());
    }
    #[cfg(windows)]
    for part in p.split('/') {
        crate::winfs::component(part.as_ref()).map_err(|e| err("invalid_path", e.to_string()))?;
    }
    let low = p.to_lowercase();
    let parts: Vec<_> = low.split('/').collect();
    let ext = Path::new(&low).extension().and_then(|x| x.to_str());
    let ok_ext = matches!(
        ext,
        Some(
            "md" | "rs"
                | "toml"
                | "txt"
                | "py"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "json"
                | "qml"
                | "css"
                | "go"
                | "yaml"
                | "yml"
        )
    );
    let hidden_ok = p.starts_with(".docs/")
        || (parts.first() == Some(&".acf")
            && matches!(parts.get(1), Some(&"policy" | &"knowledge"))
            && ext == Some("md"));
    if !(ok_ext || p == "go.mod")
        || p.len() > 512
        || p.contains(['\\', ':'])
        || p.chars().any(char::is_control)
        || parts.iter().enumerate().any(|(i, x)| {
            x.is_empty()
                || (x.starts_with('.') && !(i == 0 && hidden_ok))
                || matches!(*x, "node_modules" | "target" | "credentials" | "secrets")
                || x.contains("credential")
                || x.contains("secret")
        })
    {
        return Err(err(
            "invalid_path",
            "Only explicit, project-relative text sources are allowed; hidden/credential paths are excluded",
        ));
    }
    Ok(())
}

pub fn grants(sources: &[String], rules: &[String]) -> Result<Vec<Grant>> {
    let mut m = std::collections::BTreeMap::new();
    for (s, required) in sources
        .iter()
        .map(|s| (s, false))
        .chain(rules.iter().map(|s| (s, true)))
    {
        if !required && directory_grant(s) {
            m.insert(s.clone(), false);
        } else {
            validate_path(s)?;
            m.insert(s.clone(), required);
        }
    }
    if m.len() > 32 {
        return Err(err("invalid_input", "Maximum 32 granted sources"));
    }
    Ok(m.into_iter()
        .map(|(path, required)| Grant { path, required })
        .collect())
}
