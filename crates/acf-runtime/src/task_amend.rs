use crate::{App, storage, texts, time};
use acf_core::{Result, TaskState, err};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

const OPERATION: &str = "task.amend-next";

fn receipt(id: Uuid, revision: u64, status: &str) -> Value {
    json!({
        "schema": "acf.task-amendment-receipt",
        "schema_version": 1,
        "task_id": id,
        "revision": revision,
        "status": status,
    })
}

impl App {
    /// Amend only next actions on an existing checkpoint; never infer task changes from a run.
    pub fn amend_next(
        &self,
        id: Uuid,
        expected: u64,
        add: &[String],
        remove: &[String],
        apply: Option<&str>,
    ) -> Result<Value> {
        self.amend_next_bound(id, expected, add, remove, None, apply)
    }

    pub fn amend_next_bound(
        &self,
        id: Uuid,
        expected: u64,
        add: &[String],
        remove: &[String],
        expected_binding: Option<&str>,
        apply: Option<&str>,
    ) -> Result<Value> {
        if expected == 0 || expected >= i64::MAX as u64 || (add.is_empty() && remove.is_empty()) {
            return Err(err(
                "invalid_input",
                "A positive expected revision and at least one next action change are required",
            ));
        }
        texts(add)?;
        texts(remove)?;
        let additions: HashSet<_> = add.iter().collect();
        let removals: HashSet<_> = remove.iter().collect();
        if additions.len() != add.len()
            || removals.len() != remove.len()
            || !additions.is_disjoint(&removals)
            || add.iter().any(|item| item.chars().any(char::is_control))
        {
            return Err(err(
                "invalid_input",
                "Changes must be distinct and disjoint; new actions must be single-line text",
            ));
        }
        // Apply serializes with other local writes and grant changes; preview is read-only.
        let (registry, mount) = self.active(apply.is_some())?;
        let binding = self.host_binding(&mount);
        if expected_binding.is_some_and(|value| value != binding) {
            return Err(err(
                "host_scope_changed",
                "Task amendment belongs to a different host binding",
            ));
        }
        let state = self
            .paths
            .state(&mount.scope, apply.is_some(), false)?
            .ok_or_else(|| err("not_found", "No task records in this mount"))?;
        let mut record = storage::get(&state, "task", id)?;
        let review = self.checked(&mount, record.clone())?;
        if review.get("record").is_none() {
            return Err(err("not_granted", "Task evidence is restricted"));
        }
        let task: TaskState = serde_json::from_value(record.clone())
            .map_err(|_| err("database", "Invalid task record"))?;
        if task.task_id != id
            || task.scope.node_id != mount.scope.node_id
            || task.scope.mount_id != mount.scope.mount_id
        {
            return Err(err("database", "Task does not match the active mount"));
        }
        if task.revision != expected {
            return Err(err("revision_conflict", "Stale task revision"));
        }
        let old: HashSet<_> = task.next_actions.iter().collect();
        let to_remove: Vec<_> = remove.iter().filter(|item| old.contains(item)).collect();
        let to_add: Vec<_> = add.iter().filter(|item| !old.contains(item)).collect();
        if to_remove.is_empty() && to_add.is_empty() {
            return if apply.is_some() {
                Err(err("stale_preview", "There is no change to approve"))
            } else {
                Ok(receipt(id, expected, "skipped"))
            };
        }
        let next: Vec<_> = task
            .next_actions
            .iter()
            .filter(|item| !removals.contains(item))
            .chain(to_add.iter().copied())
            .cloned()
            .collect();
        texts(&next)?;
        if review["needs_review"] != false {
            return Err(err(
                "review_required",
                "Review the task evidence before amending",
            ));
        }
        let details = json!({
            "task_id": id,
            "expected_revision": expected,
            "host_binding": binding,
            "add_next": to_add,
            "remove_next": to_remove,
            "visibility": "private",
        });
        if let Some(preview) = self.guard(OPERATION, &details, apply)? {
            return Ok(preview);
        }
        // Patch just the three mutable fields; preserve unrelated and forward-compatible data.
        let at = time();
        record["next_actions"] = json!(next);
        record["updated_at"] = json!(at);
        record["revision"] = json!(expected + 1);
        storage::save(&state, "task", id, expected, &at, &record)?;
        drop(state);
        Ok(self.private_commit_receipt(
            registry,
            &mount,
            "tasks",
            receipt(id, expected + 1, "updated"),
        ))
    }
}
