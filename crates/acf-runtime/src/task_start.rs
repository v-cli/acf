//! Host-neutral bootstrap: no prior task ID, no new schema or transcript storage.
use crate::{App, storage, text, texts, time, val};
use acf_core::{Result, TaskState, err, hash};
use serde_json::{Value, json};
use uuid::{Builder, Uuid};

pub struct TaskStart {
    pub event: Uuid,
    pub goal: String,
    pub next: Vec<String>,
    pub sources: Vec<String>,
}

impl App {
    /// Preview or apply a first checkpoint. The row itself is the replay marker.
    pub fn start_task(
        &self,
        input: TaskStart,
        expected_binding: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        text(&input.goal, 4096)?;
        texts(&input.next)?;
        if input.event.is_nil()
            || input.goal.chars().any(char::is_control)
            || input
                .next
                .iter()
                .any(|step| step.chars().any(char::is_control))
        {
            return Err(err(
                "invalid_input",
                "A stable event and single-line task fields are required",
            ));
        }
        let (registry, mount) = self.active(apply.is_some())?;
        let binding = self.host_binding(&mount);
        if binding != expected_binding {
            return Err(err(
                "host_scope_changed",
                "Task start belongs to a different host binding",
            ));
        }
        let sources = self.evidence(&mount, &input.sources)?;
        let key = hash(
            json!(["acf.task-start.v1", mount.scope, input.event])
                .to_string()
                .as_bytes(),
        );
        let bytes = Uuid::parse_str(&key[..32]).map_err(|_| err("internal", "Invalid task key"))?;
        let id = Builder::from_custom_bytes(*bytes.as_bytes()).into_uuid();
        let details = json!({"host_binding":binding,"task_id":id,"goal":input.goal,
            "next_actions":input.next,"sources":sources,"visibility":"private"});
        let preview = self.guard("task.start", &details, apply)?;
        let state = self.paths.state(&mount.scope, apply.is_some(), false)?;
        let receipt = |status: &str| {
            json!({"schema":"acf.task-start-receipt", "schema_version":1,
            "status":status,"task_id":id,"revision":1})
        };
        if let Some(db) = &state {
            match storage::get(db, "task", id) {
                Ok(record) => {
                    if self
                        .checked(&mount, record.clone())?
                        .get("record")
                        .is_none()
                    {
                        return Err(err("not_granted", "Task evidence is restricted"));
                    }
                    let task: TaskState = serde_json::from_value(record)
                        .map_err(|_| err("database", "Invalid task record"))?;
                    if task.scope.node_id != mount.scope.node_id
                        || task.scope.mount_id != mount.scope.mount_id
                        || task.task_id != id
                        || task.visibility != "private"
                    {
                        return Err(err("database", "Task does not match the active mount"));
                    }
                    // A v1 checkpoint can be completely replaced. After an edit we cannot
                    // attest the original payload, so never re-create or replay it.
                    if task.revision != 1 {
                        return Err(err(
                            "revision_conflict",
                            "Task has advanced; resume the current revision",
                        ));
                    }
                    if task.goal != input.goal
                        || task.next_actions != input.next
                        || task.sources != sources
                        || !task.hypotheses.is_empty()
                    {
                        return Err(err(
                            "event_conflict",
                            "Event already used for a different task start",
                        ));
                    }
                    return Ok(receipt("already_saved"));
                }
                Err(e) if e.code == "not_found" => (),
                Err(e) => return Err(e),
            }
        }
        if let Some(preview) = preview {
            return Ok(preview);
        }
        let db = match state {
            Some(db) => db,
            None => self.state(&mount.scope, true)?,
        };
        let at = time();
        let record = val(TaskState {
            schema: "acf.task-state".into(),
            schema_version: 1,
            task_id: id,
            created_at: at.clone(),
            updated_at: at.clone(),
            revision: 1,
            visibility: "private".into(),
            scope: mount.scope.clone(),
            goal: input.goal,
            hypotheses: vec![],
            next_actions: input.next,
            sources,
        })?;
        storage::save(&db, "task", id, 0, &at, &record)?;
        drop(db);
        Ok(self.private_commit_receipt(registry, &mount, "tasks", receipt("saved")))
    }

    /// Host reads are bound inside the same registry transaction as the evidence checks.
    pub fn resolve_task_for_host(&self, expected: &str) -> Result<Value> {
        self.resolve_with_options(Some(expected), false)
    }

    pub fn resolve_with_options(
        &self,
        expected: Option<&str>,
        with_progress: bool,
    ) -> Result<Value> {
        let (_registry, mount) = self.active(false)?;
        let Some(expected) = expected else {
            return self.resolve_for_mount(&mount, with_progress);
        };
        if self.host_binding(&mount) != expected {
            return Err(err(
                "host_scope_changed",
                "Task resolution belongs to a different host binding",
            ));
        }
        let mut result = self.resolve_for_mount(&mount, with_progress)?;
        result["host_binding"] = json!(expected);
        // Do not send private hypotheses, timestamps, source paths, or review details to Pi.
        result.as_object_mut().unwrap().remove("source_review");
        if let Some(record) = result.get_mut("record").and_then(Value::as_object_mut) {
            record.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "task_id" | "revision" | "goal" | "next_actions"
                )
            });
        }
        Ok(result)
    }

    /// Resolve only an unambiguous, current task. Never choose the newest of several.
    pub fn resolve_task(&self) -> Result<Value> {
        self.resolve_with_options(None, false)
    }

    fn resolve_for_mount(&self, mount: &crate::Mount, with_progress: bool) -> Result<Value> {
        let mut result = json!({"schema":"acf.task-resolution","schema_version":1,"state":"empty"});
        let Some(db) = self.paths.state(&mount.scope, false, false)? else {
            return Ok(result);
        };
        // Keep the task and optional progress query on the same private snapshot.
        db.execute_batch("PRAGMA temp_store=MEMORY; BEGIN;")
            .map_err(storage::db)?;
        const LIMIT: usize = 100;
        let mut query = db
            .prepare(
                "SELECT id, revision, CASE WHEN length(CAST(body AS BLOB)) <= 1048576 THEN body END
             FROM records WHERE kind='task' ORDER BY updated DESC,id LIMIT ?1",
            )
            .map_err(storage::db)?;
        let mut rows = query.query([LIMIT + 1]).map_err(storage::db)?;
        let invalid = || err("database", "Invalid or oversized task record");
        let mut selected = None;
        let mut examined = 0;
        while let Some(row) = rows.next().map_err(storage::db)? {
            if examined == LIMIT {
                result["state"] = json!("incomplete");
                return Ok(result);
            }
            examined += 1;
            let body: String = row.get(2).map_err(|_| invalid())?;
            let task: TaskState = serde_json::from_str(&body).map_err(|_| invalid())?;
            if task.schema != "acf.task-state"
                || task.schema_version != 1
                || task.scope.node_id != mount.scope.node_id
                || task.scope.mount_id != mount.scope.mount_id
                || task.visibility != "private"
                || task.revision == 0
                || task.revision != row.get::<_, u64>(1).map_err(storage::db)?
                || task.task_id.to_string() != row.get::<_, String>(0).map_err(storage::db)?
            {
                return Err(invalid());
            }
            if task
                .sources
                .iter()
                .any(|e| !crate::project::is_granted(&mount.grants, &e.path))
            {
                result["state"] = json!("restricted");
                continue;
            }
            if selected.is_some() {
                result["state"] = json!("ambiguous");
                return Ok(result);
            }
            selected = Some(task);
        }
        if let Some(task) = selected {
            let review = self.checked(mount, val(&task)?)?;
            if review["needs_review"] == false {
                if with_progress {
                    result["progress"] = self.latest_progress(&db, mount, &task)?;
                }
                result["state"] = json!("available");
                result["record"] = review["record"].clone();
            } else {
                result["state"] = json!("needs_review");
                result["task_id"] = review["record"]["task_id"].clone();
                result["source_review"] = review["source_review"].clone();
            }
        }
        Ok(result)
    }
}
