//! User-owned state, disjoint from both the project and disposable cache.
use crate::project::Project;
use acf_core::{Grant, Result, Scope, err};
use rusqlite::{Connection, OpenFlags as F, OptionalExtension, params};
use serde::Serialize;
use std::{
    env, fs,
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
fn io(e: impl std::fmt::Display) -> acf_core::Error {
    err("local_storage", format!("Local storage: {e}"))
}
pub fn db(e: rusqlite::Error) -> acf_core::Error {
    err("database", format!("Local database: {e}"))
}
fn clean(p: &Path) -> Result<()> {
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
    Ok(())
}
fn root(var: &str, platform: Option<PathBuf>) -> Result<(PathBuf, &'static str)> {
    let (p, from) = if let Some(v) = env::var_os(var) {
        (PathBuf::from(v), "environment")
    } else {
        (
            platform
                .ok_or_else(|| err("invalid_root", "Platform home unavailable"))?
                .join("v-cli/acf"),
            "platform",
        )
    };
    clean(&p)?;
    Ok((p, from))
}
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
#[derive(Serialize)]
pub struct Roots {
    pub data: PathBuf,
    pub data_source: &'static str,
    pub cache: PathBuf,
    pub cache_source: &'static str,
}
impl Roots {
    pub fn resolve() -> Result<Self> {
        let (data, data_source) = root("ACF_DATA_HOME", dirs::data_local_dir())?;
        let (cache, cache_source) = root("ACF_CACHE_HOME", dirs::cache_dir())?;
        if overlaps(&data, &cache) {
            return Err(err("invalid_root", "Data and cache roots must be disjoint"));
        }
        let exe = env::current_exe().map_err(io)?;
        if exe
            .parent()
            .is_some_and(|bin| overlaps(bin, &data) || overlaps(bin, &cache))
        {
            return Err(err(
                "invalid_root",
                "Do not store state in the binary directory",
            ));
        }
        Ok(Self {
            data,
            data_source,
            cache,
            cache_source,
        })
    }
    pub fn check_project(&self, p: &Project) -> Result<()> {
        if overlaps(&p.root, &self.data) || overlaps(&p.root, &self.cache) {
            return Err(err(
                "invalid_root",
                "Project, data and cache roots must be disjoint",
            ));
        }
        Ok(())
    }
    pub fn registry(&self, write: bool, create: bool) -> Result<Option<Connection>> {
        open(
            &self.data,
            &self.data.join("registry.sqlite"),
            write,
            create,
            0x41434652,
            REGISTRY,
        )
    }
    pub fn index(&self, s: &Scope, write: bool) -> Result<Option<Connection>> {
        let file = self
            .cache
            .join("mounts")
            .join(s.mount_id.to_string())
            .join("index.sqlite");
        open(
            &self.cache,
            &file,
            write,
            write,
            0x41434649,
            "CREATE TABLE sources(path TEXT PRIMARY KEY,sha TEXT NOT NULL);",
        )
    }
    pub fn state(&self, s: &Scope, write: bool, create: bool) -> Result<Option<Connection>> {
        let dir = self
            .data
            .join("nodes")
            .join(s.node_id.to_string())
            .join("mounts")
            .join(s.mount_id.to_string());
        open(
            &self.data,
            &dir.join("state.sqlite"),
            write,
            create,
            0x41434653,
            STATE,
        )
    }
}
const REGISTRY: &str = "CREATE TABLE mounts(path TEXT PRIMARY KEY, identity TEXT NOT NULL,node TEXT NOT NULL,mount TEXT UNIQUE NOT NULL, external INTEGER NOT NULL,active INTEGER NOT NULL, grants TEXT NOT NULL);";
const STATE: &str = "CREATE TABLE records(kind TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,updated TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(kind,id));";
fn open(
    base: &Path,
    path: &Path,
    write: bool,
    create: bool,
    app: i64,
    schema: &str,
) -> Result<Option<Connection>> {
    clean(path)?;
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
    // Opening a WAL database even read-only can materialize -shm/-wal. Reject
    // unknown or replaced databases before asking SQLite to inspect any pages.
    if exists {
        let mut header = [0u8; 100];
        let mut file = fs::File::open(path).map_err(io)?;
        file.read_exact(&mut header)
            .map_err(|_| err("incompatible", "Truncated SQLite header"))?;
        if &header[..16] != b"SQLite format 3\0"
            || header[18..20] != [1, 1]
            || header[68..72] != (app as u32).to_be_bytes()
        {
            return Err(err(
                "incompatible",
                "Unrecognized SQLite header or unsupported WAL mode",
            ));
        }
    }
    let flags = if write {
        F::SQLITE_OPEN_READ_WRITE
            | if create {
                F::SQLITE_OPEN_CREATE
            } else {
                F::empty()
            }
    } else {
        F::SQLITE_OPEN_READ_ONLY
    };
    let c = Connection::open_with_flags(path, flags | F::SQLITE_OPEN_NOFOLLOW).map_err(db)?;
    c.busy_timeout(Duration::from_secs(3)).map_err(db)?;
    c.execute_batch("PRAGMA trusted_schema=OFF;").map_err(db)?;
    if create && !exists {
        c.execute_batch("BEGIN IMMEDIATE").map_err(db)?;
        let id: i64 = c
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(db)?;
        if id == 0 {
            c.execute_batch(&format!(
                "{schema} PRAGMA application_id={app}; PRAGMA user_version=1;"
            ))
            .map_err(db)?
        }
        c.execute_batch("COMMIT").map_err(db)?;
    }
    let actual: i64 = c
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(db)?;
    let version: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(db)?;
    let journal: String = c
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .map_err(db)?;
    if actual != app || version != 1 || journal != "delete" {
        return Err(err(
            "incompatible",
            "Unrecognized SQLite file/schema or journal mode",
        ));
    }
    Ok(Some(c))
}
#[derive(Debug, Serialize)]
pub struct Mount {
    pub scope: Scope,
    pub external: bool,
    pub active: bool,
    pub grants: Vec<Grant>,
    pub identity: String,
}
pub fn mount(c: &Connection, p: &Project) -> Result<Option<Mount>> {
    let row = c
        .query_row(
            "SELECT node,mount,external,active,grants,identity FROM mounts WHERE path=?",
            [p.root.to_str().unwrap()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, String>(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(db)?;
    row.map(|(n, m, external, active, g, identity)| {
        Ok(Mount {
            scope: Scope {
                node_id: Uuid::parse_str(&n).map_err(io)?,
                mount_id: Uuid::parse_str(&m).map_err(io)?,
            },
            external,
            active,
            grants: serde_json::from_str(&g).map_err(io)?,
            identity,
        })
    })
    .transpose()
}
pub fn register(c: &Connection, p: &Project, m: &Mount) -> Result<()> {
    c.execute("INSERT INTO mounts VALUES (?1,?2,?3,?4,?5,1,?6) ON CONFLICT(path) DO UPDATE SET active=1, grants=excluded.grants",params![p.root.to_str(),p.identity,m.scope.node_id.to_string(),m.scope.mount_id.to_string(),m.external,serde_json::to_string(&m.grants).map_err(io)?]).map_err(db)?;
    Ok(())
}
pub fn save(
    c: &Connection,
    kind: &str,
    id: Uuid,
    expected: u64,
    updated: &str,
    body: &serde_json::Value,
) -> Result<()> {
    let args = params![
        kind,
        id.to_string(),
        expected
            .checked_add(1)
            .ok_or_else(|| err("invalid_input", "Revision overflow"))?,
        updated,
        body.to_string()
    ];
    let changed=if expected==0 {c.execute("INSERT INTO records VALUES (?1,?2,?3,?4,?5) ON CONFLICT DO NOTHING",args)}else{c.execute("UPDATE records SET revision=?3,updated=?4,body=?5 WHERE kind=?1 AND id=?2 AND revision=?3-1",args)}.map_err(db)?;
    if changed != 1 {
        return Err(err(
            "revision_conflict",
            "Record revision changed; read the current revision",
        ));
    }
    Ok(())
}
pub fn get(c: &Connection, kind: &str, id: Uuid) -> Result<serde_json::Value> {
    let text: String = c
        .query_row(
            "SELECT body FROM records WHERE kind=? AND id=?",
            params![kind, id.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?
        .ok_or_else(|| err("not_found", "Record not found in this mount"))?;
    serde_json::from_str(&text).map_err(io)
}
pub fn list(c: &Connection, kind: &str) -> Result<Vec<serde_json::Value>> {
    let mut q = c
        .prepare("SELECT body FROM records WHERE kind=? ORDER BY updated DESC,id LIMIT 100")
        .map_err(db)?;
    q.query_map([kind], |r| r.get::<_, String>(0))
        .map_err(db)?
        .map(|r| serde_json::from_str(&r.map_err(db)?).map_err(io))
        .collect()
}
