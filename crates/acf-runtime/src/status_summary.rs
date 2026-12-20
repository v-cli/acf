//! Explicit export of a disposable, non-authoritative project status snapshot.
use crate::{App, Mount, project};
use acf_core::{Result, err, hash};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::fmt::Write;

const ACTION: &str = "status.write-summary";
pub(crate) const PATH: &str = ".acf/status.local.md";
const MARKER: &str = "<!-- acf:status-summary v1 ";

pub(crate) fn managed(text: &str) -> bool {
    text.split_once('\n').is_some_and(|(header, body)| {
        header
            .strip_prefix(MARKER)
            .and_then(|s| s.strip_suffix(" -->"))
            == Some(hash(body.as_bytes()).as_str())
    })
}

impl App {
    pub fn status_summary(&self, include_grant_paths: bool, apply: Option<&str>) -> Result<Value> {
        let issued = Self::preview_time(apply)?;
        // Hold a read transaction through apply. In DELETE journal mode a
        // grant replacement or detach cannot commit while this snapshot is read.
        let registry = self.registry(false)?;
        let registration = self.lookup(registry.as_deref())?;
        let node = self.p.node()?;
        if let Some(m) = &registration
            && self.mount_mismatch(m, node.as_ref()).is_some()
        {
            return Err(err(
                "mount_conflict",
                "Project identity changed; summary not written. See acf status --explain",
            ));
        }
        let node = node.ok_or_else(|| {
            err(
                "invalid_target",
                "A project declaration is required; no .acf/ directory will be created",
            )
        })?;
        let before = self.p.read_status_summary(node.node_id)?;
        if before.as_deref().is_some_and(|text| !managed(text)) {
            return Err(err(
                "summary_conflict",
                "Existing status.local.md is not an intact ACF summary; move it aside to keep it and preview again",
            ));
        }

        let timestamp = DateTime::<Utc>::from_timestamp(issued, 0)
            .ok_or_else(|| err("invalid_input", "Invalid snapshot time"))?
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let instructions = self.instructions_report(false).ok();
        let after = render(
            &timestamp,
            registration.as_ref(),
            instructions.as_ref(),
            include_grant_paths,
        )?;
        if after.len() > project::LIMIT {
            return Err(err(
                "limit",
                "Status summary exceeds the project text limit",
            ));
        }
        let change = match before.as_deref() {
            None => "create",
            Some(old) if old == after => "unchanged",
            Some(_) => "edit",
        };
        let details = json!({
            "path": PATH,
            "change": change,
            "include_grant_paths": include_grant_paths,
            "before_sha256": before.as_ref().map(|s| hash(s.as_bytes())),
            // Even a grant replacement that leaves both counts unchanged makes
            // the preview stale. Do not return private mount fields or old paths.
            "state_sha256": hash(json!([node, registration]).to_string().as_bytes()),
            "after": after,
        });
        if let Some(preview) = self.guard_at(ACTION, &details, apply, issued)? {
            return Ok(preview);
        }
        if change != "unchanged" {
            self.p
                .write_status_summary(node.node_id, before.as_deref(), &after)?;
        }
        Ok(
            json!({"operation":ACTION,"applied":true,"path":PATH,"change":change,"sha256":hash(after.as_bytes())}),
        )
    }
}

fn render(
    timestamp: &str,
    mount: Option<&Mount>,
    instructions: Option<&Value>,
    paths: bool,
) -> Result<String> {
    let mut body = format!(
        "# ACF local status\n\nGenerated snapshot; may be stale. Not a source of authorization or recovery.\nRun `acf status --explain` for live diagnostics.\n\n- Snapshot time (UTC): {timestamp}\n- Project declaration: present\n"
    );
    let state = match mount {
        Some(m) if m.active => "active",
        Some(_) => "detached",
        None => "absent",
    };
    let grants = mount
        .filter(|m| m.active)
        .map_or(&[][..], |m| m.grants.as_slice());
    let required = grants.iter().filter(|g| g.required).count();
    let ins_state = instructions
        .and_then(|i| i["state"].as_str())
        .unwrap_or("unavailable");
    writeln!(body, "- Local mount: {state}\n- Active source grants: {} ({required} required)\n- Instructions: {ins_state}", grants.len()).unwrap();
    if let Some(version) = instructions.and_then(|i| i["block_version"].as_str()) {
        writeln!(body, "- Instruction block version: {version}").unwrap();
    }
    body.push_str("- Host load: unknown\n");
    if paths {
        body.push_str("\n## Granted paths (at snapshot time)\n\n");
        if grants.is_empty() {
            body.push_str("No active grants.\n");
        }
        for grant in grants {
            if grant.required || !project::directory_grant(&grant.path) {
                project::validate_path(&grant.path)?;
            }
            // Render untrusted path characters literally, not as links or HTML.
            let label = if grant.required { "rule" } else { "source" };
            writeln!(body, "    {label}: {:?}", grant.path).unwrap();
        }
    }
    Ok(format!("{MARKER}{} -->\n{body}", hash(body.as_bytes())))
}
