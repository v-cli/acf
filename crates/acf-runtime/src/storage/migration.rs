//! Copy known legacy user state without changing the source, project or grants.
use super::{Connection, Roots, io, normalize, open_with_timeout, overlaps, platform};
use acf_core::{Result, err, hash};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const LIMIT: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const REGISTRY: i64 = 0x41434652;
const STATE: i64 = 0x41434653;

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MigrationStatus {
    CustomPaths,
    NoLegacyData,
    DestinationExists,
    Ready {
        source: PathBuf,
        destination: PathBuf,
        files: usize,
        bytes: u64,
        preview_token: String,
    },
    Migrated {
        source: PathBuf,
        destination: PathBuf,
        files: usize,
        bytes: u64,
    },
}

pub struct Migration {
    source: PathBuf,
    destination: PathBuf,
    entries: Vec<Entry>,
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    app: Option<i64>,
    bytes: u64,
}

impl Migration {
    fn discover() -> Result<std::result::Result<Self, MigrationStatus>> {
        if std::env::var_os("ACF_DATA_HOME").is_some()
            || std::env::var_os("ACF_CACHE_HOME").is_some()
        {
            return Ok(Err(MigrationStatus::CustomPaths));
        }
        let roots = Roots::resolve()?;
        if exists(&roots.data)? {
            return Ok(Err(MigrationStatus::DestinationExists));
        }
        let source = dirs::data_local_dir()
            .ok_or_else(|| err("invalid_root", "Legacy platform data location unavailable"))?
            .join("v-cli")
            .join("acf");
        #[cfg(windows)]
        let source = source.join("data");
        let source = normalize(&source)?;
        let destination = roots.data;
        let install = std::env::current_exe().map_err(io)?;
        #[cfg(windows)]
        let install = install.canonicalize().map_err(io)?;
        if overlaps(&source, &destination)
            || overlaps(&source, &roots.cache)
            || install.parent().is_some_and(|bin| overlaps(bin, &source))
        {
            return Err(err(
                "invalid_root",
                "Legacy data, storage and installation directories must be disjoint",
            ));
        }
        if !exists(&source)? {
            return Ok(Err(MigrationStatus::NoLegacyData));
        }
        let entries = inventory(&source)?;
        if entries.is_empty() {
            return Ok(Err(MigrationStatus::NoLegacyData));
        }
        if !entries.iter().any(|e| e.app == Some(REGISTRY)) {
            return Err(err(
                "incompatible",
                "Legacy records have no registry; automatic migration refused",
            ));
        }
        Ok(Ok(Self {
            source,
            destination,
            entries,
        }))
    }

    pub fn preview() -> Result<MigrationStatus> {
        let plan = match Self::discover()? {
            Ok(plan) => plan,
            Err(status) => return Ok(status),
        };
        let issued = crate::App::preview_time(None)?;
        let token = plan.read_snapshot(&mut plan.open_inputs()?, None, issued)?;
        Ok(MigrationStatus::Ready {
            files: plan.entries.len(),
            bytes: plan.bytes(),
            preview_token: token,
            source: plan.source,
            destination: plan.destination,
        })
    }

    pub fn apply(expected: &str) -> Result<MigrationStatus> {
        let issued = crate::App::preview_time(Some(expected))?;
        Self::discover()?
            .map_err(|_| stale())?
            .apply_plan(expected, issued)
    }

    fn apply_plan(self, expected: &str, issued: i64) -> Result<MigrationStatus> {
        let plan = self;
        // Reject changed previews before creating staging files.
        if plan.read_snapshot(&mut plan.open_inputs()?, None, issued)? != expected {
            return Err(stale());
        }
        // Keep the raw inputs open until the SQLite locks are dropped. Closing a
        // separate descriptor for the same inode can release POSIX locks on Linux.
        let mut inputs = plan.open_inputs()?;
        let locks = plan.lock_inputs()?;
        let home = plan.destination.parent().unwrap();
        let dirs = platform::resource_dirs(home, home)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(".acf-migrate-");
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let staging = builder.tempdir_in(home).map_err(io)?;
        if plan.read_snapshot(&mut inputs, Some(staging.path()), issued)? != expected {
            return Err(stale());
        }
        plan.check_staged(staging.path())?;
        if inventory(&plan.source)? != plan.entries {
            return Err(stale());
        }
        platform::publish_resource(
            dirs.last().unwrap(),
            staging.path().file_name().unwrap(),
            "data",
        )
        .map_err(|e| {
            if exists(&plan.destination).unwrap_or(false) {
                stale()
            } else {
                io(e)
            }
        })?;
        drop(locks);
        drop(inputs);
        let _ = staging.keep();
        Ok(MigrationStatus::Migrated {
            files: plan.entries.len(),
            bytes: plan.bytes(),
            source: plan.source,
            destination: plan.destination,
        })
    }

    fn bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.bytes).sum()
    }

    fn open_inputs(&self) -> Result<Vec<File>> {
        self.entries.iter().map(|e| {
            let file = if e.app.is_some() {
                platform::prepare(&self.source, &self.source.join(&e.path), false)?.and_then(|p| p.file)
            } else {
                platform::read_backup(&self.source, e.path.file_name().unwrap().to_str().unwrap())?
            }.ok_or_else(stale)?;
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::MetadataExt;
                let m = file.metadata().map_err(io)?;
                if !m.is_file() || m.nlink() != 1 || m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o022 != 0 {
                    return Err(err("unsafe_storage", "Legacy files must be owned, regular, single-link files not writable by others"));
                }
            }
            Ok(file)
        }).collect()
    }

    fn lock_inputs(&self) -> Result<Vec<Connection>> {
        self.entries
            .iter()
            .filter_map(|e| Some((e, e.app?)))
            .map(|(e, app)| {
                let conn = database(&self.source, &e.path, app)?;
                // A shared read lock in DELETE-journal mode protects the on-disk pages.
                conn.execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;")
                    .map_err(super::db)?;
                Ok(conn)
            })
            .collect()
    }

    fn check_staged(&self, dest: &Path) -> Result<()> {
        for e in &self.entries {
            if let Some(app) = e.app {
                let db = database(dest, &e.path, app)?;
                let mut query = db.prepare("PRAGMA quick_check").map_err(super::db)?;
                let mut rows = query.query([]).map_err(super::db)?;
                let first: String = rows
                    .next()
                    .map_err(super::db)?
                    .ok_or_else(stale)?
                    .get(0)
                    .map_err(super::db)?;
                if first != "ok" || rows.next().map_err(super::db)?.is_some() {
                    return Err(err("database", "Staged database failed integrity check"));
                }
            }
        }
        Ok(())
    }

    fn read_snapshot(
        &self,
        inputs: &mut [File],
        dest: Option<&Path>,
        issued: i64,
    ) -> Result<String> {
        let mut hashes = Vec::new();
        for (file, e) in inputs.iter_mut().zip(&self.entries) {
            let mut out = if let Some(dir) = dest {
                let path = dir.join(&e.path);
                private_dirs(path.parent().unwrap())?;
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(target_os = "linux")]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                Some(options.open(path).map_err(io)?)
            } else {
                None
            };
            let mut reader = file.take(e.bytes + 1);
            let mut digester = Sha256::new();
            let mut total = 0;
            let mut buf = [0u8; 16384];
            loop {
                let n = reader.read(&mut buf).map_err(io)?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                digester.update(&buf[..n]);
                if let Some(out) = out.as_mut() {
                    out.write_all(&buf[..n]).map_err(io)?;
                }
            }
            if total != e.bytes {
                return Err(stale());
            }
            if let Some(out) = out {
                out.sync_all().map_err(io)?;
            }
            let digest = format!("{:x}", digester.finalize());
            if e.app.is_none() && e.path.file_stem().and_then(|s| s.to_str()) != Some(&digest) {
                return Err(err(
                    "incompatible",
                    "Legacy backup checksum does not match its filename",
                ));
            }
            hashes.push((&e.path, digest));
        }
        if inventory(&self.source)? != self.entries {
            return Err(stale());
        }
        let content = serde_json::to_vec(&(
            "acf-legacy-data-v1",
            issued,
            &self.source,
            &self.destination,
            hashes,
        ))
        .map_err(io)?;
        Ok(format!("{issued}.{}", hash(&content)))
    }
}

fn database(base: &Path, relative: &Path, app: i64) -> Result<Connection> {
    open_with_timeout(
        base,
        &base.join(relative),
        false,
        false,
        app,
        "",
        Duration::ZERO,
    )?
    .ok_or_else(stale)
}
fn stale() -> acf_core::Error {
    err(
        "stale_preview",
        "Legacy storage or destination changed; preview the migration again",
    )
}
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(e)),
    }
}
fn private_dirs(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(io)
}

fn inventory(base: &Path) -> Result<Vec<Entry>> {
    fn walk(
        path: &Path,
        rel: &Path,
        out: &mut Vec<Entry>,
        total: &mut u64,
        count: &mut usize,
    ) -> Result<()> {
        let dir = fs::symlink_metadata(path).map_err(io)?;
        if !dir.file_type().is_dir() || normalize(path)? != path {
            return Err(err(
                "unsafe_storage",
                "Legacy storage requires ordinary directories",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            if dir.uid() != rustix::process::geteuid().as_raw() || dir.mode() & 0o077 != 0 {
                return Err(err(
                    "unsafe_storage",
                    "Legacy directories must be private to the current user",
                ));
            }
        }
        for entry in fs::read_dir(path).map_err(io)? {
            let entry = entry.map_err(io)?;
            *count += 1;
            if *count > MAX_ENTRIES {
                return Err(err("limit", "Legacy migration has too many entries"));
            }
            if rel.as_os_str().is_empty() && entry.file_name() == "release-notices" {
                continue;
            }
            let child = rel.join(entry.file_name());
            let parts = child
                .iter()
                .map(|s| s.to_str().unwrap_or_default())
                .collect::<Vec<_>>();
            let known_dir = match parts.as_slice() {
                ["nodes" | "backups"] => true,
                ["nodes", node] | ["nodes", node, "mounts"] => uuid(node),
                ["nodes", node, "mounts", mount] => uuid(node) && uuid(mount),
                _ => false,
            };
            if known_dir {
                walk(&entry.path(), &child, out, total, count)?;
                continue;
            }
            let app = match parts.as_slice() {
                ["registry.sqlite"] => Some(REGISTRY),
                ["nodes", node, "mounts", mount, "state.sqlite"] if uuid(node) && uuid(mount) => {
                    Some(STATE)
                }
                ["backups", name]
                    if name
                        .strip_suffix(".json")
                        .is_some_and(|id| super::backup_name(id).is_ok()) =>
                {
                    None
                }
                _ => {
                    return Err(err(
                        "incompatible",
                        "Legacy storage contains unrecognized entries or a SQLite sidecar; close other ACF sessions and inspect the source",
                    ));
                }
            };
            let stat = fs::symlink_metadata(entry.path()).map_err(io)?;
            if !stat.file_type().is_file() {
                return Err(err(
                    "unsafe_storage",
                    "Legacy records must be regular files",
                ));
            }
            let size = stat.len();
            if size > LIMIT
                || (app.is_none() && size > super::BACKUP_LIMIT as u64)
                || *total > LIMIT - size
            {
                return Err(err(
                    "limit",
                    "Legacy storage exceeds the migration size limit",
                ));
            }
            *total += size;
            out.push(Entry {
                path: child,
                app,
                bytes: size,
            });
        }
        Ok(())
    }
    let mut entries = Vec::new();
    walk(base, Path::new(""), &mut entries, &mut 0, &mut 0)?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn uuid(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_a_checked_copy_without_replacing_an_existing_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = normalize(&temp.path().join("old")).unwrap();
        let destination = normalize(&temp.path().join(".acf/data")).unwrap();
        platform::resource_dirs(&source, &source).unwrap();
        let registry = source.join("registry.sqlite");
        drop(
            super::super::open(
                &source,
                &registry,
                true,
                true,
                REGISTRY,
                "CREATE TABLE fixture(id INTEGER);",
            )
            .unwrap()
            .unwrap(),
        );
        let plan = || Migration {
            source: source.clone(),
            destination: destination.clone(),
            entries: inventory(&source).unwrap(),
        };
        let issued = crate::App::preview_time(None).unwrap();
        let token = plan()
            .read_snapshot(&mut plan().open_inputs().unwrap(), None, issued)
            .unwrap();
        assert!(matches!(
            plan().apply_plan(&token, issued).unwrap(),
            MigrationStatus::Migrated { files: 1, .. }
        ));
        assert_eq!(
            fs::read(&registry).unwrap(),
            fs::read(destination.join("registry.sqlite")).unwrap()
        );
        assert_eq!(
            plan().apply_plan(&token, issued).err().unwrap().code,
            "stale_preview"
        );
    }
}
