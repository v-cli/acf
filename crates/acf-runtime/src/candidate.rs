use crate::{App, storage, text, time, val};
use acf_core::{Evidence, Memory, Result, Scope, err};
use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

const OPERATION: &str = "memory.propose";

fn canonical_sources(sources: &mut Vec<Evidence>) {
    sources.sort_unstable_by(|a, b| (&a.path, &a.sha256).cmp(&(&b.path, &b.sha256)));
    sources.dedup();
}

fn receipt(id: Uuid, revision: u64, record_status: &str, status: &str) -> Value {
    json!({
        "schema": "acf.private-candidate-receipt",
        "schema_version": 1,
        "status": status,
        "memory_id": id,
        "revision": revision,
        "record_status": record_status,
    })
}

fn existing(
    state: &Connection,
    scope: &Scope,
    kind: &str,
    title: &str,
    body: &str,
    sources: &[Evidence],
) -> Result<Option<Memory>> {
    // Search the authoritative table, not the bounded list or search output. Do not
    // require an index migration: existing add/verify/restore records participate.
    let mut query = state
        .prepare(
            "SELECT id, revision, body FROM records WHERE kind='memory'
             AND json_extract(body, '$.kind') = ?1 AND json_extract(body, '$.title') = ?2
             AND json_extract(body, '$.body') = ?3 ORDER BY id",
        )
        .map_err(storage::db)?;
    let mut rows = query.query([kind, title, body]).map_err(storage::db)?;
    while let Some(row) = rows.next().map_err(storage::db)? {
        let raw: String = row.get(2).map_err(storage::db)?;
        let mut record: Memory =
            serde_json::from_str(&raw).map_err(|_| err("database", "Invalid memory record"))?;
        canonical_sources(&mut record.sources);
        if record.sources != sources {
            continue;
        }
        let saved_id: String = row.get(0).map_err(storage::db)?;
        let revision: u64 = row.get(1).map_err(storage::db)?;
        // Exact source matches were already read through the current grants. Never
        // reveal an ID when the row doesn't belong to this scope or is inconsistent.
        if saved_id != record.id.to_string()
            || revision != record.revision
            || revision == 0
            || record.scope.node_id != scope.node_id
            || record.scope.mount_id != scope.mount_id
            || record.visibility != "private"
            || !matches!(record.status.as_str(), "candidate" | "verified")
        {
            return Err(err(
                "database",
                "Memory record does not match private storage",
            ));
        }
        return Ok(Some(record));
    }
    Ok(None)
}

impl App {
    /// Propose a private, evidence-backed candidate; never extract or publish a note automatically.
    pub fn propose_candidate(
        &self,
        kind: &str,
        title: &str,
        body: &str,
        paths: &[String],
        apply: Option<&str>,
    ) -> Result<Value> {
        self.propose_candidate_bound(kind, title, body, paths, None, apply)
    }

    /// A host must match its approved mount even when the request only finds a duplicate.
    pub fn propose_candidate_bound(
        &self,
        kind: &str,
        title: &str,
        body: &str,
        paths: &[String],
        expected_binding: Option<&str>,
        apply: Option<&str>,
    ) -> Result<Value> {
        acf_core::memory_folder(kind)?;
        text(title, 256)?;
        text(body, 8192)?;
        if title.chars().any(char::is_control) || paths.is_empty() {
            return Err(err(
                "invalid_input",
                "A single-line title and at least one source are required",
            ));
        }
        if paths.len() > 32 {
            return Err(err("limit", "At most 32 evidence references"));
        }
        let mut paths = paths.to_vec();
        paths.sort_unstable();
        paths.dedup();
        // Keep the mount/write lock through exact lookup and the single-row commit.
        // A concurrent candidate or legacy ACF write cannot change the lookup result
        // between our read and insert, and a concurrent grant change cannot bypass it.
        let (registry, mount) = self.active(apply.is_some())?;
        let binding = self.host_binding(&mount);
        if expected_binding.is_some_and(|expected| expected != binding) {
            return Err(err(
                "host_scope_changed",
                "Candidate belongs to a different host binding",
            ));
        }
        let mut sources = self.evidence(&mount, &paths)?;
        canonical_sources(&mut sources);
        let details = json!({
            "host_binding": binding,
            "kind": kind,
            "title": title,
            "body": body,
            "sources": sources,
            "status": "candidate",
            "visibility": "private",
        });
        // Validate approval against this snapshot even for a retry that now finds a match.
        let preview = self.guard(OPERATION, &details, apply)?;
        let state = self.paths.state(&mount.scope, apply.is_some(), false)?;
        if let Some(state) = &state
            && let Some(record) = existing(state, &mount.scope, kind, title, body, &sources)?
        {
            return Ok(receipt(
                record.id,
                record.revision,
                &record.status,
                "already_present",
            ));
        }
        if let Some(preview) = preview {
            return Ok(preview);
        }
        let state = match state {
            Some(state) => state,
            None => self.state(&mount.scope, true)?,
        };
        let id = Uuid::new_v4();
        let at = time();
        let record = val(Memory {
            schema: "acf.memory".into(),
            schema_version: 1,
            id,
            created_at: at.clone(),
            updated_at: at.clone(),
            revision: 1,
            kind: kind.into(),
            title: title.into(),
            status: "candidate".into(),
            visibility: "private".into(),
            scope: mount.scope.clone(),
            sources,
            body: body.into(),
        })?;
        storage::save(&state, "memory", id, 0, &at, &record)?;
        drop(state);
        Ok(self.private_commit_receipt(
            registry,
            &mount,
            "memories",
            receipt(id, 1, "candidate", "saved"),
        ))
    }
}
