//! Linux project I/O is relative to open directory descriptors. Never follow a
//! project-provided symlink or open a special file for blocking I/O.
use super::{DECLARATION_NAME, LIMIT, Node, RestoreTarget, STATUS_SUMMARY_NAME, io, read_text};
use acf_core::{Result, err};
use rustix::fs::{self, Mode, OFlags, RenameFlags};
use std::{
    fs::File,
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;
#[path = "linux_overview.rs"]
mod overview_view;
pub(crate) use overview_view::{VIEW_PATH, ViewTarget};

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);
pub struct Project {
    pub root: PathBuf,
    dir: File,
    pub identity: String,
    pub persistent_identity: Option<String>,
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
            persistent_identity: super::btrfs::identity(&dir),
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
    pub(crate) fn read_raw(&self, path: &str, _source: bool) -> Result<String> {
        let (parent, name) = self.parent(path)?;
        Self::read_project_text(&parent, &name)
    }
    fn read_project_text(parent: &File, name: &str) -> Result<String> {
        let file: File = fs::openat(
            parent,
            name,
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
        read_text(file)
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
        Self::install_new(&d, name, body)
    }

    fn install_new(d: &File, name: &str, body: &str) -> Result<()> {
        let temp = format!(".acf-tmp-{}", Uuid::new_v4());
        let mut f: File = fs::openat(
            d,
            temp.as_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY,
            Mode::from_raw_mode(0o644),
        )
        .map_err(io)?
        .into();
        let result = (|| {
            f.write_all(body.as_bytes()).map_err(io)?;
            f.sync_all().map_err(io)?;
            fs::renameat_with(d, temp.as_str(), d, name, RenameFlags::NOREPLACE).map_err(|e| {
                if e == rustix::io::Errno::EXIST {
                    err(
                        "name_conflict",
                        "Target exists; review it or use distinct keywords",
                    )
                } else {
                    io(e)
                }
            })?;
            d.sync_all().map_err(io)
        })();
        if result.is_err() {
            let _ = fs::unlinkat(d, temp.as_str(), fs::AtFlags::empty());
        }
        result
    }
    pub(crate) fn instruction_name(&self) -> Result<Option<String>> {
        let mut found = None;
        for entry in fs::Dir::read_from(&self.dir).map_err(io)? {
            let entry = entry.map_err(io)?;
            let bytes = entry.file_name().to_bytes();
            if bytes.eq_ignore_ascii_case(b"AGENTS.md") {
                if found.is_some() {
                    return Err(err(
                        "instructions_conflict",
                        "Multiple case variants of AGENTS.md; resolve the ambiguity first",
                    ));
                }
                found = Some(std::str::from_utf8(bytes).unwrap().to_owned());
            }
        }
        Ok(found)
    }

    pub(crate) fn write_instructions(
        &self,
        path: &str,
        before: Option<&str>,
        after: &str,
    ) -> Result<()> {
        let stale = || err("stale_preview", "Instruction file changed; preview again");
        if self.instruction_name()?.as_deref() != before.map(|_| path) {
            return Err(stale());
        }
        let Some(before) = before else {
            return Self::install_new(&self.dir, path, after);
        };
        let mut file = Self::lock_reviewed_text(&self.dir, path, before)?;
        super::replace_text(&mut file, before, after)
    }

    fn lock_reviewed_text(dir: &File, path: &str, before: &str) -> Result<File> {
        let stale = || err("stale_preview", "Project file changed; preview again");
        let file: File = fs::openat(
            dir,
            path,
            OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(io)?
        .into();
        fs::flock(&file, fs::FlockOperation::NonBlockingLockExclusive).map_err(io)?;
        let m = file.metadata().map_err(io)?;
        if !m.is_file() || m.nlink() != 1 || m.len() > LIMIT as u64 || read_text(&file)? != before {
            return Err(stale());
        }
        let name = fs::statat(dir, path, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
        if name.st_dev != m.dev() || name.st_ino != m.ino() || name.st_nlink != 1 {
            return Err(stale());
        }
        Ok(file)
    }

    fn check_status_directory(&self, dir: &File, node_id: Uuid) -> Result<()> {
        let m = dir.metadata().map_err(io)?;
        let name = fs::statat(&self.dir, ".acf", fs::AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
        if m.dev() != name.st_dev
            || m.ino() != name.st_ino
            || Node::parse(&Self::read_project_text(dir, "node.toml")?)?.node_id != node_id
        {
            return Err(err(
                "stale_preview",
                "Node declaration changed; preview again",
            ));
        }
        Ok(())
    }

    fn exact_entry(dir: &File, expected: &str, conflict: &'static str) -> Result<bool> {
        let mut found = false;
        for (i, entry) in fs::Dir::read_from(dir).map_err(io)?.take(10001).enumerate() {
            if i == 10000 {
                return Err(err("limit", "Too many sibling entries"));
            }
            let entry = entry.map_err(io)?;
            let bytes = entry.file_name().to_bytes();
            if bytes.eq_ignore_ascii_case(expected.as_bytes()) {
                if bytes != expected.as_bytes() {
                    return Err(err(
                        conflict,
                        format!("A case variant of {expected} already exists"),
                    ));
                }
                found = true;
            }
        }
        Ok(found)
    }

    pub(crate) fn read_status_summary(&self, node_id: Uuid) -> Result<Option<String>> {
        let dir: File = fs::openat(&self.dir, ".acf", DIR, Mode::empty())
            .map_err(io)?
            .into();
        self.check_status_directory(&dir, node_id)?;
        if Self::exact_entry(&dir, STATUS_SUMMARY_NAME, "summary_conflict")? {
            Ok(Some(Self::read_project_text(&dir, STATUS_SUMMARY_NAME)?))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn write_status_summary(
        &self,
        node_id: Uuid,
        before: Option<&str>,
        after: &str,
    ) -> Result<()> {
        let dir: File = fs::openat(&self.dir, ".acf", DIR, Mode::empty())
            .map_err(io)?
            .into();
        if Self::exact_entry(&dir, STATUS_SUMMARY_NAME, "summary_conflict")? != before.is_some() {
            return Err(err(
                "stale_preview",
                "Status summary changed; preview again",
            ));
        }
        if let Some(before) = before {
            let mut file = Self::lock_reviewed_text(&dir, STATUS_SUMMARY_NAME, before)?;
            self.check_status_directory(&dir, node_id)?;
            super::replace_text(&mut file, before, after)
        } else {
            self.check_status_directory(&dir, node_id)?;
            Self::install_new(&dir, STATUS_SUMMARY_NAME, after)
        }
    }

    fn recovery_dir(&self) -> Result<Option<(File, RestoreTarget)>> {
        if !Self::exact_entry(&self.dir, ".acf", "node_conflict")? {
            return Ok(None);
        }
        let dir: File = fs::openat(&self.dir, ".acf", DIR, Mode::empty())
            .map_err(|_| {
                err(
                    "node_conflict",
                    ".acf is not an accessible, ordinary directory",
                )
            })?
            .into();
        let m = dir.metadata().map_err(io)?;
        let target = RestoreTarget::ExistingDirectory(format!("{}:{}", m.dev(), m.ino()));
        Ok(Some((dir, target)))
    }

    pub(crate) fn missing_declaration_target(&self) -> Result<Option<RestoreTarget>> {
        let Some((dir, target)) = self.recovery_dir()? else {
            return Ok(Some(RestoreTarget::NewDirectory));
        };
        if Self::exact_entry(&dir, DECLARATION_NAME, "node_conflict")? {
            return Ok(None);
        }
        Ok(Some(target))
    }

    pub(crate) fn restore_declaration(&self, target: &RestoreTarget, node: &Node) -> Result<()> {
        let stale = || err("stale_preview", "Recovery target changed; preview again");
        let directory = self.recovery_dir()?;
        let root = self.dir.metadata().map_err(io)?;
        let named =
            fs::statat(fs::CWD, &self.root, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(|_| stale())?;
        if named.st_dev != root.dev() || named.st_ino != root.ino() {
            return Err(stale());
        }
        match directory {
            None if *target == RestoreTarget::NewDirectory => self.install_declaration(node),
            Some((dir, current)) if current == *target => {
                if Self::exact_entry(&dir, DECLARATION_NAME, "node_conflict")? {
                    return Err(stale());
                }
                let m = dir.metadata().map_err(io)?;
                let entry =
                    fs::statat(&self.dir, ".acf", fs::AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
                if entry.st_dev != m.dev() || entry.st_ino != m.ino() {
                    return Err(stale());
                }
                Self::install_new(&dir, DECLARATION_NAME, &node.render())
            }
            _ => Err(stale()),
        }
    }

    pub fn init(&self) -> Result<Node> {
        if self.has_acf()? {
            return Err(err("node_conflict", ".acf already exists"));
        }
        let node = Node::declaration(Uuid::new_v4());
        self.install_declaration(&node)?;
        Ok(node)
    }

    /// Install a complete new declaration with one no-replace directory rename.
    fn install_declaration(&self, node: &Node) -> Result<()> {
        let stage = format!(".acf-init-{}", Uuid::new_v4());
        fs::mkdirat(&self.dir, stage.as_str(), Mode::from_raw_mode(0o700)).map_err(io)?;
        let d: File = fs::openat(&self.dir, stage.as_str(), DIR, Mode::empty())
            .map_err(io)?
            .into();
        let outcome = (|| {
            let mut f: File = fs::openat(
                &d,
                DECLARATION_NAME,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o644),
            )
            .map_err(io)?
            .into();
            f.write_all(node.render().as_bytes()).map_err(io)?;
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
            let _ = fs::unlinkat(&d, DECLARATION_NAME, fs::AtFlags::empty());
            let _ = fs::unlinkat(&self.dir, stage.as_str(), fs::AtFlags::REMOVEDIR);
        }
        outcome?;
        self.dir.sync_all().map_err(io)
    }
}
