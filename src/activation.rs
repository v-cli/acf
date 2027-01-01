//! Read-only activation diagnostics and the optional terminal follow-up to `on`.
use acf_core::{Result, err};
use acf_runtime::App;
use serde_json::{Value, json};
use std::io::{self, Write};

pub fn report(app: &App) -> Value {
    let mut report = app.status_explain();
    let mount = &report["mount"];
    let declared = mount["state"] == "active" && mount["mode"] == "declared";
    let view = if !declared {
        json!({"state":"not_applicable"})
    } else {
        #[cfg(not(target_os = "linux"))]
        {
            json!({"state":"unsupported"})
        }
        #[cfg(target_os = "linux")]
        match app.review_snapshot("overview") {
            Ok(review) if review["mount_state"] == "active" => {
                json!({"state":review["state"],"path":review["path"]})
            }
            Ok(_) => json!({"state":"unavailable","code":"mount_changed"}),
            Err(e) => json!({"state":"unavailable","code":e.code}),
        }
    };
    let policy = match report["instructions"]["policy"].as_str() {
        Some("read-only") => "No standing instruction permission to save private records.",
        Some("private" | "shared") => {
            "Agent instructions allow private progress; they do not enable automatic capture."
        }
        _ => "No verified standing instruction policy. Review project instructions before saving.",
    };
    let project_memory_step = match report["project_memory"]["state"].as_str() {
        Some("ready_to_query") => {
            "Project memory has exact file grants. Query explicitly with acf memory search <term> --scope project --json."
        }
        Some("no_exact_grants") => {
            "Reuse the current mount. Publication does not grant retrieval; review acf status --json and add an exact shared-note source grant only if approved."
        }
        _ => {
            "Project memory needs an active declared mount. Installing or removing instructions does not attach or detach a mount."
        }
    };
    let next = report["next_steps"].as_array_mut().unwrap();
    next.push(json!(policy));
    next.push(json!(project_memory_step));
    next.push(json!("Check /acf-capture status in Pi. Use /acf-capture tasks on for reviewed task handoffs without a task ID; add --progress for success reports or --candidates for reusable private memory. Each needs separate review. If unavailable, review the optional adapter with acf resource pi-receipts --json. Observation and automatic writes require separate consent."));
    match view["state"].as_str() {
        Some("missing") => next.push(json!("Optional English snapshot: acf overview --write-view --json (preview only).")),
        Some("intact") => next.push(json!("An intact snapshot may be stale. Compare counts with acf overview --check-view --json.")),
        Some("unavailable" | "unrecognized") => next.push(json!("Preserve the existing target. Check acf snapshot review overview --json before any manual action.")),
        _ => (),
    }
    #[cfg(target_os = "linux")]
    if declared {
        next.push(json!("Optional versioned snapshots: acf overview --latest-version --json. Check separately approved automatic publication with acf view-auto status --json."));
    }
    report["schema"] = json!("acf.runtime-status");
    report["schema_version"] = json!(1);
    report["host_events"] = json!("unknown");
    report["automatic_saving"] = json!("unknown");
    report["local_overview"] = view;
    // Refreshing the fixed file stays unsupported. Versioned publication has its own permission.
    report["automatic_refresh"] = json!("unsupported");
    #[cfg(target_os = "linux")]
    if declared {
        report["post_commit_publication"] = app
            .overview_auto_status()
            .unwrap_or_else(|err| json!({"state":"unavailable","code":err.code}));
    }
    report
}

pub fn confirm_prompt(prompt: &str) -> Result<bool> {
    let terminal_error = |_| err("terminal_io", "Terminal input or output failed");
    let mut out = io::stdout().lock();
    write!(out, "{prompt} [y/N] ")
        .and_then(|_| out.flush())
        .map_err(terminal_error)?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).map_err(terminal_error)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

pub fn guide(app: &App, instruction: Value) -> Result<Value> {
    if instruction["cancelled"] == true {
        return Ok(instruction);
    }
    let report = report(app);
    let instructions = &report["instructions"];
    let view = &report["local_overview"]["state"];
    let mut out = io::stdout().lock();
    let terminal_error = |_| err("terminal_io", "Could not display activation status");
    writeln!(out, "\nACF activation — acf status --runtime --json").map_err(terminal_error)?;
    for (name, value) in [
        ("Mount", &report["mount"]["state"]),
        ("Instructions", &instructions["state"]),
        ("Policy", &instructions["policy"]),
        ("Host events", &report["host_events"]),
        ("Automatic saving", &report["automatic_saving"]),
        ("Project memory", &report["project_memory"]["state"]),
        ("Local overview", view),
        ("Automatic refresh", &report["automatic_refresh"]),
    ] {
        writeln!(out, "{name}: {}", value.as_str().unwrap_or("unknown")).map_err(terminal_error)?;
    }
    for step in report["next_steps"].as_array().unwrap() {
        writeln!(out, "- {}", step.as_str().unwrap()).map_err(terminal_error)?;
    }
    drop(out);
    // Never repeat the full unchanged instruction block or its token on a terminal.
    #[cfg(target_os = "linux")]
    let view = if view == "missing" && confirm_prompt("Preview a local overview?")? {
        match offer_view(app) {
            Ok(outcome) => outcome,
            // The instruction operation already finished. Don't suggest rerunning it.
            Err(e) => {
                return Err(err(
                    e.code,
                    format!(
                        "Instructions: {}. Local overview: {} Check acf snapshot review overview --json before retrying the snapshot.",
                        instructions["state"], e.message
                    ),
                ));
            }
        }
    } else {
        view.clone()
    };
    Ok(json!({"instructions":instructions["state"],"local_overview":view}))
}

#[cfg(target_os = "linux")]
fn offer_view(app: &App) -> Result<Value> {
    let preview = app.overview_view(None)?;
    let details = &preview["details"];
    if details["change"] != "create" {
        return Ok(json!({"change":details["change"],"applied":false}));
    }
    writeln!(
        io::stdout().lock(),
        "{} ({}; one-time snapshot, no automatic refresh)\n{}\n{}",
        details["path"].as_str().unwrap(),
        details["version_control"].as_str().unwrap(),
        details["local_copy_notice"].as_str().unwrap(),
        details["after"].as_str().unwrap()
    )
    .map_err(|_| err("terminal_io", "Could not display overview preview"))?;
    if !confirm_prompt("Create this exact snapshot?")? {
        return Ok(json!({"applied":false,"cancelled":true}));
    }
    let token = preview["preview_token"]
        .as_str()
        .ok_or_else(|| err("stale_preview", "Missing overview token"))?;
    app.overview_view(Some(token))
}
