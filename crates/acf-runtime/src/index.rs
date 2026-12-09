//! Drift index, not a second source of truth. Store fingerprints only; deleted
//! or revoked source names are never disclosed by status.
use crate::{App, project, storage::db};
use acf_core::Result;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::BTreeMap;
impl App {
    pub fn index(&self, refresh: bool) -> Result<Value> {
        let (_registry, m) = self.active(refresh)?;
        let mut conn = self.paths.index(&m.scope, refresh)?;
        let initialized = conn.is_some();
        let mut previous = BTreeMap::new();
        if let Some(c) = &conn {
            let mut q = c.prepare("SELECT path,sha FROM sources").map_err(db)?;
            for row in q
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(db)?
            {
                let (p, h) = row.map_err(db)?;
                previous.insert(p, h);
            }
        }
        let mut changes = vec![];
        let mut unavailable = vec![];
        let mut current = BTreeMap::new();
        for g in m
            .grants
            .iter()
            .filter(|g| !project::directory_grant(&g.path))
        {
            match self.p.source(&g.path) {
                Ok((_, e)) => {
                    if previous.get(&g.path) != Some(&e.sha256) {
                        changes.push(json!({"path":g.path,"change":if previous.contains_key(&g.path){"modified"}else{"new"}}))
                    }
                    current.insert(g.path.clone(), e.sha256);
                }
                Err(_) => {
                    unavailable.push(g.path.clone());
                    if previous.contains_key(&g.path) {
                        changes.push(json!({"path":g.path,"change":"unavailable"}))
                    }
                }
            }
        }
        if refresh && previous != current {
            let tx = conn.as_mut().unwrap().transaction().map_err(db)?;
            for path in previous.keys().filter(|p| !current.contains_key(*p)) {
                tx.execute("DELETE FROM sources WHERE path=?", [path])
                    .map_err(db)?;
            }
            for (p, h) in &current {
                if previous.get(p) != Some(h) {
                    tx.execute("INSERT INTO sources VALUES (?,?) ON CONFLICT(path) DO UPDATE SET sha=excluded.sha",params![p,h]).map_err(db)?;
                }
            }
            tx.commit().map_err(db)?;
        }
        Ok(
            json!({"index_present":initialized,"changes":changes,"unavailable":unavailable,"refreshed":refresh,"scope":m.scope}),
        )
    }
}
