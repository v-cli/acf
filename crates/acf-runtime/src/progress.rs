//! Reviewed progress is an immutable private run, not a new checkpoint field.
//! A host's summary is a report, not a claim that ACF executed or verified a test.
use crate::{
    App, Mount,
    observed_run::{receipt, run_id, same_scope},
    storage, text, time, val,
};
use acf_core::{Result, RunRecord, TaskState, err, hash};
use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

const DOMAIN: &str = "acf.pi-reviewed-success.v1";
const OPERATION: &str = "run.capture-success";

pub struct SuccessReport {
    pub task: Uuid,
    pub expected: u64,
    pub session: Uuid,
    pub event: Uuid,
    pub summary: String,
    pub sources: Vec<String>,
}

// Next-action edits do not invalidate previous results. A changed goal or
// evidence set must not silently inherit an earlier task's progress.
fn anchor(task: &TaskState) -> String {
    hash(
        json!([DOMAIN, task.task_id, task.goal, task.sources])
            .to_string()
            .as_bytes(),
    )
}

impl App {
    pub fn capture_success(
        &self,
        input: SuccessReport,
        expected_binding: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        text(&input.summary, 512)?;
        if input.session.is_nil()
            || input.event.is_nil()
            || input.expected == 0
            || input.expected > i64::MAX as u64
            || input.summary.trim() != input.summary
            || input.summary.chars().any(char::is_control)
            || !(1..=4).contains(&input.sources.len())
        {
            return Err(err(
                "invalid_input",
                "Expected a bounded single-line summary, 1-4 checked sources and valid event metadata",
            ));
        }
        let (registry, mount) = self.active(apply.is_some())?;
        let binding = self.require_capture_binding(&mount, expected_binding)?;
        let db = self
            .paths
            .state(&mount.scope, apply.is_some(), false)?
            .ok_or_else(|| err("not_found", "No task records in this mount"))?;
        let (task, needs_review) = self.capture_task(&db, &mount, input.task)?;
        if needs_review {
            return Err(err(
                "review_required",
                "Review task evidence before reporting success",
            ));
        }
        let id = run_id(DOMAIN, &mount.scope, input.task, input.session, input.event)?;
        let mut paths = input.sources;
        paths.sort();
        paths.dedup();
        let checked = self.evidence(&mount, &paths)?;
        let mut sources = task.sources.clone();
        for item in &checked {
            if !sources.contains(item) {
                if sources.iter().any(|s| s.path == item.path) {
                    return Err(err("review_required", "Evidence changed during review"));
                }
                sources.push(item.clone());
            }
        }
        if sources.len() > 32 {
            return Err(err("limit", "At most 32 combined evidence references"));
        }
        let metadata = json!({"schema":DOMAIN, "task_revision":input.expected, "task_anchor":anchor(&task),
            "report_sha256":hash(json!(checked).to_string().as_bytes())});
        let details = json!({"task_id":input.task,"expected_revision":input.expected,"host_binding":binding,
            "run_id":id,"action":input.summary,"outcome":"succeeded","visibility":"private",
            "sources":checked,"task_anchor":metadata["task_anchor"],"task_source_count":task.sources.len()});
        let preview = self.guard(OPERATION, &details, apply)?;
        match storage::get(&db, "run", id) {
            Ok(record) => {
                let review = self.checked(&mount, record)?;
                let saved = review
                    .get("record")
                    .ok_or_else(|| err("not_granted", "Run evidence is restricted"))?;
                let run: RunRecord = serde_json::from_value(saved.clone())
                    .map_err(|_| err("database", "Invalid progress run"))?;
                if !same_scope(&run.scope, &mount.scope)
                    || run.run_id != id
                    || run.task_id != input.task
                    || run.visibility != "private"
                    || run.revision != 1
                    || run.outcome != "succeeded"
                    || run.action != input.summary
                    || run.sources != sources
                    || saved["progress"] != metadata
                {
                    return Err(err(
                        "event_conflict",
                        "This event already has a different success report",
                    ));
                }
                if review["needs_review"] != false {
                    return Err(err(
                        "review_required",
                        "Review run evidence before retrying",
                    ));
                }
                return Ok(receipt("already_saved", Some(id)));
            }
            Err(e) if e.code == "not_found" => (),
            Err(e) => return Err(e),
        }
        if task.revision != input.expected {
            return Err(err("revision_conflict", "Stale task revision"));
        }
        if let Some(preview) = preview {
            return Ok(preview);
        }
        let at = time();
        let mut run = val(RunRecord {
            schema: "acf.run-record".into(),
            schema_version: 1,
            run_id: id,
            task_id: input.task,
            created_at: at.clone(),
            updated_at: at.clone(),
            revision: 1,
            visibility: "private".into(),
            action: input.summary,
            outcome: "succeeded".into(),
            scope: mount.scope.clone(),
            sources,
        })?;
        // The additional metadata lives in the same immutable v1 JSON object. No
        // separate event ledger, migration, task mutation or sharing operation.
        run["progress"] = metadata;
        storage::save(&db, "run", id, 0, &at, &run)?;
        drop(db);
        Ok(self.private_commit_receipt(registry, &mount, "runs", receipt("saved", Some(id))))
    }

    /// Only the newest reviewed report is eligible. Never substitute an older
    /// success when the latest one is stale, revoked or inconsistent.
    pub(super) fn latest_progress(
        &self,
        db: &Connection,
        mount: &Mount,
        task: &TaskState,
    ) -> Result<Value> {
        const LIMIT: usize = 100;
        let invalid = || err("database", "Inconsistent progress record");
        // Do not parse every JSON body in an unbounded history or trust an
        // arbitrary legacy run with outcome=succeeded as a reviewed report.
        let mut query = db
            .prepare(
                "SELECT id, revision, CASE WHEN length(CAST(body AS BLOB)) <= 1048576 THEN body END
             FROM records WHERE kind='run' ORDER BY updated DESC, id LIMIT ?1",
            )
            .map_err(storage::db)?;
        let mut rows = query.query([LIMIT + 1]).map_err(storage::db)?;
        let mut examined = 0;
        let task_id = task.task_id.to_string();
        let (id, revision, record) = loop {
            let Some(row) = rows.next().map_err(storage::db)? else {
                return Ok(json!({"state":"empty"}));
            };
            if examined == LIMIT {
                return Ok(json!({"state":"incomplete"}));
            }
            examined += 1;
            let body: String = row.get(2).map_err(|_| invalid())?;
            let record: Value = serde_json::from_str(&body).map_err(|_| invalid())?;
            if record["task_id"] == task_id && record["progress"]["schema"] == DOMAIN {
                break (
                    row.get::<_, String>(0).map_err(storage::db)?,
                    row.get::<_, u64>(1).map_err(storage::db)?,
                    record,
                );
            }
        };
        let run: RunRecord = serde_json::from_value(record.clone()).map_err(|_| invalid())?;
        let progress = &record["progress"];
        let recorded_revision = progress["task_revision"]
            .as_u64()
            .filter(|r| *r > 0)
            .ok_or_else(invalid)?;
        if !same_scope(&run.scope, &mount.scope)
            || run.schema != "acf.run-record"
            || run.schema_version != 1
            || run.run_id.to_string() != id
            || run.task_id != task.task_id
            || revision != 1
            || run.revision != revision
            || run.visibility != "private"
            || run.outcome != "succeeded"
            || run.sources.is_empty()
            || run.sources.len() > 32
            || run.action.len() > 512
            || run.action.trim().is_empty()
            || run.action.chars().any(char::is_control)
        {
            return Err(invalid());
        }
        let review = self.checked(mount, record.clone())?;
        if review.get("record").is_none() {
            return Ok(json!({"state":"restricted"}));
        }
        if review["needs_review"] != false
            || progress["task_anchor"] != anchor(task)
            || recorded_revision > task.revision
        {
            return Ok(json!({"state":"needs_review"}));
        }
        Ok(
            json!({"state":"available","reported_success":run.action,"task_revision":recorded_revision,"run_id":run.run_id}),
        )
    }
}
