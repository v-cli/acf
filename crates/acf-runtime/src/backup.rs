//! Explicit, private, per-mount logical snapshots. There is no registry or
//! project-file import; the target mount must already have its own grants.
use crate::{
    App, project,
    storage::{self, BACKUP_LIMIT, db},
};
use acf_core::{Evidence, Memory, Result, RunRecord, Scope, TaskState, err, hash};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

const CREATE: &str = "backup.create";
const RESTORE: &str = "backup.restore";
const SCHEMA: &str = "acf.private-backup";
const VERSION: u32 = 1;
const RECORDS: usize = 2048;
const RECORD_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Task,
    Run,
    Memory,
}

impl Kind {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "task" => Ok(Self::Task),
            "run" => Ok(Self::Run),
            "memory" => Ok(Self::Memory),
            _ => Err(invalid()),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Run => "run",
            Self::Memory => "memory",
        }
    }
}

fn invalid() -> acf_core::Error {
    err(
        "invalid_backup",
        "Snapshot contains invalid or inconsistent private records",
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema: String,
    schema_version: u32,
    captured_at: String,
    scope: Scope,
    records: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    kind: Kind,
    id: Uuid,
    revision: u64,
    updated: String,
    body: Value,
}

// Read database rows in one SQLite read transaction, not as filesystem copies.
// Bound both the row count and the memory consumed by a damaged/large row.
fn capture(c: &mut Connection) -> Result<Vec<Record>> {
    let tx = c.transaction().map_err(db)?;
    let mut stmt = tx.prepare(
        "SELECT kind,id,revision,updated,CASE WHEN length(CAST(body AS BLOB))<=?1 THEN body END \
         FROM records ORDER BY kind,id LIMIT ?2"
    ).map_err(db)?;
    let mut rows = stmt.query([RECORD_BYTES, RECORDS + 1]).map_err(db)?;
    let mut records = Vec::new();
    let mut total = 0;
    while let Some(row) = rows.next().map_err(db)? {
        let body: String = row
            .get::<_, Option<String>>(4)
            .map_err(db)?
            .ok_or_else(|| err("limit", "Backup record exceeds 1 MiB"))?;
        total += body.len();
        if records.len() == RECORDS || total > BACKUP_LIMIT {
            return Err(err("limit", "Backup exceeds the record or size limit"));
        }
        records.push(Record {
            kind: Kind::parse(
                row.get_ref(0)
                    .map_err(db)?
                    .as_str()
                    .map_err(|_| invalid())?,
            )?,
            id: row
                .get::<_, String>(1)
                .map_err(db)?
                .parse()
                .map_err(|_| invalid())?,
            revision: row.get(2).map_err(db)?,
            updated: row.get(3).map_err(db)?,
            body: serde_json::from_str(&body).map_err(|_| invalid())?,
        });
    }
    Ok(records)
}

impl Snapshot {
    fn validate(&self) -> Result<Vec<Evidence>> {
        if self.schema != SCHEMA || self.schema_version != VERSION {
            return Err(err("incompatible", "Unsupported ACF backup schema"));
        }
        if self.records.is_empty()
            || self.records.len() > RECORDS
            || DateTime::parse_from_rfc3339(&self.captured_at).is_err()
        {
            return Err(invalid());
        }
        let mut ids = BTreeSet::new();
        let mut parents = Vec::new();
        let mut evidence = Vec::new();
        for r in &self.records {
            if !ids.insert((r.kind, r.id))
                || r.revision == 0
                || r.revision > i64::MAX as u64
                || r.body.to_string().len() > RECORD_BYTES
            {
                return Err(invalid());
            }
            let (kind, id, refs) = match r.kind {
                Kind::Task => {
                    let item = TaskState::deserialize(&r.body).map_err(|_| invalid())?;
                    ("acf.task-state", item.task_id, item.sources)
                }
                Kind::Run => {
                    let item = RunRecord::deserialize(&r.body).map_err(|_| invalid())?;
                    parents.push(item.task_id);
                    ("acf.run-record", item.run_id, item.sources)
                }
                Kind::Memory => {
                    let item = Memory::deserialize(&r.body).map_err(|_| invalid())?;
                    acf_core::memory_folder(&item.kind).map_err(|_| invalid())?;
                    if !matches!(item.status.as_str(), "candidate" | "verified") {
                        return Err(invalid());
                    }
                    ("acf.memory", item.id, item.sources)
                }
            };
            if id != r.id
                || r.body["schema"] != kind
                || r.body["schema_version"] != 1
                || r.body["visibility"] != "private"
                || r.body["revision"] != r.revision
                || r.body["updated_at"] != r.updated
                || DateTime::parse_from_rfc3339(&r.updated).is_err()
                || r.body["scope"]["node_id"] != self.scope.node_id.to_string()
                || r.body["scope"]["mount_id"] != self.scope.mount_id.to_string()
                || refs.iter().any(|e| {
                    project::validate_path(&e.path).is_err()
                        || e.sha256.len() != 64
                        || !e
                            .sha256
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
            {
                return Err(invalid());
            }
            evidence.extend(refs);
        }
        if parents.iter().any(|id| !ids.contains(&(Kind::Task, *id))) {
            return Err(invalid());
        }
        Ok(evidence)
    }

    fn summary(&self, id: &str) -> Value {
        let count = |kind| self.records.iter().filter(|r| r.kind == kind).count();
        json!({"backup_id":id,"schema_version":self.schema_version,"captured_at":self.captured_at,
            "node_id":self.scope.node_id,"records":{"tasks":count(Kind::Task),"runs":count(Kind::Run),"memories":count(Kind::Memory)}})
    }
}

fn grants_cover(m: &storage::Mount, evidence: &[Evidence]) -> Result<()> {
    if evidence
        .iter()
        .any(|e| !project::is_granted(&m.grants, &e.path))
    {
        return Err(err(
            "not_granted",
            "At least one saved record references a source outside the active grants; no records copied",
        ));
    }
    Ok(())
}

impl App {
    pub fn backup_create(&self, apply: Option<&str>) -> Result<Value> {
        let issued = Self::preview_time(apply)?;
        let (_registry, m) = self.active(false)?;
        let records = match self.paths.state(&m.scope, false, false)? {
            Some(mut c) => capture(&mut c)?,
            None => Vec::new(),
        };
        if records.is_empty() {
            return Err(err(
                "not_found",
                "No private records in this mount to back up",
            ));
        }
        let snapshot = Snapshot {
            schema: SCHEMA.into(),
            schema_version: VERSION,
            captured_at: DateTime::<Utc>::from_timestamp(issued, 0)
                .ok_or_else(|| err("invalid_input", "Invalid snapshot time"))?
                .to_rfc3339_opts(SecondsFormat::Secs, true),
            scope: m.scope.clone(),
            records,
        };
        grants_cover(&m, &snapshot.validate()?)?;
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| invalid())?;
        if bytes.len() > BACKUP_LIMIT {
            return Err(err("limit", "Backup exceeds 32 MiB"));
        }
        let id = hash(&bytes);
        let path = self.paths.backup_path(&id)?;
        let details = json!({"snapshot":snapshot.summary(&id),"path":path,"visibility":"private","encrypted":false,
            "grant_sha256":hash(json!(&m.grants).to_string().as_bytes())});
        if let Some(preview) = self.guard_at(CREATE, &details, apply, issued)? {
            return Ok(preview);
        }
        self.paths.write_backup(&id, &bytes)?;
        Ok(
            json!({"operation":CREATE,"applied":true,"backup_id":id,"path":path,"snapshot":snapshot.summary(&id)}),
        )
    }

    fn open_snapshot(&self, id: &str) -> Result<(Snapshot, Vec<Evidence>)> {
        let bytes = self.paths.read_backup(id)?;
        let snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let evidence = snapshot.validate()?;
        Ok((snapshot, evidence))
    }

    pub fn backup_inspect(&self, id: &str) -> Result<Value> {
        let (snapshot, _) = self.open_snapshot(id)?;
        Ok(snapshot.summary(id))
    }

    pub fn backup_restore(&self, id: &str, apply: Option<&str>) -> Result<Value> {
        let (_registry, m) = self.active(apply.is_some())?;
        let (snapshot, evidence) = self.open_snapshot(id)?;
        if snapshot.scope.node_id != m.scope.node_id {
            return Err(err(
                "mount_conflict",
                "Backup belongs to a different logical node",
            ));
        }
        grants_cover(&m, &evidence)?;
        let existing = self.paths.state(&m.scope, false, false)?;
        if let Some(c) = &existing {
            require_empty(c)?;
        }
        let remap = snapshot.scope.mount_id != m.scope.mount_id;
        let reverify = snapshot
            .records
            .iter()
            .filter(|r| r.kind == Kind::Memory && r.body["status"] == "verified")
            .count();
        let details = json!({"snapshot":snapshot.summary(id),"target_mount_id":m.scope.mount_id,
            "grant_sha256":hash(json!(&m.grants).to_string().as_bytes()),"create_state":existing.is_none(),
            "remap_mount":remap,"memories_to_reverify":reverify});
        drop(existing);
        if let Some(preview) = self.guard(RESTORE, &details, apply)? {
            return Ok(preview);
        }
        let mut c = self.paths.state(&m.scope, true, true)?.unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        require_empty(&tx)?;
        let summary = snapshot.summary(id);
        for mut r in snapshot.records {
            if remap {
                r.body["scope"]["mount_id"] = json!(m.scope.mount_id);
            }
            if r.kind == Kind::Memory && r.body["status"] == "verified" {
                // File integrity is not proof that verification happened here.
                r.body["status"] = json!("candidate");
                r.body.as_object_mut().unwrap().remove("verification");
            }
            tx.execute(
                "INSERT INTO records(kind,id,revision,updated,body) VALUES(?1,?2,?3,?4,?5)",
                params![
                    r.kind.name(),
                    r.id.to_string(),
                    r.revision,
                    r.updated,
                    r.body.to_string()
                ],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)?;
        Ok(
            json!({"operation":RESTORE,"applied":true,"backup_id":id,"target_mount_id":m.scope.mount_id,
            "remapped_mount":remap,"memories_to_reverify":reverify,"snapshot":summary}),
        )
    }
}

fn require_empty(c: &Connection) -> Result<()> {
    if c.query_row("SELECT EXISTS(SELECT 1 FROM records)", [], |r| r.get(0))
        .map_err(db)?
    {
        Err(err(
            "backup_conflict",
            "Target already has private records; restore never merges or overwrites",
        ))
    } else {
        Ok(())
    }
}
