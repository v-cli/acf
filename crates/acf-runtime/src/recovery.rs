//! Reconstruct only the minimal project declaration from this working copy's
//! existing registration. The registry, grants and private state are not edited.
use crate::{
    App,
    project::{DECLARATION_PATH, Node, RestoreTarget},
};
use acf_core::{Result, err, hash};
use serde_json::{Value, json};

const ACTION: &str = "node.restore-declaration";

impl App {
    pub fn restore_declaration(&self, apply: Option<&str>) -> Result<Value> {
        // Keep one read snapshot through the project write. A concurrent
        // registration change cannot commit during recovery.
        let registry = self.registry(false)?;
        let mount = self.lookup(registry.as_deref())?.ok_or_else(|| {
            err(
                "not_attached",
                "No existing local registration; nothing to recover",
            )
        })?;
        if mount.identity != self.p.identity {
            return Err(err(
                "mount_conflict",
                "The project directory does not match the local registration; use the original working copy",
            ));
        }
        if mount.external {
            return Err(err(
                "invalid_target",
                "An external mount does not have a project declaration to restore",
            ));
        }
        let target = self.p.missing_declaration_target()?.ok_or_else(|| {
            err(
                "node_conflict",
                "A declaration entry already exists; recovery never replaces it",
            )
        })?;
        // This schema has only a version and a Node ID. The registration is
        // sufficient to reconstruct it; it is not a backup of project files.
        let node = Node::declaration(mount.scope.node_id);
        let details = json!({
            "path": DECLARATION_PATH,
            "create_directory": target == RestoreTarget::NewDirectory,
            "source": "local_registry",
            "mount_state": if mount.active { "active" } else { "detached" },
            "state_sha256": hash(json!([mount, target]).to_string().as_bytes()),
            "after": node.render(),
        });
        if let Some(preview) = self.guard(ACTION, &details, apply)? {
            return Ok(preview);
        }
        self.p.restore_declaration(&target, &node)?;
        if !matches!(self.p.node(), Ok(Some(current)) if current.node_id == node.node_id) {
            return Err(err(
                "recovery_unverified",
                "Recovery wrote a declaration but could not verify it at the project path; inspect the directory before retrying",
            ));
        }
        Ok(json!({
            "operation": ACTION, "applied": true, "path": DECLARATION_PATH,
            "change": "create", "node_id": node.node_id,
            "mount_state": details["mount_state"],
        }))
    }
}
