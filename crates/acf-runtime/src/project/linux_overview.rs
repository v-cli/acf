//! Create-only overview publication and read-only checks of fixed local snapshots.
use super::{
    DIR, File, MetadataExt, Mode, OFlags, Project, RenameFlags, STATUS_SUMMARY_NAME, Uuid, Write,
    fs, io,
};
use acf_core::{Result, err, hash};
use rustix::{io::Errno, process::geteuid};
use serde::Serialize;

pub(crate) const VIEW_PATH: &str = ".acf/local/overview.md";
const DIRECTORY: &str = "local";
const NAME: &str = "overview.md";
const VERSIONS: &str = "snapshots";
const CONFLICT: &str = "view_conflict";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
struct Identity(u64, u64);
impl Identity {
    fn of(m: &std::fs::Metadata) -> Self {
        Self(m.dev(), m.ino())
    }
}

#[derive(Serialize)]
pub(crate) struct ViewTarget {
    acf: Identity,
    local: Option<Identity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    versions: Option<Identity>,
    file: Option<(Identity, String)>,
}

fn stale() -> acf_core::Error {
    err("stale_preview", "Snapshot target changed; review again")
}

fn directory(parent: &File, name: &str, private: bool, code: &'static str) -> Result<Option<File>> {
    if !Project::exact_entry(parent, name, code)? {
        return Ok(None);
    }
    let dir: File = fs::openat(parent, name, DIR, Mode::empty())
        .map_err(|_| {
            err(
                code,
                "Snapshot parent is not an accessible ordinary directory",
            )
        })?
        .into();
    owner_access(&dir, if private { 0o077 } else { 0o022 }, code)?;
    Ok(Some(dir))
}

fn owner_access(file: &File, forbidden: u32, code: &'static str) -> Result<()> {
    let m = file.metadata().map_err(io)?;
    if m.uid() != geteuid().as_raw() || m.mode() & forbidden != 0 {
        return Err(err(code, "Snapshot target lacks owner-controlled access"));
    }
    Ok(())
}

fn check_named(parent: &File, name: &str, file: &File) -> Result<()> {
    let m = file.metadata().map_err(io)?;
    let current = fs::statat(parent, name, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(|_| stale())?;
    if m.dev() != current.st_dev || m.ino() != current.st_ino {
        return Err(stale());
    }
    Ok(())
}

fn read_snapshot_file(
    parent: &File,
    name: &str,
    forbidden: u32,
    code: &'static str,
) -> Result<Option<(Identity, String)>> {
    if !Project::exact_entry(parent, name, code)? {
        return Ok(None);
    }
    let conflict = || {
        err(
            code,
            "Snapshot is not a bounded, owner-controlled regular file",
        )
    };
    let entry = fs::statat(parent, name, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(|_| conflict())?;
    if fs::FileType::from_raw_mode(entry.st_mode) != fs::FileType::RegularFile
        || entry.st_nlink != 1
    {
        return Err(conflict());
    }
    let file: File = fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| conflict())?
    .into();
    let m = file.metadata().map_err(io)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.len() > super::LIMIT as u64
        || m.dev() != entry.st_dev
        || m.ino() != entry.st_ino
    {
        return Err(conflict());
    }
    owner_access(&file, forbidden, code)?;
    let text = super::read_text(&file).map_err(|_| conflict())?;
    let after = file.metadata().map_err(io)?;
    if after.nlink() != 1 || after.ctime() != m.ctime() || after.ctime_nsec() != m.ctime_nsec() {
        return Err(stale());
    }
    check_named(parent, name, &file)?;
    Ok(Some((Identity::of(&m), text)))
}

impl Project {
    fn check_snapshot_root(&self, code: &'static str) -> Result<()> {
        owner_access(&self.dir, 0o022, code)?;
        let current =
            fs::statat(fs::CWD, &self.root, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(|_| stale())?;
        let m = self.dir.metadata().map_err(io)?;
        if m.dev() != current.st_dev || m.ino() != current.st_ino {
            return Err(stale());
        }
        Ok(())
    }

    pub(crate) fn init_overview_target(&self, node_id: Option<Uuid>) -> Result<Option<ViewTarget>> {
        self.check_snapshot_root(CONFLICT)?;
        if let Some(id) = node_id {
            let (target, existing) = self.read_overview_target(id)?;
            if existing.is_some() {
                return Err(err(
                    CONFLICT,
                    "Initialization will not replace an existing overview",
                ));
            }
            return Ok(Some(target));
        }
        if Self::exact_entry(&self.dir, ".acf", CONFLICT)? {
            return Err(stale());
        }
        Ok(None)
    }

    pub(crate) fn new_init_overview_target(&self, node_id: Uuid) -> Result<ViewTarget> {
        let (target, _) = self.read_overview_target(node_id)?;
        if target.local.is_some() {
            return Err(stale());
        }
        Ok(target)
    }

    fn overview_directories(&self, node_id: Uuid) -> Result<(File, Option<File>)> {
        self.check_snapshot_root(CONFLICT)?;
        let acf = directory(&self.dir, ".acf", false, CONFLICT)?.ok_or_else(stale)?;
        self.check_status_directory(&acf, node_id)?;
        let local = directory(&acf, DIRECTORY, true, CONFLICT)?;
        Ok((acf, local))
    }

    pub(crate) fn read_overview_target(
        &self,
        node_id: Uuid,
    ) -> Result<(ViewTarget, Option<String>)> {
        self.read_view_target(node_id, None)
    }

    pub(crate) fn read_view_target(
        &self,
        node_id: Uuid,
        version_name: Option<&str>,
    ) -> Result<(ViewTarget, Option<String>)> {
        let (acf, local) = self.overview_directories(node_id)?;
        let mut target = ViewTarget {
            acf: Identity::of(&acf.metadata().map_err(io)?),
            local: None,
            versions: None,
            file: None,
        };
        let Some(local) = local else {
            return Ok((target, None));
        };
        check_named(&acf, DIRECTORY, &local)?;
        target.local = Some(Identity::of(&local.metadata().map_err(io)?));
        let versions = if version_name.is_some() {
            let Some(dir) = directory(&local, VERSIONS, true, CONFLICT)? else {
                return Ok((target, None));
            };
            target.versions = Some(Identity::of(&dir.metadata().map_err(io)?));
            Some(dir)
        } else {
            None
        };
        let found = read_snapshot_file(
            versions.as_ref().unwrap_or(&local),
            version_name.unwrap_or(NAME),
            0o077,
            CONFLICT,
        )?;
        if let Some(dir) = &versions {
            check_named(&local, VERSIONS, dir)?;
        }
        self.check_snapshot_root(CONFLICT)?;
        self.check_status_directory(&acf, node_id)?;
        check_named(&acf, DIRECTORY, &local)?;
        let text = found.map(|(id, text)| {
            target.file = Some((id, hash(text.as_bytes())));
            text
        });
        Ok((target, text))
    }

    pub(crate) fn read_status_review_target(
        &self,
        node_id: Uuid,
    ) -> Result<(ViewTarget, Option<String>)> {
        let code = "summary_conflict";
        self.check_snapshot_root(code)?;
        let acf = directory(&self.dir, ".acf", false, code)?.ok_or_else(stale)?;
        self.check_status_directory(&acf, node_id)?;
        let mut target = ViewTarget {
            acf: Identity::of(&acf.metadata().map_err(io)?),
            local: None,
            versions: None,
            file: None,
        };
        let found = read_snapshot_file(&acf, STATUS_SUMMARY_NAME, 0o022, code)?;
        self.check_snapshot_root(code)?;
        self.check_status_directory(&acf, node_id)?;
        let text = found.map(|(id, text)| {
            target.file = Some((id, hash(text.as_bytes())));
            text
        });
        Ok((target, text))
    }

    pub(crate) fn create_overview(
        &self,
        node_id: Uuid,
        target: &ViewTarget,
        body: &str,
    ) -> Result<()> {
        self.create_view_at(node_id, target, body, None, || Ok(()))
    }

    pub(crate) fn create_view_at(
        &self,
        node_id: Uuid,
        target: &ViewTarget,
        body: &str,
        version_name: Option<&str>,
        before_install: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let (acf, local) = self.overview_directories(node_id)?;
        let local_id = local
            .as_ref()
            .map(|d| d.metadata().map(|m| Identity::of(&m)))
            .transpose()
            .map_err(io)?;
        if target.acf != Identity::of(&acf.metadata().map_err(io)?)
            || target.local != local_id
            || target.file.is_some()
        {
            return Err(stale());
        }
        let versions = match (&local, version_name) {
            (Some(local), Some(_)) => directory(local, VERSIONS, true, CONFLICT)?,
            _ => None,
        };
        if versions
            .as_ref()
            .map(|d| d.metadata().map(|m| Identity::of(&m)))
            .transpose()
            .map_err(io)?
            != target.versions
        {
            return Err(stale());
        }
        let local = match local {
            Some(dir) => dir,
            None => {
                fs::mkdirat(&acf, DIRECTORY, Mode::from_raw_mode(0o700))
                    .map_err(|e| if e == Errno::EXIST { stale() } else { io(e) })?;
                let dir = directory(&acf, DIRECTORY, true, CONFLICT)?.ok_or_else(stale)?;
                acf.sync_all().map_err(io)?;
                dir
            }
        };
        let versions = if version_name.is_some() {
            Some(match versions {
                Some(dir) => dir,
                None => {
                    fs::mkdirat(&local, VERSIONS, Mode::from_raw_mode(0o700))
                        .map_err(|e| if e == Errno::EXIST { stale() } else { io(e) })?;
                    let dir = directory(&local, VERSIONS, true, CONFLICT)?.ok_or_else(stale)?;
                    local.sync_all().map_err(io)?;
                    dir
                }
            })
        } else {
            None
        };
        let parent = versions.as_ref().unwrap_or(&local);
        let name = version_name.unwrap_or(NAME);
        let temp = format!(".acf-tmp-{}", Uuid::new_v4());
        let mut file: File = fs::openat(
            parent,
            temp.as_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(io)?
        .into();
        let publish = (|| {
            owner_access(&file, 0o077, CONFLICT)?;
            file.write_all(body.as_bytes()).map_err(io)?;
            file.sync_all().map_err(io)?;
            self.check_snapshot_root(CONFLICT)?;
            self.check_status_directory(&acf, node_id)?;
            check_named(&acf, DIRECTORY, &local)?;
            owner_access(&acf, 0o022, CONFLICT)?;
            owner_access(&local, 0o077, CONFLICT)?;
            if let Some(dir) = &versions {
                owner_access(dir, 0o077, CONFLICT)?;
                if !Self::exact_entry(&local, VERSIONS, CONFLICT)? {
                    return Err(stale());
                }
                check_named(&local, VERSIONS, dir)?;
            }
            if !Self::exact_entry(&self.dir, ".acf", CONFLICT)?
                || !Self::exact_entry(&acf, DIRECTORY, CONFLICT)?
                || Self::exact_entry(parent, name, CONFLICT)?
                || file.metadata().map_err(io)?.nlink() != 1
            {
                return Err(stale());
            }
            check_named(parent, &temp, &file)?;
            before_install()?;
            fs::renameat_with(parent, temp.as_str(), parent, name, RenameFlags::NOREPLACE)
                .map_err(|e| if e == Errno::EXIST { stale() } else { io(e) })
        })();
        if let Err(error) = publish {
            if check_named(parent, &temp, &file).is_ok() {
                let _ = fs::unlinkat(parent, temp.as_str(), fs::AtFlags::empty());
            }
            return Err(error);
        }
        parent.sync_all().map_err(|_| err(
            "view_durability_unknown",
            "Overview was installed, but directory sync failed; inspect the target before retrying",
        ))
    }
}
