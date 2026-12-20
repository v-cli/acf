use crate::{App, markdown, storage, text, time};
use acf_core::{Result, err, filename};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;
impl App {
    /// A redacted run snapshot. Use the caller's public summary, never the private
    /// action text, mount path or raw local evidence. Preview shows every copied ID.
    pub fn export_run(
        &self,
        id: Uuid,
        keywords: &str,
        summary: &str,
        language: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        markdown::publication_language(language)?;
        text(summary, 4096)?;
        let (_lock, m) = self.active(apply.is_some())?;
        if m.external {
            return Err(err(
                "not_granted",
                "External mount may not write project files",
            ));
        }
        let state = self.state(&m.scope, false)?;
        let v = self.checked(&m, storage::get(&state, "run", id)?)?;
        let run = v
            .get("record")
            .ok_or_else(|| err("not_granted", "Run evidence is restricted"))?;
        let task: Uuid = serde_json::from_value(run["task_id"].clone())
            .map_err(|_| err("database", "Invalid run task ID"))?;
        let parent = self.checked(&m, storage::get(&state, "task", task)?)?;
        if parent.get("record").is_none() {
            return Err(err("not_granted", "Task evidence is restricted"));
        }
        if v["needs_review"] != false {
            return Err(err(
                "review_required",
                "Run evidence has changed or is unavailable; review it before exporting",
            ));
        }
        let date = DateTime::parse_from_rfc3339(
            run["created_at"]
                .as_str()
                .ok_or_else(|| err("database", "Invalid run timestamp"))?,
        )
        .map_err(|_| err("database", "Invalid run timestamp"))?
        .with_timezone(&Utc)
        .date_naive();
        let mut name = filename(date, keywords, None)?;
        if self.p.name_taken("records", "runs", &name)? {
            name = filename(date, keywords, Some(&id.simple().to_string()[..8]))?;
            if self.p.name_taken("records", "runs", &name)? {
                return Err(err(
                    "name_conflict",
                    "Review existing reports before exporting another",
                ));
            }
        }
        let path = format!(".acf/records/runs/{name}");
        let excerpt = markdown::summary(summary);
        let details = json!({
            "mount": m.scope, "create": path, "title": keywords, "language": language,
            "summary": excerpt, "public_summary": summary, "visibility": "project",
            "node_id": m.scope.node_id, "task_id": task, "source_run_id": id,
            "source_revision": run["revision"], "created_at": run["created_at"],
            "updated_at": run["updated_at"], "reported_outcome": run["outcome"],
            "needs_review": false,
        });
        if let Some(pre) = self.guard("run.export", &details, apply)? {
            return Ok(pre);
        }
        let header = markdown::frontmatter(&format!(
            "schema: acf.run-report\nschema_version: 1\nsource_run_id: \"{id}\"\ncreated_at: {}\nupdated_at: {}\nsource_revision: {}\ntask_id: {}\ntitle: {}\nkind: run-report\nsummary: {}\nvisibility: project\nexported_at: \"{}\"\noutcome: {}\nneeds_review: {}\nscope:\n  node_id: \"{}\"\nevidence_refs: []",
            run["created_at"],
            run["updated_at"],
            run["revision"],
            run["task_id"],
            markdown::scalar(keywords),
            markdown::scalar(&excerpt),
            time(),
            markdown::scalar(
                run["outcome"]
                    .as_str()
                    .ok_or_else(|| err("database", "Invalid run outcome"))?
            ),
            v["needs_review"],
            m.scope.node_id,
        ));
        let note = format!("{header}\n## Result\n\n{summary}\n");
        self.p.publish("records", "runs", &name, &note)?;
        Ok(json!({"applied":true,"path":path,"source_run_id":id,"source_revision":run["revision"]}))
    }
}
