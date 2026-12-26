//! No-overwrite publication. A registry transaction serializes ACF writers
//! and remembers only the latest confirmed file.
use crate::{
    App,
    overview_view::{MARKER, TIME, managed_content, render, version_control},
    storage,
};
use acf_core::{Result, err, hash};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};

pub(super) const MAX_VERSIONS: i64 = 64;
const ACTION: &str = "overview.write-version";

fn name(sequence: i64) -> String {
    format!("overview-r{sequence:06}.md")
}
fn path(name: &str) -> String {
    format!(".acf/local/snapshots/{name}")
}

struct Latest {
    sequence: i64,
    epoch: Option<String>,
    digest: Option<String>,
}
fn latest(db: &Connection, mount: &str) -> Result<Latest> {
    let entry = db
        .query_row(
            "SELECT sequence,latest_epoch,latest_hash FROM acf_view_epochs WHERE mount=?1",
            [mount],
            |row| {
                Ok(Latest {
                    sequence: row.get(0)?,
                    epoch: row.get(1)?,
                    digest: row.get(2)?,
                })
            },
        )
        .map_err(storage::db)?;
    let valid = |v: &Option<String>| {
        v.as_ref()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if !(0..=MAX_VERSIONS).contains(&entry.sequence)
        || (entry.sequence == 0 && (entry.epoch.is_some() || entry.digest.is_some()))
        || (entry.sequence != 0 && !(valid(&entry.epoch) && valid(&entry.digest)))
    {
        return Err(err(
            "view_epoch_unavailable",
            "Invalid publication metadata",
        ));
    }
    Ok(entry)
}

pub(super) enum Approval<'a> {
    Explicit(Option<&'a str>),
    PostCommit(&'a crate::projection::Lease),
}

impl App {
    pub(super) fn overview_sequence(&self, db: &Connection, mount: &crate::Mount) -> Result<i64> {
        Ok(latest(db, &mount.scope.mount_id.to_string())?.sequence)
    }

    pub(super) fn projection_target(
        &self,
        mount: &crate::Mount,
        seq: i64,
    ) -> Result<(Value, &'static str)> {
        let name = name(seq);
        let vcs = version_control(&self.p.root, &path(&name))?;
        let (target, existing) = self.p.read_view_target(mount.scope.node_id, Some(&name))?;
        if existing.is_some() {
            return Err(err(
                "view_conflict",
                "The next overview path is occupied; preserve it",
            ));
        }
        Ok((crate::val(target)?, vcs))
    }

    pub fn write_overview_version(&self, apply: Option<&str>) -> Result<Value> {
        let (registry, mount) = self.active(apply.is_some())?;
        self.publish_overview_version(registry, &mount, Approval::Explicit(apply))
    }

    pub(super) fn publish_overview_version(
        &self,
        registry: storage::Connection,
        mount: &crate::Mount,
        approval: Approval<'_>,
    ) -> Result<Value> {
        let apply = match approval {
            Approval::Explicit(apply) => apply,
            Approval::PostCommit(_) => None,
        };
        let issued = Self::preview_time(apply)?;
        if mount.external {
            return Err(err(
                "invalid_target",
                "Versioned views require a declared project",
            ));
        }
        let epoch = self.view_epoch(&registry, mount)?;
        let mount_id = mount.scope.mount_id.to_string();
        let prior = latest(&registry, &mount_id)?;
        if prior.sequence >= MAX_VERSIONS {
            return Err(err(
                "limit",
                "Versioned overview limit reached; use the live overview",
            ));
        }
        let seq = prior.sequence + 1;
        if let Approval::PostCommit(lease) = approval {
            lease.check_sequence(seq)?;
            lease.check_time()?;
        }
        let name = name(seq);
        let path = path(&name);
        let vcs = version_control(&self.p.root, &path)?;
        let (target, before) = self.p.read_view_target(mount.scope.node_id, Some(&name))?;
        if before.is_some() {
            return Err(err(
                if apply.is_some() {
                    "stale_preview"
                } else {
                    "view_conflict"
                },
                "The next overview path is occupied; preserve it and inspect before retrying",
            ));
        }
        let overview = self.overview_for_mount(mount)?;
        let timestamp = DateTime::<Utc>::from_timestamp(issued, 0)
            .ok_or_else(|| err("invalid_input", "Invalid snapshot time"))?
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let body = format!("{}{TIME}{timestamp}\n", render(&overview));
        let after = format!("{MARKER}{} -->\n{body}", hash(body.as_bytes()));
        let details = json!({"path":path,"sequence":seq,"limit":MAX_VERSIONS,"after":after,"version_control":vcs,
            "notice":"One-time publication only. Check sync and backup rules. There is no automatic cleanup; copies may outlast grants.",
            "state_sha256":hash(json!([self.host_binding(mount),epoch,target,overview]).to_string().as_bytes())});
        if let Approval::Explicit(apply) = approval
            && let Some(preview) = self.guard_at(ACTION, &details, apply, issued)?
        {
            return Ok(preview);
        }
        let digest = hash(after.as_bytes());
        // File creation itself cannot be rolled back. Stage the registry pointer under
        // the writer lock and commit it only after the no-replace install is durable.
        let changed = registry.execute("UPDATE acf_view_epochs SET sequence=?1,latest_epoch=?2,latest_hash=?3 WHERE mount=?4 AND sequence=?5",
            rusqlite::params![seq,epoch,digest,mount_id,prior.sequence]).map_err(storage::db)?;
        if changed != 1 {
            return Err(err("stale_preview", "Publication sequence changed"));
        }
        self.p
            .create_view_at(mount.scope.node_id, &target, &after, Some(&name), || {
                if let Approval::PostCommit(lease) = approval {
                    lease.check_time()?;
                }
                Ok(())
            })?;
        registry.execute_batch("COMMIT").map_err(|_|err("view_durability_unknown", "Snapshot may exist but the latest pointer was not confirmed; inspect the target before retrying"))?;
        Ok(json!({"operation":ACTION,"applied":true,"path":path,"sequence":seq,"sha256":digest}))
    }

    pub fn latest_overview_version(&self) -> Result<Value> {
        let (registry, mount) = self.active(false)?;
        if mount.external {
            return Err(err(
                "invalid_target",
                "Versioned views require a declared project",
            ));
        }
        let mut result =
            json!({"schema":"acf.versioned-overview", "schema_version":1,"limit":MAX_VERSIONS});
        let epoch = match self.view_epoch(&registry, &mount) {
            Err(e) if e.code == "view_epoch_required" => {
                result["state"] = json!("not_prepared");
                return Ok(result);
            }
            other => other?,
        };
        let prior = latest(&registry, &mount.scope.mount_id.to_string())?;
        if prior.sequence == 0 {
            result["state"] = json!("missing");
            return Ok(result);
        }
        if prior.epoch.as_deref() != Some(&epoch) {
            result["state"] = json!("authorization_changed");
            return Ok(result);
        }
        let name = name(prior.sequence);
        let path = path(&name);
        version_control(&self.p.root, &path)?;
        let (_, file) = self.p.read_view_target(mount.scope.node_id, Some(&name))?;
        result["state"] = json!(match file.as_deref() {
            None => "missing",
            Some(text) if Some(hash(text.as_bytes())) != prior.digest => "unrecognized",
            Some(text) => {
                let live = self.overview_for_mount(&mount)?;
                result["path"] = json!(path);
                result["sequence"] = json!(prior.sequence);
                if managed_content(text) == Some(render(&live).as_str()) {
                    "matches_counts"
                } else {
                    "stale"
                }
            }
        });
        Ok(result)
    }
}
