use crate::{App, Mount, storage, time, val};
use acf_core::{Result, RunRecord, Scope, TaskState, err, hash};
use serde_json::{Value, json};
use uuid::{Builder, Uuid};

const OPERATION: &str = "run.capture-failures";

/// The host supplies stable opaque IDs, never tool arguments, output or chat text.
#[derive(Debug)]
pub struct ObservedRun {
    pub task: Uuid,
    pub expected: u64,
    pub session: Uuid,
    pub event: Uuid,
    pub failed_tools: u16,
}

pub(super) fn run_id(
    domain: &str,
    scope: &Scope,
    task: Uuid,
    session: Uuid,
    event: Uuid,
) -> Result<Uuid> {
    let key = json!([domain, scope.node_id, scope.mount_id, task, session, event]);
    let digest = hash(key.to_string().as_bytes());
    let bytes = Uuid::parse_str(&digest[..32])
        .map_err(|_| err("internal", "Unable to derive run identifier"))?;
    // Separate these IDs from explicit, randomly generated v4 run IDs.
    Ok(Builder::from_custom_bytes(*bytes.as_bytes()).into_uuid())
}

pub(super) fn same_scope(a: &Scope, b: &Scope) -> bool {
    a.node_id == b.node_id && a.mount_id == b.mount_id
}

pub(super) fn receipt(status: &str, run: Option<Uuid>) -> Value {
    json!({
        "schema": "acf.observed-run-receipt",
        "schema_version": 1,
        "status": status,
        "run_id": run,
        "revision": run.map(|_| 1),
    })
}

impl App {
    pub(super) fn require_capture_binding(&self, mount: &Mount, expected: &str) -> Result<String> {
        let binding = self.host_binding(mount);
        if binding != expected {
            return Err(err(
                "host_scope_changed",
                "Host binding no longer matches the active mount",
            ));
        }
        Ok(binding)
    }

    pub(super) fn capture_task(
        &self,
        state: &rusqlite::Connection,
        mount: &Mount,
        id: Uuid,
    ) -> Result<(TaskState, bool)> {
        let parent = self.checked(mount, storage::get(state, "task", id)?)?;
        let task: TaskState = serde_json::from_value(
            parent
                .get("record")
                .cloned()
                .ok_or_else(|| err("not_granted", "Task evidence is restricted"))?,
        )
        .map_err(|_| err("database", "Invalid task record"))?;
        if task.task_id != id || !same_scope(&task.scope, &mount.scope) {
            return Err(err("database", "Task does not match the active mount"));
        }
        Ok((task, parent["needs_review"] != false))
    }

    /// Check the selected current checkpoint without returning private text or reference paths.
    pub fn capture_target(&self, id: Uuid, expected: u64, expected_binding: &str) -> Result<Value> {
        if expected == 0 || expected > i64::MAX as u64 {
            return Err(err("invalid_input", "A positive task revision is required"));
        }
        let (_registry, mount) = self.active(false)?;
        let binding = self.require_capture_binding(&mount, expected_binding)?;
        let state = self.state(&mount.scope, false)?;
        let (task, needs_review) = self.capture_task(&state, &mount, id)?;
        if task.revision != expected {
            return Err(err("revision_conflict", "Stale task revision"));
        }
        if needs_review {
            return Err(err(
                "review_required",
                "Review the task evidence before recording",
            ));
        }
        Ok(
            json!({"schema":"acf.run-capture-target", "schema_version":1,
            "task_id":id, "revision":expected, "host_binding":binding}),
        )
    }

    /// Preview or persist a single observed Pi failure. It never approves subsequent events.
    pub fn capture_failures(
        &self,
        input: &ObservedRun,
        expected_binding: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        if input.expected == 0
            || input.expected > i64::MAX as u64
            || input.session.is_nil()
            || input.event.is_nil()
            || input.failed_tools > 256
        {
            return Err(err("invalid_input", "Invalid observed run metadata"));
        }
        // The registry write lock serializes writes with each other and with grant changes.
        let (registry, mount) = self.active(apply.is_some())?;
        let binding = self.require_capture_binding(&mount, expected_binding)?;
        let state = self
            .paths
            .state(&mount.scope, apply.is_some(), false)?
            .ok_or_else(|| err("not_found", "No task records in this mount"))?;
        let (task, needs_review) = self.capture_task(&state, &mount, input.task)?;

        let id = run_id(
            "acf.pi-tool-failures.v1",
            &mount.scope,
            input.task,
            input.session,
            input.event,
        )?;
        // This v1 summary doubles as the canonical payload for replay comparisons.
        let action = format!(
            "Pi completed turn: failed tool calls = {}.",
            input.failed_tools
        );
        let exists = match storage::get(&state, "run", id) {
            Ok(run) => {
                let checked = self.checked(&mount, run)?;
                let run: RunRecord = serde_json::from_value(
                    checked
                        .get("record")
                        .cloned()
                        .ok_or_else(|| err("not_granted", "Run evidence is restricted"))?,
                )
                .map_err(|_| err("database", "Invalid run record"))?;
                if run.run_id != id
                    || !same_scope(&run.scope, &mount.scope)
                    || run.task_id != input.task
                    || run.revision != 1
                    || run.visibility != "private"
                    || run.outcome != "failed"
                    || run.action != action
                {
                    return Err(err(
                        "event_conflict",
                        "This event already has a different run record",
                    ));
                }
                true
            }
            Err(error) if error.code == "not_found" => false,
            Err(error) => return Err(error),
        };
        if !exists && task.revision != input.expected {
            return Err(err("revision_conflict", "Stale task revision"));
        }
        if input.failed_tools == 0 {
            return Ok(receipt("skipped", None));
        }
        if !exists && needs_review {
            return Err(err(
                "review_required",
                "Review the task evidence before recording",
            ));
        }
        // Bind approval to the workspace/grants, selected revision, event and exact summary,
        // but not to saved/already-saved: retrying the same approved event is safe.
        let details = json!({
            "task_id": input.task,
            "expected_revision": input.expected,
            "host_binding": binding,
            "run_id": id,
            "action": action,
            "outcome": "failed",
            "visibility": "private",
        });
        if let Some(preview) = self.guard(OPERATION, &details, apply)? {
            return Ok(preview);
        }
        if exists {
            return Ok(receipt("already_saved", Some(id)));
        }
        let at = time();
        let run = val(RunRecord {
            schema: "acf.run-record".into(),
            schema_version: 1,
            run_id: id,
            created_at: at.clone(),
            updated_at: at.clone(),
            revision: 1,
            task_id: input.task,
            visibility: "private".into(),
            action,
            outcome: "failed".into(),
            scope: mount.scope.clone(),
            sources: task.sources,
        })?;
        // The durable run row is the replay marker; both are committed by one INSERT.
        storage::save(&state, "run", id, 0, &at, &run)?;
        drop(state);
        Ok(self.private_commit_receipt(registry, &mount, "runs", receipt("saved", Some(id))))
    }
}
