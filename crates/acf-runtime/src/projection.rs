//! Local, separately approved post-commit publication. Never persists a job or
//! retries a private operation. The mount write lock orders revoke and publish.
use crate::{
    App, Mount, storage,
    versioned_view::{Approval, MAX_VERSIONS},
};
use acf_core::{Result, err, hash};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::MetadataExt};
use uuid::Uuid;

const TTL: i64 = 600;
const COUNT: i64 = 8;
const TABLE: &str = "CREATE TABLE acf_view_leases(mount TEXT PRIMARY KEY, body TEXT NOT NULL)";
const FORMAT: &str = "acf.overview-post-commit.v1";
const TARGET: &str = ".acf/local/snapshots/";
const TRIGGERS: &[&str] = &["tasks", "runs", "memories"];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lease {
    id: Uuid,
    binding: String,
    epoch: String,
    clock: String,
    started: i64,
    tick: i64,
    until_sequence: i64,
    triggers: Vec<String>,
}

fn incompatible() -> acf_core::Error {
    err(
        "view_lease_unavailable",
        "Automatic local view authorization could not be checked",
    )
}

fn clock() -> Result<(String, i64)> {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|_| incompatible())?;
    let boot = Uuid::parse_str(boot.trim()).map_err(|_| incompatible())?;
    let ns = fs::metadata("/proc/self/ns/time").map_err(|_| incompatible())?;
    let key = hash(
        json!([
            FORMAT,
            boot,
            ns.dev(),
            ns.ino(),
            rustix::process::geteuid().as_raw()
        ])
        .to_string()
        .as_bytes(),
    );
    Ok((
        key,
        rustix::time::clock_gettime(rustix::time::ClockId::Boottime).tv_sec,
    ))
}

impl Lease {
    fn valid_at(&self, key: &str, tick: i64, now: i64) -> bool {
        let within = |value: i64, start: i64| {
            value
                .checked_sub(start)
                .is_some_and(|elapsed| (0..TTL).contains(&elapsed))
        };
        self.clock == key && within(tick, self.tick) && within(now, self.started)
    }
    pub(super) fn check_time(&self) -> Result<()> {
        let (key, tick) = clock()?;
        if !self.valid_at(&key, tick, Utc::now().timestamp()) {
            return Err(err(
                "view_lease_expired",
                "Automatic local view authorization expired or its clock changed",
            ));
        }
        Ok(())
    }
    pub(super) fn check_sequence(&self, sequence: i64) -> Result<()> {
        if sequence > self.until_sequence {
            return Err(err(
                "view_lease_limit",
                "Automatic local view publication limit reached",
            ));
        }
        Ok(())
    }
}

// A stop leaves a new marker rather than resurrecting a preview that saw no row.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format: String,
    marker: Uuid,
    lease: Option<Lease>,
}

fn table(db: &Connection) -> Result<bool> {
    let sql: Option<(String, String)> = db
        .query_row(
            "SELECT type,sql FROM sqlite_schema WHERE name='acf_view_leases' COLLATE NOCASE",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::db)?;
    match sql {
        None => Ok(false),
        Some((kind, sql)) if kind == "table" && sql == TABLE => Ok(true),
        _ => Err(incompatible()),
    }
}

fn stored(db: &Connection, mount: &Mount) -> Result<Option<Stored>> {
    if !table(db)? {
        return Ok(None);
    }
    let text: Option<String> = db
        .query_row(
            "SELECT body FROM acf_view_leases WHERE mount=?1",
            [mount.scope.mount_id.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage::db)?;
    let Some(text) = text else { return Ok(None) };
    let row: Stored = serde_json::from_str(&text).map_err(|_| incompatible())?;
    if row.format != FORMAT
        || row.marker.is_nil()
        || row.lease.as_ref().is_some_and(|l| {
            l.id != row.marker
                || l.triggers.is_empty()
                || l.triggers.iter().any(|s| !TRIGGERS.contains(&s.as_str()))
                || !(1..=MAX_VERSIONS).contains(&l.until_sequence)
        })
    {
        return Err(incompatible());
    }
    Ok(Some(row))
}

fn store(db: &Connection, mount: &Mount, row: Stored) -> Result<()> {
    if !table(db)? {
        db.execute(TABLE, []).map_err(storage::db)?;
    }
    let body = serde_json::to_string(&row).map_err(|_| incompatible())?;
    db.execute("INSERT INTO acf_view_leases VALUES (?1,?2) ON CONFLICT(mount) DO UPDATE SET body=excluded.body",
        rusqlite::params![mount.scope.mount_id.to_string(),body]).map_err(storage::db)?;
    db.execute_batch("COMMIT").map_err(storage::db)
}

impl App {
    // Stop remains available after detach, but never targets a replaced copy.
    fn projection_registration(&self, lock: bool) -> Result<(storage::Connection, Mount)> {
        let db = self
            .registry(lock)?
            .ok_or_else(|| err("not_attached", "No local registration"))?;
        let mount = self
            .lookup(Some(&db))?
            .ok_or_else(|| err("not_attached", "No local registration"))?;
        let node = self.p.node()?;
        if self.mount_mismatch(&mount, node.as_ref()).is_some() {
            return Err(err(
                "mount_conflict",
                "Project identity changed; no local view authorization accessed",
            ));
        }
        if mount.external {
            return Err(err(
                "invalid_target",
                "Automatic local views require a declared project",
            ));
        }
        Ok((db, mount))
    }

    pub fn overview_auto_status(&self) -> Result<Value> {
        let (db, mount) = self.projection_registration(false)?;
        let mount_state = if mount.active { "active" } else { "detached" };
        let row = stored(&db, &mount)?;
        let Some(lease) = row.and_then(|r| r.lease) else {
            return Ok(json!({"state":"off","mount_state":mount_state}));
        };
        let sequence = self.overview_sequence(&db, &mount)?;
        let state = if mount.active {
            self.lease_state(&db, &mount, &lease, sequence)?
        } else {
            "authorization_changed"
        };
        Ok(
            json!({"state":state,"mount_state":mount_state,"triggers":lease.triggers,
            "target":TARGET,"expires_at_unix":lease.started+TTL,"remaining_versions":(lease.until_sequence-sequence).max(0)}),
        )
    }

    pub fn enable_overview_auto(&self, triggers: &[&str], apply: Option<&str>) -> Result<Value> {
        let mut triggers = triggers.to_vec();
        triggers.sort_unstable();
        triggers.dedup();
        if triggers.is_empty() || triggers.iter().any(|s| !TRIGGERS.contains(s)) {
            return Err(err("invalid_input", "Select tasks, runs or memories"));
        }
        let (db, mount) = self.active(apply.is_some())?;
        if mount.external {
            return Err(err(
                "invalid_target",
                "Automatic local views require a declared project",
            ));
        }
        let epoch = self.view_epoch(&db, &mount)?;
        let binding = self.host_binding(&mount);
        let row = stored(&db, &mount)?;
        let sequence = self.overview_sequence(&db, &mount)?;
        if let Some(lease) = row.as_ref().and_then(|r| r.lease.as_ref())
            && self.lease_state(&db, &mount, lease, sequence)? == "active"
        {
            return Err(err(
                "view_lease_active",
                "Stop the current automatic view authorization before replacing it",
            ));
        }
        let until = (sequence + COUNT).min(MAX_VERSIONS);
        if until <= sequence {
            return Err(err("limit", "Versioned overview limit reached"));
        }
        let (clock_key, tick) = clock()?;
        let (target_state, vcs) = self.projection_target(&mount, sequence + 1)?;
        let details = json!({"triggers":triggers,"target":TARGET,"seconds_after_apply":TTL,"max_versions":until-sequence,
            "version_control":vcs,"state_sha256":hash(json!([FORMAT,binding,epoch,clock_key,row.map(|r| r.marker),sequence,target_state]).to_string().as_bytes()),
            "notice":"Publish only English aggregate snapshots after selected reviewed private commits. Never authorize a private write, a share or cleanup. Counts can be sensitive; check sync and backups. Stop with acf view-auto stop."});
        if let Some(preview) = self.guard("view-auto.enable", &details, apply)? {
            return Ok(preview);
        }
        let id = Uuid::new_v4();
        let started = Utc::now().timestamp();
        let lease = Lease {
            id,
            binding,
            epoch,
            clock: clock_key,
            tick,
            started,
            until_sequence: until,
            triggers: triggers.into_iter().map(str::to_owned).collect(),
        };
        store(
            &db,
            &mount,
            Stored {
                format: FORMAT.into(),
                marker: id,
                lease: Some(lease),
            },
        )?;
        Ok(
            json!({"operation":"view-auto.enable","applied":true,"state":"active","expires_at_unix":started+TTL}),
        )
    }

    pub fn stop_overview_auto(&self, apply: Option<&str>) -> Result<Value> {
        let (db, mount) = self.projection_registration(apply.is_some())?;
        let row = stored(&db, &mount)?;
        let change = if row.as_ref().is_some_and(|r| r.lease.is_some()) {
            "stop"
        } else {
            "invalidate_pending_enable"
        };
        let details = json!({"change":change,"binding":self.host_binding(&mount),"marker":row.map(|r|r.marker),"notice":"Stop future automatic publication. Keep all records and existing snapshots."});
        if let Some(preview) = self.guard("view-auto.stop", &details, apply)? {
            return Ok(preview);
        }
        // Even when already off, an explicit stop after a pending enable invalidates it.
        store(
            &db,
            &mount,
            Stored {
                format: FORMAT.into(),
                marker: Uuid::new_v4(),
                lease: None,
            },
        )?;
        Ok(json!({"operation":"view-auto.stop","applied":true,"state":"off"}))
    }

    fn lease_state(
        &self,
        db: &Connection,
        mount: &Mount,
        lease: &Lease,
        sequence: i64,
    ) -> Result<&'static str> {
        if mount.external
            || lease.binding != self.host_binding(mount)
            || lease.epoch != self.view_epoch(db, mount)?
        {
            return Ok("authorization_changed");
        }
        let (key, tick) = clock()?;
        if !lease.valid_at(&key, tick, Utc::now().timestamp()) {
            return Ok("expired");
        }
        if lease.check_sequence(sequence + 1).is_err() {
            return Ok("limit_reached");
        }
        Ok("active")
    }

    // Called only on a successful, new private commit. Read the permission under
    // that operation's registry lock, then release it before any view I/O.
    pub(super) fn project_after_commit(
        &self,
        registry: storage::Connection,
        mount: &Mount,
        kind: &str,
        mut receipt: Value,
    ) -> Value {
        let selected = stored(&registry, mount);
        drop(registry);
        let lease = match selected {
            Ok(Some(row)) => match row.lease {
                Some(l) if l.triggers.iter().any(|s| s == kind) => l,
                _ => return receipt,
            },
            Ok(None) => return receipt,
            Err(e) => {
                receipt["local_view"] = json!({"state":"failed","code":e.code});
                return receipt;
            }
        };
        let result = self.publish_lease(&lease);
        receipt["local_view"] = result.unwrap_or_else(|e| {
            let state = match e.code {
                "view_durability_unknown" => "unknown",
                "view_lease_expired" => "expired",
                _ => "failed",
            };
            json!({"state":state,"code":e.code})
        });
        receipt
    }

    fn publish_lease(&self, lease: &Lease) -> Result<Value> {
        let (db, current) =
            self.active_with_timeout(true, Some(std::time::Duration::from_millis(100)))?;
        let Some(now) = stored(&db, &current)?.and_then(|r| r.lease) else {
            return Ok(json!({"state":"stopped"}));
        };
        if now.id != lease.id {
            return Ok(json!({"state":"authorization_changed"}));
        }
        let state =
            self.lease_state(&db, &current, lease, self.overview_sequence(&db, &current)?)?;
        if state != "active" {
            return Ok(json!({"state":state}));
        }
        let outcome = self.publish_overview_version(db, &current, Approval::PostCommit(lease))?;
        Ok(json!({"state":"published","path":outcome["path"],"sequence":outcome["sequence"]}))
    }
}

#[test]
fn lease_time_expires_on_either_clock_and_does_not_survive_reboot() {
    let lease = Lease {
        id: Uuid::new_v4(),
        binding: String::new(),
        epoch: String::new(),
        clock: "boot-a".into(),
        started: 1000,
        tick: 10,
        until_sequence: 8,
        triggers: vec!["tasks".into()],
    };
    assert!(lease.valid_at("boot-a", 609, 1599));
    for (key, tick, now) in [
        ("boot-a", 610, 1100),
        ("boot-a", 500, 1600),
        ("boot-a", 9, 1000),
        ("boot-a", 20, 999),
        ("boot-b", 500, 1500),
    ] {
        assert!(!lease.valid_at(key, tick, now));
    }
}
