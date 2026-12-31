use super::io;
use acf_core::{Result, err};
use rustix::{
    fs::{self as fd, Mode, OFlags, RenameFlags},
    io::Errno,
};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
};

pub fn normalize(p: &Path) -> Result<PathBuf> {
    if !p.is_absolute()
        || p.parent().is_none()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(err("invalid_root", "Use an absolute non-root storage path"));
    }
    for a in p.ancestors() {
        match fs::symlink_metadata(a) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(err(
                    "invalid_root",
                    "Symlinks in storage roots are unsupported",
                ));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(io(e)),
        }
    }
    Ok(p.to_owned())
}

pub fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub struct Prepared {
    pub file: Option<File>,
}

pub fn prepare(base: &Path, path: &Path, create: bool) -> Result<Option<Prepared>> {
    normalize(path)?;
    let exists = match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => true,
        Ok(_) => return Err(err("invalid_root", "Database path is not a regular file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io(e)),
    };
    if !exists && !create {
        return Ok(None);
    }
    let parent = path.parent().unwrap();
    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(io)?;
    }
    for a in parent.ancestors().take_while(|p| p.starts_with(base)) {
        let m = fs::metadata(a).map_err(io)?;
        if m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o077 != 0 {
            return Err(err(
                "unsafe_storage",
                "ACF data directories must be user-owned and mode 0700",
            ));
        }
    }
    let file = exists.then(|| File::open(path)).transpose().map_err(io)?;
    Ok(Some(Prepared { file }))
}

const BACKUP_DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) fn resource_dirs(base: &Path, dir: &Path) -> Result<Vec<File>> {
    let home = base.parent().expect("ACF home must have a parent");
    let mut parent: File = fd::open(home, BACKUP_DIR, Mode::empty())
        .map_err(io)?
        .into();
    let m = parent.metadata().map_err(io)?;
    if m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o022 != 0 {
        return Err(err(
            "unsafe_storage",
            "User home must not be writable by other users",
        ));
    }
    let mut dirs = Vec::new();
    let names = std::iter::once(base.file_name().unwrap())
        .chain((base != dir).then(|| dir.file_name().unwrap()));
    for name in names {
        match fd::mkdirat(&parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => (),
            Err(e) => return Err(io(e)),
        }
        let child: File = fd::openat(&parent, name, BACKUP_DIR, Mode::empty())
            .map_err(io)?
            .into();
        let m = child.metadata().map_err(io)?;
        if m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o077 != 0 {
            return Err(err(
                "unsafe_storage",
                "ACF resource directories must be private to the current user",
            ));
        }
        dirs.push(parent);
        parent = child;
    }
    dirs.push(parent);
    Ok(dirs)
}

pub(super) fn publish_resource(
    parent: &File,
    stage: &std::ffi::OsStr,
    name: &str,
) -> std::io::Result<()> {
    fd::renameat_with(parent, stage, parent, name, RenameFlags::NOREPLACE).map_err(Into::into)
}

fn check_private(file: &File, directory: bool) -> Result<()> {
    let m = file.metadata().map_err(io)?;
    if m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o077 != 0
        || (!directory && (!m.is_file() || m.nlink() != 1))
    {
        return Err(err(
            "unsafe_storage",
            "Backups require private user-owned directories and single-link files",
        ));
    }
    Ok(())
}

fn backup_dir(base: &Path, create: bool) -> Result<Option<File>> {
    normalize(base)?;
    let root: File = match fd::open(base, BACKUP_DIR, Mode::empty()) {
        Ok(f) => f.into(),
        Err(Errno::NOENT) if !create => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    check_private(&root, true)?;
    if create {
        match fd::mkdirat(&root, "backups", Mode::from_raw_mode(0o700)) {
            Ok(()) => root.sync_all().map_err(io)?,
            Err(Errno::EXIST) => (),
            Err(e) => return Err(io(e)),
        }
    }
    let dir: File = match fd::openat(&root, "backups", BACKUP_DIR, Mode::empty()) {
        Ok(f) => f.into(),
        Err(Errno::NOENT) if !create => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    check_private(&dir, true)?;
    Ok(Some(dir))
}

pub(super) fn read_backup(base: &Path, name: &str) -> Result<Option<File>> {
    let Some(dir) = backup_dir(base, false)? else {
        return Ok(None);
    };
    let f: File = match fd::openat(
        &dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(f) => f.into(),
        Err(Errno::NOENT) => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    check_private(&f, false)?;
    Ok(Some(f))
}

pub(super) fn write_backup(base: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let dir = backup_dir(base, true)?.expect("creation must return a directory");
    let tmp = format!(".acf-backup-{}", uuid::Uuid::new_v4());
    let mut file: File = fd::openat(
        &dir,
        tmp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )
    .map_err(io)?
    .into();
    let result = (|| {
        check_private(&file, false)?;
        file.write_all(bytes).map_err(io)?;
        file.sync_all().map_err(io)?;
        fd::renameat_with(&dir, tmp.as_str(), &dir, name, RenameFlags::NOREPLACE).map_err(|e| {
            if e == Errno::EXIST {
                err("name_conflict", "Backup already exists")
            } else {
                io(e)
            }
        })?;
        dir.sync_all().map_err(io)
    })();
    if result.is_err() {
        let _ = fd::unlinkat(&dir, tmp.as_str(), fd::AtFlags::empty());
    }
    result
}
