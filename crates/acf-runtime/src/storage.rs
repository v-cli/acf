//! User-owned state, disjoint from both the project and disposable cache.
mod migration;
mod notices;
mod user_resources;
use crate::project::Project;
use acf_core::{Grant, Result, Scope, err, hash};
pub use migration::{Migration, MigrationStatus};
pub use notices::{NoticeRow, NoticeStore};
use rusqlite::{Connection as SqlConnection, OpenFlags as F, OptionalExtension, params};
use serde::Serialize;
use std::{
    env,
    io::Read,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    time::Duration,
};
pub use user_resources::UserResources;
use uuid::Uuid;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
use linux as platform;
use platform::{normalize, overlaps};
#[cfg(windows)]
use windows as platform;

pub struct Connection {
    inner: SqlConnection,
    // Keep the directory chain pinned until SQLite has closed the database.
    #[cfg(windows)]
    _storage: platform::Prepared,
}

impl Deref for Connection {
    type Target = SqlConnection;
    fn deref(&self) -> &SqlConnection {
        &self.inner
    }
}

impl DerefMut for Connection {
    fn deref_mut(&mut self) -> &mut SqlConnection {
        &mut self.inner
    }
}

fn io(e: impl std::fmt::Display) -> acf_core::Error {
    err("local_storage", format!("Local storage: {e}"))
}
pub fn db(e: rusqlite::Error) -> acf_core::Error {
    err("database", format!("Local database: {e}"))
}
fn user_home() -> Option<PathBuf> {
    dirs::home_dir().map(|p| p.join(".acf"))
}

fn default_roots() -> (Option<PathBuf>, Option<PathBuf>) {
    let base = user_home();
    (
        base.as_ref().map(|p| p.join("data")),
        base.map(|p| p.join("cache")),
    )
}

fn root(var: &str, platform: Option<PathBuf>) -> Result<(PathBuf, &'static str)> {
    let (p, from) = if let Some(v) = env::var_os(var) {
        (PathBuf::from(v), "environment")
    } else {
        (
            platform.ok_or_else(|| err("invalid_root", "Platform home unavailable"))?,
            "platform",
        )
    };
    Ok((normalize(&p)?, from))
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
        let (data, cache) = default_roots();
        let (data, data_source) = root("ACF_DATA_HOME", data)?;
        let (cache, cache_source) = root("ACF_CACHE_HOME", cache)?;
        if overlaps(&data, &cache) {
            return Err(err("invalid_root", "Data and cache roots must be disjoint"));
        }
        let exe = env::current_exe().map_err(io)?;
        #[cfg(windows)]
        let exe = exe.canonicalize().map_err(io)?;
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
pub(crate) const BACKUP_LIMIT: usize = 32 * 1024 * 1024;

fn backup_name(id: &str) -> Result<String> {
    if id.len() != 64 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(err(
            "invalid_input",
            "Expected the 64-character lowercase backup ID",
        ));
    }
    Ok(format!("{id}.json"))
}

impl Roots {
    pub(crate) fn backup_path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.data.join("backups").join(backup_name(id)?))
    }

    pub(crate) fn read_backup(&self, id: &str) -> Result<Vec<u8>> {
        let name = backup_name(id)?;
        let file = platform::read_backup(&self.data, &name)?.ok_or_else(|| {
            err(
                "not_found",
                "No such backup in the configured ACF data directory",
            )
        })?;
        let mut bytes = Vec::new();
        file.take(BACKUP_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() > BACKUP_LIMIT {
            return Err(err("limit", "Backup exceeds the size limit"));
        }
        if hash(&bytes) != id {
            return Err(err("invalid_backup", "Backup digest does not match its ID"));
        }
        Ok(bytes)
    }

    pub(crate) fn write_backup(&self, id: &str, bytes: &[u8]) -> Result<()> {
        platform::write_backup(&self.data, &backup_name(id)?, bytes)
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
    open_with_timeout(
        base,
        path,
        write,
        create,
        app,
        schema,
        Duration::from_secs(3),
    )
}
fn open_with_timeout(
    base: &Path,
    path: &Path,
    write: bool,
    create: bool,
    app: i64,
    schema: &str,
    timeout: Duration,
) -> Result<Option<Connection>> {
    let Some(prepared) = platform::prepare(base, path, create)? else {
        return Ok(None);
    };
    let exists = prepared.file.is_some();
    // Opening a WAL database even read-only can materialize -shm/-wal. Reject
    // unknown or replaced databases before asking SQLite to inspect any pages.
    if let Some(mut file) = prepared.file.as_ref() {
        let mut header = [0u8; 100];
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
    // A separate file handle is not needed on Linux. Drop it before using
    // SQLite: closing descriptors can release the process's POSIX locks.
    #[cfg(target_os = "linux")]
    drop(prepared);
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
    let c = SqlConnection::open_with_flags(path, flags | F::SQLITE_OPEN_NOFOLLOW).map_err(db)?;
    c.busy_timeout(timeout).map_err(db)?;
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
    Ok(Some(Connection {
        inner: c,
        #[cfg(windows)]
        _storage: prepared,
    }))
}
#[derive(Debug, Serialize)]
pub struct Mount {
    pub scope: Scope,
    pub external: bool,
    pub active: bool,
    pub grants: Vec<Grant>,
    pub identity: String,
}
// Alpha.1 used fixed-width hex for the same NTFS identifiers. Normalize only
// on read; all callers still compare both the identity and (where applicable) the node.
#[cfg(any(windows, test))]
fn normalize_windows_identity(identity: String) -> String {
    let Some((volume, index)) = identity
        .strip_prefix("win:")
        .and_then(|s| s.split_once(':'))
    else {
        return identity;
    };
    if volume.len() == 8
        && index.len() == 16
        && volume
            .bytes()
            .chain(index.bytes())
            .all(|b| b.is_ascii_hexdigit())
        && let (Ok(volume), Ok(index)) = (
            u32::from_str_radix(volume, 16),
            u64::from_str_radix(index, 16),
        )
    {
        return format!("{volume}:{index}");
    }
    identity
}

#[cfg(test)]
#[test]
fn windows_identity_normalization_is_strict() {
    for (old, new) in [
        ("win:0000ABcd:000000010000000a", "43981:4294967306"),
        (
            "win:ffffffff:FFFFFFFFFFFFFFFF",
            "4294967295:18446744073709551615",
        ),
        ("win:00000000:0000000000000000", "0:0"),
    ] {
        assert_eq!(normalize_windows_identity(old.into()), new);
    }
    for raw in [
        "43981:4294967306",
        "win:123:0000000000000001",
        "win:00000000:000000000000001",
        "win:00000000:00000000000000001",
        "win:+0000001:0000000000000001",
        "win:00000000:000000000000000g",
        "win:00000000:0000000000000001:1",
        "win:00000000:0000000000000001 ",
    ] {
        assert_eq!(normalize_windows_identity(raw.into()), raw);
    }
}

pub fn mount(c: &SqlConnection, p: &Project) -> Result<Option<Mount>> {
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
                    r.get::<_, String>(5)?,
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
            #[cfg(windows)]
            identity: normalize_windows_identity(identity),
            // Normalize only an exact persistent match to the live descriptor's
            // dev:ino. Legacy rows still require exact dev:ino equality.
            #[cfg(target_os = "linux")]
            identity: if p.persistent_identity.as_ref() == Some(&identity) {
                p.identity.clone()
            } else {
                identity
            },
        })
    })
    .transpose()
}
#[cfg(target_os = "linux")]
#[test]
fn persistent_registration_survives_renumbering_without_relaxing_old_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Project::open(tmp.path()).unwrap();
    let c = SqlConnection::open_in_memory().unwrap();
    c.execute_batch(REGISTRY).unwrap();
    let original = Mount {
        scope: Scope {
            node_id: Uuid::new_v4(),
            mount_id: Uuid::new_v4(),
        },
        external: false,
        active: true,
        grants: vec![],
        identity: "58:719197".into(),
    };
    p.identity = original.identity.clone();
    p.persistent_identity = Some("btrfs:v1:original".into());
    register(&c, &p, &original).unwrap();
    let matches = |p: &Project| mount(&c, p).unwrap().unwrap().identity == p.identity;
    p.identity = "59:719197".into();
    assert!(matches(&p));
    p.identity = original.identity.clone();
    p.persistent_identity = None;
    assert!(!matches(&p));
    p.persistent_identity = Some("btrfs:v1:snapshot".into());
    assert!(!matches(&p));
    c.execute("DELETE FROM mounts", []).unwrap();
    p.persistent_identity = None;
    register(&c, &p, &original).unwrap();
    p.persistent_identity = Some("btrfs:v1:original".into());
    assert!(matches(&p));
    p.identity = "59:719197".into();
    assert!(!matches(&p));
}

#[cfg(windows)]
#[test]
fn registry_reads_legacy_identity_without_rewriting_it() {
    let tmp = tempfile::tempdir().unwrap();
    let p = Project::open(tmp.path()).unwrap();
    let c = SqlConnection::open_in_memory().unwrap();
    c.execute_batch(REGISTRY).unwrap();
    let (volume, index) = p.identity.split_once(':').unwrap();
    let volume: u32 = volume.parse().unwrap();
    let index: u64 = index.parse().unwrap();
    let scope = Scope {
        node_id: Uuid::new_v4(),
        mount_id: Uuid::new_v4(),
    };
    let grant = Grant {
        path: "README.md".into(),
        required: true,
    };
    let put_identity = |identity: &str| {
        c.execute(
            "INSERT OR REPLACE INTO mounts VALUES (?1,?2,?3,?4,0,1,?5)",
            params![
                p.root.to_str(),
                identity,
                scope.node_id.to_string(),
                scope.mount_id.to_string(),
                serde_json::to_string(&[&grant]).unwrap(),
            ],
        )
        .unwrap();
    };
    let legacy = format!("win:{volume:08x}:{index:016x}");
    put_identity(&legacy);
    let m = mount(&c, &p).unwrap().unwrap();
    assert_eq!(m.identity, p.identity);
    assert_eq!(m.scope.mount_id, scope.mount_id);
    assert_eq!(m.scope.node_id, scope.node_id);
    assert!(m.active && m.grants[0].required);
    assert_eq!(m.grants[0].path, grant.path);
    let saved: String = c
        .query_row("SELECT identity FROM mounts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(saved, legacy);
    put_identity(&format!("win:{volume:08x}:{:016x}", index ^ 1));
    assert_ne!(mount(&c, &p).unwrap().unwrap().identity, p.identity);
    put_identity(&format!("{legacy} "));
    assert_ne!(mount(&c, &p).unwrap().unwrap().identity, p.identity);
}

pub fn register(c: &SqlConnection, p: &Project, m: &Mount) -> Result<()> {
    #[cfg(target_os = "linux")]
    let identity = p.persistent_identity.as_ref().unwrap_or(&p.identity);
    #[cfg(windows)]
    let identity = &p.identity;
    c.execute(
        "INSERT INTO mounts VALUES (?1,?2,?3,?4,?5,1,?6) ON CONFLICT(path) DO UPDATE SET active=1, grants=excluded.grants",
        params![
            p.root.to_str(), identity, m.scope.node_id.to_string(),
            m.scope.mount_id.to_string(), m.external, serde_json::to_string(&m.grants).map_err(io)?
        ],
    ).map_err(db)?;
    Ok(())
}
pub fn save(
    c: &SqlConnection,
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
pub fn get(c: &SqlConnection, kind: &str, id: Uuid) -> Result<serde_json::Value> {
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
pub fn list(c: &SqlConnection, kind: &str) -> Result<Vec<serde_json::Value>> {
    let mut q = c
        .prepare("SELECT body FROM records WHERE kind=? ORDER BY updated DESC,id LIMIT 100")
        .map_err(db)?;
    q.query_map([kind], |r| r.get::<_, String>(0))
        .map_err(db)?
        .map(|r| serde_json::from_str(&r.map_err(db)?).map_err(io))
        .collect()
}
