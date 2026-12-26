//! Opt-in registry extension. SQLite triggers run for older CLI writers too.
use crate::{App, storage};
use acf_core::{Result, err, hash};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};

const ACTION: &str = "overview.prepare-versions";
const TABLE: &str = "CREATE TABLE acf_view_epochs(mount TEXT PRIMARY KEY, seed TEXT NOT NULL, generation INTEGER NOT NULL CHECK(typeof(generation)='integer' AND generation>=0), sequence INTEGER NOT NULL DEFAULT 0, latest_epoch TEXT, latest_hash TEXT)";
const INSERT: &str = "CREATE TRIGGER acf_view_epoch_insert AFTER INSERT ON mounts BEGIN INSERT INTO acf_view_epochs(mount,seed,generation) VALUES(NEW.mount,lower(hex(randomblob(16))),0); END";
const UPDATE: &str = "CREATE TRIGGER acf_view_epoch_update AFTER UPDATE ON mounts BEGIN UPDATE acf_view_epochs SET generation=generation+1 WHERE mount=OLD.mount; SELECT CASE WHEN changes()!=1 OR NEW.mount!=OLD.mount THEN RAISE(ABORT,'Invalid ACF view epoch') END; END";
const DELETE: &str = "CREATE TRIGGER acf_view_epoch_delete AFTER DELETE ON mounts BEGIN DELETE FROM acf_view_epochs WHERE mount=OLD.mount; SELECT CASE WHEN changes()!=1 THEN RAISE(ABORT,'Invalid ACF view epoch') END; END";
const SCHEMA: &[(&str, &str, &str)] = &[
    ("table", "acf_view_epochs", TABLE),
    ("trigger", "acf_view_epoch_insert", INSERT),
    ("trigger", "acf_view_epoch_update", UPDATE),
    ("trigger", "acf_view_epoch_delete", DELETE),
];

fn invalid() -> acf_core::Error {
    err(
        "view_epoch_unavailable",
        "Grant generation tracking is incomplete or incompatible; use the live overview",
    )
}

fn installed(db: &Connection) -> Result<bool> {
    let mut present = 0;
    for &(kind, name, ddl) in SCHEMA {
        let row: Option<(String, String)> = db
            .query_row(
                "SELECT type,sql FROM sqlite_schema WHERE name=?1 COLLATE NOCASE",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(storage::db)?;
        match row {
            None => (),
            Some((actual, sql)) if actual == kind && sql == ddl => present += 1,
            Some(_) => return Err(invalid()),
        }
    }
    match present {
        0 => Ok(false),
        n if n == SCHEMA.len() => Ok(true),
        _ => Err(invalid()),
    }
}

fn epoch(db: &Connection, mount: &crate::Mount) -> Result<String> {
    let value: Option<(String, i64)> = db
        .query_row(
            "SELECT seed,generation FROM acf_view_epochs WHERE mount=?1",
            [mount.scope.mount_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage::db)?;
    let (seed, counter) = value.ok_or_else(invalid)?;
    if seed.len() != 32 || !seed.bytes().all(|b| b.is_ascii_hexdigit()) || counter < 0 {
        return Err(invalid());
    }
    Ok(hash(json!([seed, counter]).to_string().as_bytes()))
}

pub(crate) fn tracking_installed(db: Option<&Connection>) -> Result<bool> {
    db.map(installed)
        .transpose()
        .map(|ready| ready.unwrap_or(false))
}

pub(crate) fn install_tracking(db: &Connection) -> Result<()> {
    for &(_, _, ddl) in SCHEMA {
        db.execute(ddl, []).map_err(storage::db)?;
    }
    db.execute("INSERT INTO acf_view_epochs(mount,seed,generation) SELECT mount,lower(hex(randomblob(16))),0 FROM mounts",[]).map_err(storage::db)?;
    Ok(())
}

impl App {
    pub fn prepare_versions(&self, apply: Option<&str>) -> Result<Value> {
        let (db, mount) = self.active(apply.is_some())?;
        if mount.external {
            return Err(err(
                "invalid_target",
                "Versioned views require a declared project",
            ));
        }
        let ready = installed(&db)?;
        let details = json!({"change":if ready {"unchanged"} else {"install_tracking"},"host_binding":self.host_binding(&mount),
            "notice":"Add per-mount grant generation tracking to this local registry. No grants, project files or private records are changed; this does not approve publication."});
        if ready {
            epoch(&db, &mount)?;
        }
        if let Some(preview) = self.guard(ACTION, &details, apply)? {
            return Ok(preview);
        }
        if !ready {
            install_tracking(&db)?;
            self.view_epoch(&db, &mount)?;
            db.execute_batch("COMMIT").map_err(storage::db)?;
        }
        Ok(json!({"operation":ACTION,"applied":true,"change":details["change"]}))
    }

    pub(crate) fn view_epoch(&self, db: &Connection, mount: &crate::Mount) -> Result<String> {
        if !installed(db)? {
            return Err(err(
                "view_epoch_required",
                "Preview acf overview --prepare-versions before creating versioned snapshots",
            ));
        }
        epoch(db, mount)
    }
}
