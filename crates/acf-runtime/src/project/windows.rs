//! Handle-relative project I/O on local NTFS. Never traverse reparse points
//! or treat a short-name alias as an authorized source.
use super::{
    DECLARATION_NAME, LIMIT, Node, RestoreTarget, STATUS_SUMMARY_NAME, io, read_text, validate_path,
};
use crate::winfs::{self, DIR_ACCESS, check_dir, child, info, long_name};
use acf_core::{Result, err};
use std::{
    env,
    fs::File,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    },
    Win32::{
        Foundation::ERROR_CANT_ACCESS_FILE,
        Storage::FileSystem::{DELETE, FILE_GENERIC_READ, FILE_READ_ATTRIBUTES},
    },
};

pub struct Project {
    pub root: PathBuf,
    pub identity: String,
    dirs: Vec<File>,
}

impl Project {
    pub fn open(path: &Path) -> Result<Self> {
        let absolute;
        let path = if path.is_absolute() {
            path
        } else {
            if path.has_root()
                || path
                    .components()
                    .any(|part| matches!(part, Component::Prefix(_) | Component::ParentDir))
            {
                return Err(err(
                    "invalid_path",
                    "Use an absolute drive path or relative project path",
                ));
            }
            absolute = env::current_dir().map_err(io)?.join(path);
            &absolute
        };
        let (drive, parts) = winfs::local_root(path).map_err(io)?;
        let mut dirs = vec![drive];
        for part in parts {
            let dir = child(
                dirs.last().unwrap(),
                part,
                DIR_ACCESS,
                FILE_OPEN,
                FILE_DIRECTORY_FILE,
                None,
            )
            .map_err(io)?;
            check_dir(&dir).map_err(io)?;
            dirs.push(dir);
        }
        let dir = dirs.last().unwrap();
        let root = winfs::final_path(dir).map_err(io)?;
        if root.to_str().is_none() {
            return Err(err("invalid_path", "Non-UTF-8 root unsupported"));
        }
        Ok(Self {
            root,
            identity: directory_id(dir)?,
            dirs,
        })
    }

    fn dir(&self) -> &File {
        self.dirs.last().unwrap()
    }

    pub fn regular_entry(&self, name: &str) -> Result<bool> {
        match child(
            self.dir(),
            name.as_ref(),
            FILE_READ_ATTRIBUTES,
            FILE_OPEN,
            0,
            None,
        ) {
            Ok(file) => Ok(winfs::is_regular(&info(&file).map_err(io)?)
                && long_name(&file, name.as_ref()).is_ok()),
            Err(e)
                if e.kind() == ErrorKind::NotFound
                    || e.raw_os_error() == Some(ERROR_CANT_ACCESS_FILE as i32) =>
            {
                Ok(false)
            }
            Err(e) => Err(io(e)),
        }
    }

    pub fn has_acf(&self) -> Result<bool> {
        entry_exists(self.dir(), ".acf")
    }

    pub(crate) fn read_raw(&self, path: &str, source: bool) -> Result<String> {
        let mut parent = self.dir();
        let mut dirs = Vec::new();
        let mut actual = Vec::new();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                let file = child(
                    parent,
                    part.as_ref(),
                    FILE_GENERIC_READ,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                    None,
                )
                .map_err(io)?;
                check_text_file(&file)?;
                actual.push(long_name(&file, part.as_ref()).map_err(io)?);
                if source && path != crate::routes::PATH {
                    // The authorization rules apply to the actual spelling too.
                    // The exact routes grant was already checked component by component.
                    let canonical: Vec<_> = actual.iter().map(|s| s.to_str().unwrap()).collect();
                    validate_path(&canonical.join("/"))?;
                }
                return read_text(file);
            }
            let dir = child(
                parent,
                part.as_ref(),
                DIR_ACCESS,
                FILE_OPEN,
                FILE_DIRECTORY_FILE,
                None,
            )
            .map_err(io)?;
            check_dir(&dir).map_err(io)?;
            actual.push(long_name(&dir, part.as_ref()).map_err(io)?);
            dirs.push(dir);
            parent = dirs.last().unwrap();
        }
        Err(err("invalid_path", "Empty path"))
    }

    pub(crate) fn replace_shared_note(
        &self,
        folder: &str,
        name: &str,
        node_id: Uuid,
        before: &str,
        after: &str,
    ) -> Result<()> {
        let open_dir = |parent, name: &str| {
            let dir = child(
                parent,
                name.as_ref(),
                DIR_ACCESS,
                FILE_OPEN,
                FILE_DIRECTORY_FILE,
                None,
            )
            .map_err(io)?;
            check_dir(&dir).map_err(io)?;
            long_name(&dir, name.as_ref()).map_err(io)?;
            Ok::<_, acf_core::Error>(dir)
        };
        let acf = open_dir(self.dir(), ".acf")?;
        let declaration = winfs::read_locked(&acf, "node.toml".as_ref()).map_err(io)?;
        check_text_file(&declaration)?;
        long_name(&declaration, "node.toml".as_ref()).map_err(io)?;
        if Node::parse(&read_text(&declaration)?)?.node_id != node_id {
            return Err(err("mount_conflict", "Node declaration changed"));
        }
        let knowledge = open_dir(&acf, "knowledge")?;
        let parent = open_dir(&knowledge, folder)?;
        let mut file = winfs::open_text_exclusive(&parent, name.as_ref(), false).map_err(io)?;
        check_text_file(&file)?;
        let actual = long_name(&file, name.as_ref()).map_err(io)?;
        validate_path(&format!(
            ".acf/knowledge/{folder}/{}",
            actual.to_str().unwrap()
        ))?;
        if read_text(&file)? != before {
            return Err(err("stale_preview", "Shared note changed; preview again"));
        }
        check_text_file(&file)?;
        super::replace_text(&mut file, before, after)
    }

    pub fn name_taken(&self, area: &str, folder: &str, name: &str) -> Result<bool> {
        let mut dirs = Vec::new();
        let mut parent = self.dir();
        for part in [".acf", area, folder] {
            let dir = match child(
                parent,
                part.as_ref(),
                DIR_ACCESS,
                FILE_OPEN,
                FILE_DIRECTORY_FILE,
                None,
            ) {
                Ok(dir) => dir,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(io(e)),
            };
            check_dir(&dir).map_err(io)?;
            long_name(&dir, part.as_ref()).map_err(io)?;
            dirs.push(dir);
            parent = dirs.last().unwrap();
        }
        entry_exists(parent, name)
    }

    pub fn publish(&self, area: &str, folder: &str, name: &str, body: &str) -> Result<()> {
        let mut dirs = Vec::new();
        let mut parent = self.dir();
        for (part, disposition) in [
            (".acf", FILE_OPEN),
            (area, FILE_OPEN_IF),
            (folder, FILE_OPEN_IF),
        ] {
            let dir = child(
                parent,
                part.as_ref(),
                DIR_ACCESS,
                disposition,
                FILE_DIRECTORY_FILE,
                None,
            )
            .map_err(io)?;
            check_dir(&dir).map_err(io)?;
            long_name(&dir, part.as_ref()).map_err(io)?;
            dirs.push(dir);
            parent = dirs.last().unwrap();
        }
        Self::install_new(parent, name, body)
    }

    fn install_new(parent: &File, name: &str, body: &str) -> Result<()> {
        let temp = format!(".acf-tmp-{}", Uuid::new_v4());
        let mut file = new_file(parent, &temp)?;
        let result = (|| {
            file.write_all(body.as_bytes()).map_err(io)?;
            file.sync_all().map_err(io)?;
            winfs::rename_new(&file, name.as_ref()).map_err(|e| {
                if e.kind() == ErrorKind::AlreadyExists {
                    err(
                        "name_conflict",
                        "Target exists; review it or use distinct keywords",
                    )
                } else {
                    io(e)
                }
            })
        })();
        if result.is_err() {
            winfs::discard(&file);
        }
        result
    }

    pub(crate) fn instruction_name(&self) -> Result<Option<String>> {
        let name = "AGENTS.md".as_ref();
        match child(self.dir(), name, FILE_READ_ATTRIBUTES, FILE_OPEN, 0, None) {
            Ok(file) => {
                check_text_file(&file)?;
                Ok(Some(
                    long_name(&file, name)
                        .map_err(io)?
                        .into_string()
                        .map_err(|_| io("Invalid filename"))?,
                ))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io(e)),
        }
    }

    pub(crate) fn write_instructions(
        &self,
        name: &str,
        before: Option<&str>,
        after: Option<&str>,
    ) -> Result<()> {
        let Some(before) = before else {
            return Self::install_new(self.dir(), name, after.unwrap());
        };
        let mut file =
            winfs::open_text_exclusive(self.dir(), name.as_ref(), after.is_none()).map_err(io)?;
        check_text_file(&file)?;
        if long_name(&file, name.as_ref()).map_err(io)? != std::ffi::OsStr::new(name)
            || read_text(&file)? != before
        {
            return Err(err(
                "stale_preview",
                "Instruction file changed; preview again",
            ));
        }
        if let Some(after) = after {
            super::replace_text(&mut file, before, after)
        } else {
            winfs::delete_file(&file).map_err(io)
        }
    }

    // Keep both handles alive until apply finishes; the declaration cannot be
    // written or replaced while the summary is being installed.
    fn status_directory(&self, node_id: Uuid) -> Result<(File, File)> {
        let name = ".acf".as_ref();
        let dir = child(
            self.dir(),
            name,
            DIR_ACCESS,
            FILE_OPEN,
            FILE_DIRECTORY_FILE,
            None,
        )
        .map_err(io)?;
        check_dir(&dir).map_err(io)?;
        long_name(&dir, name).map_err(io)?;
        let node_name = "node.toml".as_ref();
        let node = winfs::read_locked(&dir, node_name).map_err(io)?;
        check_text_file(&node)?;
        long_name(&node, node_name).map_err(io)?;
        if Node::parse(&read_text(&node)?)?.node_id != node_id {
            return Err(err(
                "stale_preview",
                "Node declaration changed; preview again",
            ));
        }
        Ok((dir, node))
    }

    fn check_status_summary(file: &File) -> Result<()> {
        check_text_file(file)?;
        let name = STATUS_SUMMARY_NAME.as_ref();
        if long_name(file, name).map_err(io)? != name {
            return Err(err(
                "summary_conflict",
                "A case variant of status.local.md already exists",
            ));
        }
        Ok(())
    }

    pub(crate) fn read_status_summary(&self, node_id: Uuid) -> Result<Option<String>> {
        let (dir, _node) = self.status_directory(node_id)?;
        let name = STATUS_SUMMARY_NAME.as_ref();
        match child(
            &dir,
            name,
            FILE_GENERIC_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
            None,
        ) {
            Ok(file) => {
                Self::check_status_summary(&file)?;
                read_text(file).map(Some)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io(e)),
        }
    }

    pub(crate) fn write_status_summary(
        &self,
        node_id: Uuid,
        before: Option<&str>,
        after: &str,
    ) -> Result<()> {
        let (dir, _node) = self.status_directory(node_id)?;
        if let Some(before) = before {
            let name = STATUS_SUMMARY_NAME.as_ref();
            let mut file = winfs::open_text_exclusive(&dir, name, false).map_err(io)?;
            Self::check_status_summary(&file)?;
            if read_text(&file)? != before {
                return Err(err(
                    "stale_preview",
                    "Status summary changed; preview again",
                ));
            }
            super::replace_text(&mut file, before, after)
        } else {
            Self::install_new(&dir, STATUS_SUMMARY_NAME, after)
        }
    }

    fn recovery_dir(&self) -> Result<Option<(File, RestoreTarget)>> {
        let name = ".acf".as_ref();
        let dir = match child(
            self.dir(),
            name,
            DIR_ACCESS,
            FILE_OPEN,
            FILE_DIRECTORY_FILE,
            None,
        ) {
            Ok(dir) => dir,
            Err(e) if e.kind() == ErrorKind::NotFound && !self.has_acf()? => return Ok(None),
            Err(_) => {
                return Err(err(
                    "node_conflict",
                    ".acf is not an accessible, ordinary directory",
                ));
            }
        };
        check_dir(&dir).map_err(io)?;
        if long_name(&dir, name).map_err(io)? != name {
            return Err(err(
                "node_conflict",
                "A case variant of .acf already exists",
            ));
        }
        let target = RestoreTarget::ExistingDirectory(directory_id(&dir)?);
        Ok(Some((dir, target)))
    }

    pub(crate) fn missing_declaration_target(&self) -> Result<Option<RestoreTarget>> {
        let Some((dir, target)) = self.recovery_dir()? else {
            return Ok(Some(RestoreTarget::NewDirectory));
        };
        if entry_exists(&dir, DECLARATION_NAME)? {
            return Ok(None);
        }
        Ok(Some(target))
    }

    pub(crate) fn restore_declaration(&self, target: &RestoreTarget, node: &Node) -> Result<()> {
        let stale = || err("stale_preview", "Recovery target changed; preview again");
        match self.recovery_dir()? {
            None if *target == RestoreTarget::NewDirectory => self.install_declaration(node),
            Some((dir, current)) if current == *target => {
                if entry_exists(&dir, DECLARATION_NAME)? {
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

    fn install_declaration(&self, node: &Node) -> Result<()> {
        let stage = format!(".acf-init-{}", Uuid::new_v4());
        let dir = child(
            self.dir(),
            stage.as_ref(),
            DIR_ACCESS | DELETE,
            FILE_CREATE,
            FILE_DIRECTORY_FILE,
            None,
        )
        .map_err(io)?;
        let result = (|| {
            check_dir(&dir).map_err(io)?;
            let mut file = new_file(&dir, DECLARATION_NAME)?;
            if let Err(e) = file
                .write_all(node.render().as_bytes())
                .and_then(|()| file.sync_all())
            {
                winfs::discard(&file);
                return Err(io(e));
            }
            // NTFS can reject renaming a directory while a child is open.
            drop(file);
            if let Err(e) = winfs::rename_new(&dir, ".acf".as_ref()) {
                if let Ok(tmp) = child(
                    &dir,
                    DECLARATION_NAME.as_ref(),
                    DELETE,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                    None,
                ) {
                    winfs::discard(&tmp);
                }
                return Err(if e.kind() == ErrorKind::AlreadyExists {
                    err("node_conflict", ".acf already exists")
                } else {
                    io(e)
                });
            }
            Ok(())
        })();
        if result.is_err() {
            winfs::discard(&dir);
        }
        result
    }
}

fn directory_id(dir: &File) -> Result<String> {
    let m = info(dir).map_err(io)?;
    let index = (u64::from(m.nFileIndexHigh) << 32) | u64::from(m.nFileIndexLow);
    Ok(format!("{}:{index}", m.dwVolumeSerialNumber))
}

fn check_text_file(file: &File) -> Result<()> {
    let m = info(file).map_err(io)?;
    let size = (u64::from(m.nFileSizeHigh) << 32) | u64::from(m.nFileSizeLow);
    if !winfs::is_regular(&m) || m.nNumberOfLinks != 1 || size > LIMIT as u64 {
        return Err(err(
            "source_unavailable",
            "Source is not a bounded regular file",
        ));
    }
    Ok(())
}

fn entry_exists(dir: &File, name: &str) -> Result<bool> {
    match child(dir, name.as_ref(), FILE_READ_ATTRIBUTES, FILE_OPEN, 0, None) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) if e.raw_os_error() == Some(ERROR_CANT_ACCESS_FILE as i32) => Ok(true),
        Err(e) => Err(io(e)),
    }
}

fn new_file(dir: &File, name: &str) -> Result<File> {
    winfs::temp_file(dir, name.as_ref()).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn replace_rechecks_contents_and_requires_exclusive_access() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Project::open(tmp.path()).unwrap();
        let node = p.init().unwrap().node_id;
        p.publish("knowledge", "facts", "Report.md", "original")
            .unwrap();
        let path = tmp.path().join(".acf/knowledge/facts/Report.md");
        let before = fs::read_to_string(&path).unwrap();
        fs::write(&path, "concurrent edit").unwrap();
        let replace = |expected| p.replace_shared_note("facts", "Report.md", node, expected, "new");
        assert_eq!(replace(&before).unwrap_err().code, "stale_preview");
        let reader = File::open(&path).unwrap();
        assert_eq!(replace("concurrent edit").unwrap_err().code, "filesystem");
        drop(reader);
        assert_eq!(fs::read_to_string(&path).unwrap(), "concurrent edit");
        replace("concurrent edit").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn publish_never_replaces_a_case_variant() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Project::open(tmp.path()).unwrap();
        p.init().unwrap();
        p.publish("knowledge", "facts", "Report.md", "original")
            .unwrap();
        assert!(p.name_taken("knowledge", "facts", "report.md").unwrap());
        assert_eq!(
            p.publish("knowledge", "facts", "report.md", "replacement")
                .unwrap_err()
                .code,
            "name_conflict"
        );
        let folder = tmp.path().join(".acf").join("knowledge").join("facts");
        assert_eq!(
            fs::read_to_string(folder.join("Report.md")).unwrap(),
            "original"
        );
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }
}
