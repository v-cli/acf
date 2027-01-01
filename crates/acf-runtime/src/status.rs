//! Read-only diagnostics. Project declarations and the local registration are
//! consulted independently so a conflict is explainable without opening state.
use crate::{App, Mount, project::Node};
use serde_json::{Value, json};

// Diagnostic only: matching individual components never authorizes a mount.
fn identity_checks(registered: &str, current: &str, node_match: Option<bool>) -> Value {
    fn parts(id: &str) -> Option<(u64, u64)> {
        let (a, b) = id.split_once(':')?;
        let pair = (a.parse().ok()?, b.parse().ok()?);
        (format!("{}:{}", pair.0, pair.1) == id).then_some(pair)
    }
    let ids = parts(registered).zip(parts(current));
    #[cfg(target_os = "linux")]
    let keys = ("device_match", "inode_match");
    #[cfg(windows)]
    let keys = ("volume_match", "file_index_match");
    json!({
        (keys.0): ids.map(|((a, _), (b, _))| a == b),
        (keys.1): ids.map(|((_, a), (_, b))| a == b),
        "node_id_match": node_match,
    })
}

#[test]
fn component_checks_are_strict_and_redacted() {
    let checks = identity_checks("58:719197", "59:719197", Some(true));
    #[cfg(target_os = "linux")]
    assert_eq!(
        checks,
        json!({"device_match":false,"inode_match":true,"node_id_match":true})
    );
    #[cfg(windows)]
    assert_eq!(
        checks,
        json!({"volume_match":false,"file_index_match":true,"node_id_match":true})
    );
    for invalid in ["old", "58:1:2", "058:1", "btrfs:v1:opaque"] {
        let unknown = identity_checks(invalid, "59:1", None);
        assert!(unknown.as_object().unwrap().values().all(Value::is_null));
    }
}

impl App {
    pub(crate) fn mount_mismatch(
        &self,
        mount: &Mount,
        node: Option<&Node>,
    ) -> Option<&'static str> {
        if mount.identity != self.p.identity {
            return Some("directory_identity_changed");
        }
        match (mount.external, node) {
            (true, Some(_)) => Some("unexpected_declaration"),
            (false, None) => Some("declaration_missing"),
            (false, Some(n)) if n.node_id != mount.scope.node_id => Some("node_id_changed"),
            _ => None,
        }
    }

    /// A successful response means the report was produced, not that each check passed.
    pub fn status_explain(&self) -> Value {
        let mut next = Vec::new();
        // Hold one registry snapshot while classifying the mount and counting
        // grants. Do not open the index, source files, or private databases.
        let registry = self.registry(false);
        let registration = registry
            .as_ref()
            .map_err(|e| e.code)
            .and_then(|r| self.lookup(r.as_deref()).map_err(|e| e.code));
        let node = self.p.node();
        let recoverable = !matches!(&node, Ok(Some(_)))
            && registration.as_ref().is_ok_and(|r| {
                r.as_ref()
                    .is_some_and(|m| !m.external && m.identity == self.p.identity)
            })
            && matches!(self.p.missing_declaration_target(), Ok(Some(_)));
        let declaration = match &node {
            Ok(Some(n)) => {
                json!({"state":"declared","path":".acf/node.toml","schema_version":n.schema_version})
            }
            _ if recoverable => json!({"state":"absent","path":".acf/node.toml"}),
            Ok(None) => json!({"state":"absent","path":".acf/node.toml"}),
            Err(e) => {
                next.push("Review .acf/node.toml. ACF will not adopt or overwrite an unreadable or incompatible declaration.");
                json!({"state":"unavailable","path":".acf/node.toml","code":e.code})
            }
        };
        let mut exact_memory_grants = None;
        let mount = match registration {
            Ok(None) => {
                match &node {
                    Ok(None) => next.push("No project declaration or local mount. Use acf init --preview --json to review setup, if wanted."),
                    Ok(Some(_)) => next.push("Project is declared but not mounted here. See acf node attach --help to review local setup, if wanted."),
                    Err(_) => (),
                }
                json!({"state":"absent"})
            }
            Ok(Some(m)) => {
                // If the declaration cannot be read, never treat it as absent.
                let mismatch = match &node {
                    Ok(n) => self.mount_mismatch(&m, n.as_ref()),
                    Err(_) if m.identity != self.p.identity => Some("directory_identity_changed"),
                    Err(_) if recoverable => Some("declaration_missing"),
                    Err(_) => Some("declaration_unavailable"),
                };
                if let Some(reason) = mismatch {
                    next.push(match reason {
                        "declaration_missing" if recoverable => "The declaration is missing. Use acf node restore-declaration --json to preview recovery from the local registration; do not initialize a new node in its place.",
                        "declaration_missing" => "The declared mount is missing .acf/node.toml. Review the original declaration or project history; do not initialize a new node in its place.",
                        "directory_identity_changed" => "The directory no longer matches the local registration. Verify the original working copy; do not reset or reattach to bypass the conflict.",
                        _ => "The declaration does not match the local registration or cannot be checked. Review the original working copy and declaration before making changes.",
                    });
                    let mut conflict = json!({"state":"conflict","reason":reason});
                    if reason == "directory_identity_changed" {
                        let node_match = node
                            .as_ref()
                            .ok()
                            .and_then(Option::as_ref)
                            .filter(|_| !m.external)
                            .map(|n| n.node_id == m.scope.node_id);
                        let checks = identity_checks(&m.identity, &self.p.identity, node_match);
                        #[cfg(target_os = "linux")]
                        if m.identity.starts_with("btrfs:v1:") {
                            next.push(if self.p.persistent_identity.is_none() {
                                "The registered Btrfs fingerprint cannot be checked here. Verify the original filesystem and subvolume."
                            } else {
                                "The registered Btrfs fingerprint differs. Check for a replaced directory or a different filesystem or subvolume."
                            });
                        } else if checks["device_match"] == false && checks["inode_match"] == true {
                            next.push("The device number changed while the inode matches. This can happen after a remount. Matching inode and node IDs alone cannot establish continuity for a legacy registration.");
                        }
                        conflict["identity_checks"] = checks;
                    }
                    conflict
                } else {
                    let mode = if m.external { "external" } else { "declared" };
                    if m.active {
                        if !m.external {
                            exact_memory_grants = Some(
                                m.grants
                                    .iter()
                                    .filter(|g| {
                                        crate::shared_search::candidate_folder(&g.path).is_some()
                                    })
                                    .count(),
                            );
                        }
                        next.push("Use acf status --json to review the current source grant list.");
                        json!({"state":"active","mode":mode,"grants":{
                            "total":m.grants.len(),
                            "required":m.grants.iter().filter(|g| g.required).count()
                        }})
                    } else {
                        next.push("The local mount is detached. It has no active source grants. See acf node attach --help if you intend to attach again.");
                        json!({"state":"detached","mode":mode})
                    }
                }
            }
            Err(code) => {
                next.push("The local registry could not be checked. Use acf paths --json to identify the configured data directory; do not reset the registry.");
                json!({"state":"unavailable","code":code})
            }
        };
        drop(registry);
        let instructions = match self.instructions_report(false) {
            Ok(report) => {
                match report["state"].as_str() {
                    Some("absent") => next.push("Project instructions are optional. Preview installation with acf on --json if you want them."),
                    Some("customized" | "modified") => next.push("Review the managed instructions with acf instructions status --json before changing them."),
                    _ => (),
                }
                report
            }
            Err(e) => {
                next.push("The project instructions could not be checked. Review the instruction file and look for ambiguous filenames or unsafe file types.");
                json!({"state":"unavailable","code":e.code,"host_load":"unknown"})
            }
        };
        let memory_state = match exact_memory_grants {
            None => "not_ready",
            Some(0) => "no_exact_grants",
            Some(_) => "ready_to_query",
        };
        json!({"project":self.p.root,"declaration":declaration,"mount":mount,"instructions":instructions,"next_steps":next,
            "project_memory":{"state":memory_state,"exact_grants":exact_memory_grants,"retrieval":"not_attempted"}})
    }
}
