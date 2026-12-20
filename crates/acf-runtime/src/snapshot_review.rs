//! Review only fixed, regenerable snapshots for manual cleanup. Linux has no
//! unlink operation conditional on the reviewed file identity and contents.
use crate::{App, overview_view, project::VIEW_PATH, status_summary};
use acf_core::{Result, err, hash};
use serde_json::{Value, json};

impl App {
    pub fn review_snapshot(&self, kind: &str) -> Result<Value> {
        // Detached registrations still identify their original working copies.
        // Do not attach, inspect grants, open the private state, or render a view.
        let registry = self.registry(false)?;
        let mount = self.lookup(registry.as_deref())?.ok_or_else(|| {
            err(
                "not_attached",
                "Snapshot review requires a matching local registration",
            )
        })?;
        let node = self.p.node()?;
        if self.mount_mismatch(&mount, node.as_ref()).is_some() {
            return Err(err(
                "mount_conflict",
                "Project identity changed; snapshot not inspected",
            ));
        }
        let node = node.ok_or_else(|| {
            err(
                "invalid_target",
                "Snapshot review requires a project declaration",
            )
        })?;
        let (path, target, before, is_intact) = match kind {
            "overview" => {
                let (target, text) = self.p.read_overview_target(node.node_id)?;
                let intact = text
                    .as_deref()
                    .and_then(overview_view::managed_content)
                    .is_some();
                (VIEW_PATH, target, text, intact)
            }
            "status" => {
                let (target, text) = self.p.read_status_review_target(node.node_id)?;
                let intact = text.as_deref().is_some_and(status_summary::managed);
                (status_summary::PATH, target, text, intact)
            }
            _ => {
                return Err(err(
                    "invalid_input",
                    "Select the overview or status snapshot",
                ));
            }
        };
        let (state, next_step) = match (before.is_some(), is_intact) {
            (false, _) => ("missing", "There is no snapshot at this path."),
            (true, false) => (
                "unrecognized",
                "Preserve this file; it may contain manual edits.",
            ),
            (true, true) => (
                "intact",
                "For manual cleanup only. Confirm the path and recheck in a workspace with no concurrent writers. Existing copies are not recalled.",
            ),
        };
        Ok(json!({
            "schema": "acf.snapshot-review",
            "schema_version": 1,
            "path": path,
            "state": state,
            "mount_state": if mount.active { "active" } else { "detached" },
            "review_fingerprint": is_intact.then(|| hash(json!([path, mount.scope, target]).to_string().as_bytes())),
            "next_step": next_step,
        }))
    }
}
