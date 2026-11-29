//! Linux project I/O is relative to open directory descriptors. Never follow a
//! project-provided symlink or open a special file for blocking I/O.
use acf_core::{Evidence, Grant, Result, err, hash};
use rustix::fs::{self, Mode, OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;
const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);
const LIMIT: usize = 128 * 1024;
fn io(e: impl std::fmt::Display) -> acf_core::Error {
    err("filesystem", format!("Project I/O: {e}"))
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub schema_version: u32,
    pub node_id: Uuid,
}
pub struct Project {
    pub root: PathBuf,
    dir: File,
    pub identity: String,
}
impl Project {
    pub fn open(path: &Path) -> Result<Self> {
        let root = path.canonicalize().map_err(io)?;
        if root.to_str().is_none() {
            return Err(err("invalid_path", "Non-UTF-8 root unsupported"));
        }
        let dir: File = fs::open(&root, DIR, Mode::empty()).map_err(io)?.into();
        let m = dir.metadata().map_err(io)?;
        Ok(Self {
            root,
            dir,
            identity: format!("{}:{}", m.dev(), m.ino()),
        })
    }
    pub fn regular_entry(&self, name: &str) -> Result<bool> {
        match fs::statat(&self.dir, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(m) => Ok(fs::FileType::from_raw_mode(m.st_mode) == fs::FileType::RegularFile),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(e) => Err(io(e)),
        }
    }
    pub fn has_acf(&self) -> Result<bool> {
        match fs::statat(&self.dir, ".acf", fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(e) => Err(io(e)),
        }
    }
    pub fn node(&self) -> Result<Option<Node>> {
        if !self.has_acf()? {
            return Ok(None);
        }
        let text = self.read_raw(".acf/node.toml").map_err(|_| {
            err(
                "node_conflict",
                "Existing .acf is not a readable Rust node; refusing takeover",
            )
        })?;
        let node: Node =
            toml::from_str(&text).map_err(|_| err("node_conflict", "Unknown node format"))?;
        if node.schema_version != 1 {
            return Err(err("incompatible", "Unsupported node schema"));
        }
        Ok(Some(node))
    }
    fn parent(&self, path: &str) -> Result<(File, String)> {
        let mut parts = path.split('/').peekable();
        let mut parent = self.dir.try_clone().map_err(io)?;
        while let Some(part) = parts.next() {
            if part.is_empty() || part == "." || part == ".." {
                return Err(err("invalid_path", "Expected normalized relative path"));
            }
            if parts.peek().is_none() {
                return Ok((parent, part.to_string()));
            }
            parent = fs::openat(&parent, part, DIR, Mode::empty())
                .map_err(io)?
                .into();
        }
        Err(err("invalid_path", "Empty path"))
    }
    fn read_raw(&self, path: &str) -> Result<String> {
        let (parent, name) = self.parent(path)?;
        let file: File = fs::openat(
            parent,
            name.as_str(),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io)?
        .into();
        let m = file.metadata().map_err(io)?;
        if !m.is_file() || m.nlink() != 1 || m.len() > LIMIT as u64 {
            return Err(err(
                "source_unavailable",
                "Source is not a bounded regular file",
            ));
        }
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
    pub fn source(&self, path: &str) -> Result<(String, Evidence)> {
        validate_path(path)?;
        let text = self.read_raw(path)?;
        let evidence = Evidence {
            path: path.into(),
            sha256: hash(text.as_bytes()),
        };
        Ok((text, evidence))
    }
    pub fn name_taken(&self, area: &str, folder: &str, name: &str) -> Result<bool> {
        let mut d = self.dir.try_clone().map_err(io)?;
        for part in [".acf", area, folder] {
            match fs::openat(&d, part, DIR, Mode::empty()) {
                Ok(fd) => d = fd.into(),
                Err(rustix::io::Errno::NOENT) => return Ok(false),
                Err(e) => return Err(io(e)),
            }
        }
        for entry in fs::Dir::read_from(&d).map_err(io)?.take(10001).enumerate() {
            let (i, entry) = entry;
            if i == 10000 {
                return Err(err("limit", "Too many sibling entries"));
            }
            if entry
                .map_err(io)?
                .file_name()
                .to_bytes()
                .eq_ignore_ascii_case(name.as_bytes())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Install a new Markdown record under fixed, descriptor-relative directories.
    pub fn publish(&self, area: &str, folder: &str, name: &str, body: &str) -> Result<()> {
        let acf: File = fs::openat(&self.dir, ".acf", DIR, Mode::empty())
            .map_err(io)?
            .into();
        let mut d = acf;
        for part in [area, folder] {
            match fs::mkdirat(&d, part, Mode::from_raw_mode(0o755)) {
                Ok(()) => d.sync_all().map_err(io)?,
                Err(rustix::io::Errno::EXIST) => (),
                Err(e) => return Err(io(e)),
            };
            d = fs::openat(&d, part, DIR, Mode::empty()).map_err(io)?.into();
        }
        let temp = format!(".acf-tmp-{}", Uuid::new_v4());
        let mut f: File = fs::openat(
            &d,
            temp.as_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY,
            Mode::from_raw_mode(0o644),
        )
        .map_err(io)?
        .into();
        let result = (|| {
            f.write_all(body.as_bytes()).map_err(io)?;
            f.sync_all().map_err(io)?;
            fs::renameat_with(&d, temp.as_str(), &d, name, RenameFlags::NOREPLACE).map_err(
                |e| {
                    if e == rustix::io::Errno::EXIST {
                        err(
                            "name_conflict",
                            "Target exists; review it or use distinct keywords",
                        )
                    } else {
                        io(e)
                    }
                },
            )?;
            d.sync_all().map_err(io)
        })();
        if result.is_err() {
            let _ = fs::unlinkat(&d, temp.as_str(), fs::AtFlags::empty());
        }
        result
    }
    /// Install a complete new declaration with one no-replace directory rename.
    pub fn init(&self) -> Result<Node> {
        if self.has_acf()? {
            return Err(err("node_conflict", ".acf already exists"));
        }
        let node = Node {
            schema_version: 1,
            node_id: Uuid::new_v4(),
        };
        let stage = format!(".acf-init-{}", Uuid::new_v4());
        fs::mkdirat(&self.dir, stage.as_str(), Mode::from_raw_mode(0o700)).map_err(io)?;
        let d: File = fs::openat(&self.dir, stage.as_str(), DIR, Mode::empty())
            .map_err(io)?
            .into();
        let outcome = (|| {
            let mut f: File = fs::openat(
                &d,
                "node.toml",
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o644),
            )
            .map_err(io)?
            .into();
            write!(f, "schema_version = 1\nnode_id = \"{}\"\n", node.node_id).map_err(io)?;
            f.sync_all().map_err(io)?;
            d.sync_all().map_err(io)?;
            fs::renameat_with(
                &self.dir,
                stage.as_str(),
                &self.dir,
                ".acf",
                RenameFlags::NOREPLACE,
            )
            .map_err(io)?;
            Ok(())
        })();
        if outcome.is_err() {
            let _ = fs::unlinkat(&d, "node.toml", fs::AtFlags::empty());
            let _ = fs::unlinkat(&self.dir, stage.as_str(), fs::AtFlags::REMOVEDIR);
        }
        outcome?;
        self.dir.sync_all().map_err(io)?;
        Ok(node)
    }
}
pub fn validate_path(p: &str) -> Result<()> {
    if p == crate::routes::PATH {
        return Ok(());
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
