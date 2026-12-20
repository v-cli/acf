//! Explicit P2a projection of the live overview. No subscriptions or private writes.
use crate::{App, project::VIEW_PATH};
use acf_core::{Result, err, hash, overview::*};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{fmt::Write, fs, io::ErrorKind, path::Path, process::Command};

const ACTION: &str = "overview.write-view";
const MARKER: &str = "<!-- acf:overview-view v1 ";
const TIME: &str = "\n- Snapshot time (UTC): ";

impl App {
    pub fn overview_view(&self, apply: Option<&str>) -> Result<Value> {
        let issued = Self::preview_time(apply)?;
        // Keep the same registry read transaction through projection and publication.
        let (_registry, mount) = self.active(false)?;
        if mount.external {
            return Err(err(
                "invalid_target",
                "The local overview requires a declared project",
            ));
        }
        let node = self
            .p
            .node()?
            .filter(|n| n.node_id == mount.scope.node_id)
            .ok_or_else(|| {
                err(
                    "mount_conflict",
                    "Project declaration changed; no view was written",
                )
            })?;
        let vcs = version_control(&self.p.root)?;
        let (target, before) = self.p.read_overview_target(node.node_id).map_err(|e| {
            if apply.is_some() && e.code == "view_conflict" {
                err(
                    "stale_preview",
                    "Overview target changed or is unsafe; preview again",
                )
            } else {
                e
            }
        })?;
        let body = render(&self.overview_for_mount(&mount)?);
        let (change, after) = if let Some(before) = before {
            if managed_content(&before) != Some(body.as_str()) {
                return Err(if apply.is_some() {
                    err(
                        "stale_preview",
                        "Overview or its target changed; preview again",
                    )
                } else {
                    err(
                        "view_conflict",
                        "ACF will not replace an existing overview. Move it aside and preview again, or use the live overview",
                    )
                });
            }
            ("unchanged", before)
        } else {
            let time = DateTime::<Utc>::from_timestamp(issued, 0)
                .ok_or_else(|| err("invalid_input", "Invalid snapshot time"))?
                .to_rfc3339_opts(SecondsFormat::Secs, true);
            let body = format!("{body}{TIME}{time}\n");
            (
                "create",
                format!("{MARKER}{} -->\n{body}", hash(body.as_bytes())),
            )
        };
        let details = json!({
            "path": VIEW_PATH,
            "change": change,
            "version_control": vcs,
            "local_copy_notice": "Confirm that sync and backup rules protect this local snapshot. It can remain after access is revoked.",
            "state_sha256": hash(json!([node, mount, target]).to_string().as_bytes()),
            "after": after,
        });
        if let Some(preview) = self.guard_at(ACTION, &details, apply, issued)? {
            return Ok(preview);
        }
        if change == "create" {
            self.p.create_overview(node.node_id, &target, &after)?;
        }
        Ok(
            json!({"operation":ACTION,"applied":true,"path":VIEW_PATH,"change":change,"sha256":hash(after.as_bytes())}),
        )
    }
}

pub(crate) fn managed_content(text: &str) -> Option<&str> {
    let (header, body) = text.split_once('\n')?;
    let digest = header.strip_prefix(MARKER)?.strip_suffix(" -->")?;
    if hash(body.as_bytes()) != digest {
        return None;
    }
    let (content, time) = body.rsplit_once(TIME)?;
    DateTime::parse_from_rfc3339(time.strip_suffix('\n')?).ok()?;
    Some(content)
}

fn render(overview: &Overview) -> String {
    let mut body = String::from(
        "# ACF local overview\n\nLocal snapshot. It may be stale. Run `acf overview --json` for current results.\n\n| Record type | State | Visible | Needs review | Review unchecked | Scan complete |\n| --- | --- | ---: | ---: | ---: | --- |\n",
    );
    for (label, row) in [
        ("Task states", &overview.tasks),
        ("Memory candidates", &overview.memories),
        ("Run records", &overview.runs),
    ] {
        let state = match row.state {
            OverviewState::Available => "Available",
            OverviewState::Empty => "Empty",
            OverviewState::Incomplete => "Incomplete",
            OverviewState::Restricted => "Restricted",
        };
        writeln!(
            body,
            "| {label} | {state} | {} | {} | {} | {} |",
            row.visible,
            row.needs_review,
            row.review_unchecked,
            if row.complete { "Yes" } else { "No" }
        )
        .unwrap();
    }
    writeln!(body, "\nScan limits: {} records per type and {} source checks in total. When a scan is incomplete, its counts are lower bounds. Review unchecked counts records with deferred evidence checks.", overview.record_limit_per_kind, overview.source_check_limit).unwrap();
    body
}

fn version_control(root: &Path) -> Result<&'static str> {
    let blocked = || {
        err(
            "view_vcs_unverified",
            "Could not verify that the local overview is untracked and ignored; use the live overview",
        )
    };
    let mut git_root = None;
    for ancestor in root.ancestors() {
        for marker in [".git", ".hg", ".svn", ".jj", ".bzr"] {
            match fs::symlink_metadata(ancestor.join(marker)) {
                Ok(m) if marker == ".git" && (m.is_file() || m.is_dir()) && git_root.is_none() => {
                    git_root = Some(ancestor);
                }
                Ok(_) => return Err(blocked()),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(_) => return Err(blocked()),
            }
        }
    }
    let Some(git_root) = git_root else {
        return Ok("no_known_worktree");
    };
    // Repository-local ignore rules only. Do not honor caller git overrides,
    // run fsmonitor hooks, lock the index, or fetch objects for these checks.
    let run = |args: &[&str]| {
        Command::new("git")
            .current_dir(root)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1")
            .args([
                "--no-pager",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.excludesFile=/dev/null",
            ])
            .args(args)
            .output()
            .map_err(|_| blocked())
    };
    let top = run(&["rev-parse", "--show-toplevel"])?;
    if !top.status.success()
        || top.stdout.strip_suffix(b"\n") != Some(git_root.as_os_str().as_encoded_bytes())
    {
        return Err(blocked());
    }
    let tracked = run(&[
        "ls-files",
        "--cached",
        "-z",
        "--",
        ":(icase,literal).acf/local/overview.md",
    ])?;
    if !tracked.status.success() || !tracked.stdout.is_empty() {
        return Err(blocked());
    }
    let ignored = run(&["check-ignore", "--quiet", "--no-index", "--", VIEW_PATH])?;
    if !ignored.status.success() {
        return Err(blocked());
    }
    Ok("git_ignored_untracked")
}
