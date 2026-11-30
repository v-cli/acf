use super::io;
use acf_core::{Result, err};
use std::{
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
};

pub fn defaults() -> (Option<PathBuf>, Option<PathBuf>) {
    (
        dirs::data_local_dir().map(|p| p.join("v-cli/acf")),
        dirs::cache_dir().map(|p| p.join("v-cli/acf")),
    )
}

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
