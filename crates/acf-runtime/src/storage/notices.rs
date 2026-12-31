//! Separate from mounts/tasks/cache. Nothing creates this database except explicit opt-in.
use super::{Connection, db, open_with_timeout, platform};
use acf_core::{Result, err};
use rusqlite::{OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const SCHEMA: &str = "CREATE TABLE consent (id INTEGER PRIMARY KEY CHECK(id=1));
CREATE TABLE releases (version TEXT PRIMARY KEY, attempt INTEGER NOT NULL DEFAULT 0, ticket TEXT,
 checked INTEGER NOT NULL DEFAULT 0, latest TEXT);";

pub struct NoticeStore {
    dir: PathBuf,
}
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NoticeRow {
    pub checked: i64,
    pub latest: Option<String>,
    pub attempt: i64,
}

impl NoticeStore {
    pub fn locate() -> Result<Self> {
        // Project settings and ACF_DATA_HOME/ACF_CACHE_HOME must never grant network consent.
        let data = super::default_roots()
            .0
            .ok_or_else(|| err("invalid_root", "Platform home unavailable"))?;
        Ok(Self {
            dir: platform::normalize(&data.join("release-notices"))?,
        })
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn outside(&self, project: &Path) -> bool {
        project
            .canonicalize()
            .is_ok_and(|p| !platform::overlaps(&self.dir, &p))
    }
    fn open(&self, write: bool, create: bool) -> Result<Option<Connection>> {
        open_with_timeout(
            &self.dir,
            &self.dir.join("notices.sqlite"),
            write,
            create,
            0x41434655,
            SCHEMA,
            Duration::ZERO,
        )
    }
    fn authorized(c: &Connection) -> Result<bool> {
        c.query_row("SELECT EXISTS(SELECT 1 FROM consent WHERE id=1)", [], |r| {
            r.get(0)
        })
        .map_err(db)
    }
    pub fn enabled(&self) -> Result<bool> {
        self.open(false, false)?
            .as_ref()
            .map(Self::authorized)
            .transpose()
            .map(|v| v.unwrap_or(false))
    }
    pub fn configure(&self, enable: bool) -> Result<()> {
        let Some(c) = self.open(true, enable)? else {
            return Ok(());
        };
        if enable {
            c.execute("INSERT OR IGNORE INTO consent VALUES (1)", [])
                .map_err(db)?;
        } else {
            c.execute_batch("BEGIN IMMEDIATE; DELETE FROM consent; DELETE FROM releases; COMMIT")
                .map_err(db)?;
        }
        Ok(())
    }
    fn read(c: &Connection, v: &str) -> Result<Option<NoticeRow>> {
        c.query_row("SELECT coalesce(checked,0), substr(latest,1,129), coalesce(attempt,0) FROM consent LEFT JOIN releases ON version=?1 WHERE consent.id=1", [v], |r|Ok(NoticeRow{checked:r.get(0)?,latest:r.get(1)?,attempt:r.get(2)?})).optional().map_err(db)
    }
    pub fn observe(&self, v: &str) -> Result<Option<NoticeRow>> {
        let Some(c) = self.open(false, false)? else {
            return Ok(None);
        };
        Self::read(&c, v)
    }
    /// Compare-and-reserve under a non-waiting write transaction. Only its winner spawns a worker.
    pub fn reserve(&self, v: &str, observed: &NoticeRow, now: i64) -> Result<Option<Uuid>> {
        let Some(c) = self.open(true, false)? else {
            return Ok(None);
        };
        c.execute_batch("BEGIN IMMEDIATE").map_err(db)?;
        if Self::read(&c, v)?.as_ref() != Some(observed) {
            return Ok(None);
        }
        let ticket = Uuid::new_v4();
        c.execute("INSERT INTO releases(version,attempt,ticket) VALUES(?1,?2,?3) ON CONFLICT(version) DO UPDATE SET attempt=excluded.attempt,ticket=excluded.ticket",params![v,now,ticket.to_string()]).map_err(db)?;
        c.execute_batch("COMMIT").map_err(db)?;
        Ok(Some(ticket))
    }
    /// Consume a fresh, one-shot local ticket before doing any network I/O.
    pub fn claim(&self, v: &str, ticket: Uuid, now: i64) -> Result<bool> {
        let Some(c) = self.open(true, false)? else {
            return Ok(false);
        };
        Ok(c.execute("UPDATE releases SET ticket='working:'||ticket WHERE version=?1 AND ticket=?2 AND attempt BETWEEN ?3 AND ?4 AND EXISTS(SELECT 1 FROM consent)",params![v,ticket.to_string(),now-60,now]).map_err(db)?==1)
    }
    pub fn is_claimed(&self, v: &str, ticket: Uuid) -> Result<bool> {
        let Some(c) = self.open(false, false)? else {
            return Ok(false);
        };
        c.query_row(
            "SELECT EXISTS(SELECT 1 FROM consent, releases WHERE version=?1 AND ticket=?2)",
            params![v, format!("working:{ticket}")],
            |r| r.get(0),
        )
        .map_err(db)
    }
    pub fn finish(&self, v: &str, ticket: Uuid, now: i64, latest: Option<&str>) -> Result<()> {
        if let Some(c) = self.open(true, false)? {
            // Revocation deletes both consent and tickets. An older worker cannot repopulate the cache after off/on.
            c.execute("UPDATE releases SET checked=?1,latest=?2,ticket=NULL WHERE version=?3 AND ticket=?4 AND EXISTS(SELECT 1 FROM consent)",params![now,latest,v,format!("working:{ticket}")]).map_err(db)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consent_ticket_replay_and_revocation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = NoticeStore {
            // Match locate(): Windows TEMP can contain an 8.3 alias, not a safe storage root.
            dir: platform::normalize(&tmp.path().join("owned")).unwrap(),
        };
        let v = "1.0.0";
        assert!(store.observe(v).unwrap().is_none());
        store.configure(false).unwrap();
        assert!(!store.claim(v, Uuid::new_v4(), 100).unwrap());
        assert!(!store.dir.exists());
        store.configure(true).unwrap();
        let row = store.observe(v).unwrap().unwrap();
        let ticket = store.reserve(v, &row, 100).unwrap().unwrap();
        assert!(store.reserve(v, &row, 101).unwrap().is_none());
        assert!(!store.claim(v, ticket, 161).unwrap());
        assert!(store.claim(v, ticket, 110).unwrap());
        assert!(!store.claim(v, ticket, 111).unwrap());
        store.configure(false).unwrap();
        store.configure(true).unwrap();
        store.finish(v, ticket, 111, Some("9.0.0")).unwrap();
        assert_eq!(store.observe(v).unwrap(), Some(NoticeRow::default()));
        let t = store.reserve(v, &row, 120).unwrap().unwrap();
        assert!(store.claim(v, t, 120).unwrap());
        store.finish(v, t, 121, Some("2.0.0")).unwrap();
        assert_eq!(
            store.observe(v).unwrap().unwrap().latest.as_deref(),
            Some("2.0.0")
        );
    }
}
