//! Shared node declarations, source grants and text bounds. Filesystem access
//! is implemented separately for each supported platform.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::Project;
#[cfg(windows)]
pub use windows::Project;

use acf_core::{Evidence, Grant, Result, err, hash};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
use uuid::Uuid;

pub(crate) const LIMIT: usize = 128 * 1024;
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
    fn parse(text: &str) -> Result<Self> {
        let node: Self =
            toml::from_str(text).map_err(|_| err("node_conflict", "Unknown node format"))?;
        if node.schema_version != 1 {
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
        let text = self.read_raw(".acf/node.toml", false).map_err(|_| {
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
    let hidden_ok = parts.first() == Some(&".acf")
        && matches!(parts.get(1), Some(&"policy" | &"knowledge"))
        && ext == Some("md");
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
        validate_path(s)?;
        m.insert(s.clone(), required);
    }
    if m.len() > 32 {
        return Err(err("invalid_input", "Maximum 32 granted sources"));
    }
    Ok(m.into_iter()
        .map(|(path, required)| Grant { path, required })
        .collect())
}
