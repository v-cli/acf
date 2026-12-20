//! Each call is a new process; all writable roots are isolated from HOME.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;
struct Sandbox {
    dir: TempDir,
    project: PathBuf,
}
impl Sandbox {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        Self { dir, project }
    }
    fn call(&self, args: &[&str], code: i32) -> Value {
        self.at(&self.project, args, code)
    }
    fn command_at(&self, p: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_acf"));
        command
            .current_dir(p)
            .env("ACF_DATA_HOME", self.dir.path().join("data"))
            .env("ACF_CACHE_HOME", self.dir.path().join("cache"));
        command
    }
    fn at(&self, p: &Path, args: &[&str], code: i32) -> Value {
        let out = self
            .command_at(p)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["ok"], code == 0);
        if code == 0 {
            v["data"].clone()
        } else {
            v["error"].clone()
        }
    }
    fn apply(&self, args: &[&str]) -> Value {
        self.apply_at(&self.project, args)
    }
    fn apply_at(&self, p: &Path, args: &[&str]) -> Value {
        let pre = self.at(p, args, 0);
        let token = pre["preview_token"].as_str().unwrap();
        let mut write = args.to_vec();
        write.extend(["--apply", token, "--yes"]);
        self.at(p, &write, 0)
    }
    fn file(&self, p: &str, body: &str) {
        fs::write(self.project.join(p), body).unwrap()
    }
}
#[test]
fn human_help_is_not_an_argument_error() {
    for (args, heading) in [
        (&[][..], "\nACF ("),
        (&["-h"][..], "\nACF ("),
        (&["node"][..], "Create or recover a project declaration"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_acf"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
        assert!(out.stdout.starts_with(heading.as_bytes()));
    }
    assert_eq!(Sandbox::new().call(&[], 2)["code"], "invalid_arguments");
}

#[test]
fn status_explain_is_read_only_and_preserves_legacy_status() {
    let s = Sandbox::new();
    let explain = || s.call(&["status", "--explain"], 0);
    let report = explain();
    assert_eq!(report["declaration"]["state"], "absent");
    assert_eq!(report["mount"], serde_json::json!({"state":"absent"}));
    assert_eq!(report["instructions"]["state"], "absent");
    assert!(!s.dir.path().join("data").exists());
    assert!(!s.dir.path().join("cache").exists());
    assert_eq!(fs::read_dir(&s.project).unwrap().count(), 0);
    assert_eq!(s.call(&["status"], 0).as_object().unwrap().len(), 3);
    let caps = s.call(&["capabilities"], 0);
    assert!(caps["commands"].as_array().unwrap().iter().any(|c| c == &serde_json::json!({"name":"status --explain","writeScope":"none","readOnly":true,"requiresNetwork":false})));

    s.apply(&["on"]);
    let report = explain();
    assert_eq!(report["mount"]["state"], "absent");
    assert_eq!(report["instructions"]["state"], "installed");
    assert_eq!(report["instructions"]["host_load"], "unknown");
    assert!(!s.project.join(".acf").exists());
    assert!(!s.dir.path().join("data").exists());

    s.apply(&["node", "init"]);
    assert_eq!(explain()["declaration"]["state"], "declared");
    s.file("rules.md", "Rule content never belongs in status");
    s.apply(&["node", "attach", "--rule", "rules.md", "--source", "docs/"]);
    let legacy = s.call(&["status"], 0);
    assert!(
        legacy["mount"]["grants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["path"] == "rules.md" && g["required"] == true)
    );
    let data = s.dir.path().join("data");
    let registry = fs::read(data.join("registry.sqlite")).unwrap();
    let path = s.project.join("AGENTS.md");
    let updated = fs::read_to_string(&path)
        .unwrap()
        .replace("Plans, passing tests", "UNEXPORTED_INSTRUCTIONS");
    fs::write(&path, &updated).unwrap();
    let report = explain();
    assert_eq!(
        report["mount"],
        serde_json::json!({"state":"active","mode":"declared","grants":{"total":2,"required":1}})
    );
    assert_eq!(report["instructions"]["state"], "customized");
    assert_eq!(report["instructions"]["host_load"], "unknown");
    assert!(report["instructions"].get("review").is_none());
    assert!(!report.to_string().contains("UNEXPORTED_INSTRUCTIONS"));
    assert!(!report.to_string().contains("rules.md"));
    assert_eq!(s.call(&["status"], 0), legacy);
    assert_eq!(fs::read(data.join("registry.sqlite")).unwrap(), registry);
    assert_eq!(fs::read_dir(data).unwrap().count(), 1);
    assert_eq!(fs::read_dir(s.project.join(".acf")).unwrap().count(), 1);
    assert!(!s.dir.path().join("cache").exists());
    assert_eq!(fs::read_to_string(path).unwrap(), updated);

    s.apply(&["node", "detach"]);
    assert_eq!(
        explain()["mount"],
        serde_json::json!({"state":"detached","mode":"declared"})
    );
}

#[test]
fn status_explain_reports_conflicts_without_grants_or_private_state() {
    let s = Sandbox::new();
    let explain = || s.call(&["status", "--explain"], 0);
    s.call(&["init", "--yes"], 0);
    let legacy = || s.call(&["status"], 3);
    let acf = s.project.join(".acf");
    let original = fs::read_to_string(acf.join("node.toml")).unwrap();
    let checkpoint = s.call(
        &["task", "checkpoint", "--goal", "PRIVATE_TASK", "--yes"],
        0,
    );
    let task_id = checkpoint["task_id"].as_str().unwrap();
    fs::remove_dir_all(&acf).unwrap();
    let report = explain();
    assert_eq!(legacy()["code"], "mount_conflict");
    assert_eq!(report["declaration"]["state"], "absent");
    assert_eq!(
        report["mount"],
        serde_json::json!({"state":"conflict","reason":"declaration_missing"})
    );
    assert_eq!(report["instructions"]["state"], "installed");
    assert!(
        report["next_steps"].as_array().unwrap()[0]
            .as_str()
            .unwrap()
            .contains("do not initialize")
    );
    assert!(!acf.exists());
    assert!(!report.to_string().contains(task_id));
    assert!(!report.to_string().contains("PRIVATE_TASK"));
    assert_eq!(
        s.call(&["task", "resume", task_id], 3)["code"],
        "mount_conflict"
    );

    fs::create_dir(&acf).unwrap();
    s.file(".acf/node.toml", "invalid declaration");
    let report = explain();
    assert_eq!(legacy()["code"], "node_conflict");
    assert_eq!(report["declaration"]["state"], "unavailable");
    assert_eq!(report["mount"]["reason"], "declaration_unavailable");
    let wrong_id = original.replace(
        original.split('"').nth(1).unwrap(),
        "00000000-0000-0000-0000-000000000000",
    );
    s.file(".acf/node.toml", &wrong_id);
    assert_eq!(explain()["mount"]["reason"], "node_id_changed");

    fs::rename(&s.project, s.dir.path().join("old-project")).unwrap();
    fs::create_dir(&s.project).unwrap();
    fs::create_dir(&acf).unwrap();
    s.file(".acf/node.toml", &original);
    let report = explain();
    assert_eq!(legacy()["code"], "mount_conflict");
    let mount = &report["mount"];
    assert_eq!(mount["state"], "conflict");
    assert_eq!(mount["reason"], "directory_identity_changed");
    assert_eq!(mount["identity_checks"]["node_id_match"], true);
    assert!(mount.get("grants").is_none());
    assert!(!report.to_string().contains("PRIVATE_TASK"));
    assert!(!report.to_string().contains(task_id));
    s.file(".acf/node.toml", &wrong_id);
    assert_eq!(
        explain()["mount"]["identity_checks"]["node_id_match"],
        false
    );
    s.file(".acf/node.toml", "invalid declaration");
    assert!(explain()["mount"]["identity_checks"]["node_id_match"].is_null());
}

#[test]
fn status_explain_supports_external_mounts_and_partial_diagnostics() {
    let s = Sandbox::new();
    s.apply(&["node", "attach", "--external"]);
    let explain = || s.call(&["status", "--explain"], 0);
    let report = explain();
    assert_eq!(report["mount"]["mode"], "external");
    assert_eq!(report["mount"]["state"], "active");
    assert_eq!(report["declaration"]["state"], "absent");
    assert!(!s.project.join(".acf").exists());
    s.file("AGENTS.md", &"x".repeat(128 * 1024 + 1));
    let report = explain();
    assert_eq!(report["mount"]["state"], "active");
    assert_eq!(report["instructions"]["state"], "unavailable");

    let registry = s.dir.path().join("data/registry.sqlite");
    fs::write(&registry, b"not sqlite").unwrap();
    let report = explain();
    assert_eq!(
        report["mount"],
        serde_json::json!({"state":"unavailable","code":"incompatible"})
    );
    assert_eq!(report["instructions"]["state"], "unavailable");
    assert_eq!(fs::read(registry).unwrap(), b"not sqlite");
}

#[test]
fn status_summary_requires_exact_approval_and_defaults_to_counts() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let legacy = s.call(&["status"], 0);
    let registry_path = s.dir.path().join("data/registry.sqlite");
    let registry = fs::read(&registry_path).unwrap();
    let summary = s.project.join(".acf/status.local.md");
    s.call(&["status", "--explain"], 0);
    assert!(!summary.exists());
    let args = ["status", "--write-summary"];
    let preview = s.call(&args, 0);
    let details = &preview["details"];
    let after = details["after"].as_str().unwrap();
    assert_eq!(preview["applied"], false);
    assert_eq!(details["path"], ".acf/status.local.md");
    assert_eq!(details["change"], "create");
    assert!(after.contains("Active source grants: 3 (0 required)"));
    assert!(after.contains("Instruction block version:"));
    assert!(after.contains("Snapshot time (UTC):"));
    assert!(after.contains("Not a source of authorization or recovery"));
    for omitted in ["README.md", "docs/", s.project.to_str().unwrap()] {
        assert!(!after.contains(omitted));
    }
    let token = preview["preview_token"].as_str().unwrap();
    for flags in [vec!["--yes"], vec!["--apply", token], vec!["--explain"]] {
        let mut argv = args.to_vec();
        argv.extend(flags);
        assert_eq!(s.call(&argv, 2)["code"], "invalid_arguments");
        assert!(!summary.exists());
    }
    assert_eq!(
        s.call(&["status", "--include-grant-paths"], 2)["code"],
        "invalid_arguments"
    );
    let out = s.command_at(&s.project).args(args).output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["applied"],
        false
    );
    assert!(!summary.exists());
    assert_eq!(
        s.call(
            &[
                "status",
                "--write-summary",
                "--include-grant-paths",
                "--apply",
                token,
                "--yes"
            ],
            3
        )["code"],
        "stale_preview"
    );
    let applied = s.call(&["status", "--write-summary", "--apply", token, "--yes"], 0);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["change"], "create");
    assert_eq!(fs::read_to_string(&summary).unwrap(), after);
    assert_eq!(applied["sha256"], acf_core::hash(after.as_bytes()));
    let changed = s.apply(&["status", "--write-summary", "--include-grant-paths"]);
    assert_eq!(changed["change"], "edit");
    assert!(
        fs::read_to_string(summary)
            .unwrap()
            .contains("source: \"README.md\"")
    );
    assert_eq!(s.call(&["status"], 0), legacy);
    assert_eq!(fs::read(registry_path).unwrap(), registry);
    assert_eq!(fs::read_dir(s.dir.path().join("data")).unwrap().count(), 1);
    assert!(!s.dir.path().join("cache").exists());
    assert_eq!(
        s.call(&["node", "attach", "--source", ".acf/status.local.md"], 2)["code"],
        "invalid_path"
    );
    let caps = s.call(&["capabilities"], 0);
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "status --write-summary")
    );
    assert!(caps["commands"].as_array().unwrap().iter().any(|c| c == &serde_json::json!({"name":"status --write-summary","writeScope":"project","readOnly":false,"requiresNetwork":false})));
}

#[test]
fn status_summary_rechecks_scope_and_preserves_other_files() {
    let s = Sandbox::new();
    let summary = s.project.join(".acf/status.local.md");
    let args = ["status", "--write-summary"];
    s.apply(&["on"]);
    assert_eq!(s.call(&args, 1)["code"], "invalid_target");
    assert!(!s.project.join(".acf").exists());
    s.apply(&["node", "init"]);
    let unmounted = s.apply(&args);
    assert_eq!(unmounted["change"], "create");
    assert!(
        fs::read_to_string(&summary)
            .unwrap()
            .contains("Local mount: absent")
    );
    assert!(!s.dir.path().join("data").exists());
    s.file("old.md", "old contents");
    s.file("new.md", "new contents");
    s.apply(&["node", "attach", "--source", "old.md"]);
    s.apply(&["status", "--write-summary", "--include-grant-paths"]);
    assert!(fs::read_to_string(&summary).unwrap().contains("old.md"));
    let preview = s.call(&args, 0);
    let token = preview["preview_token"].as_str().unwrap();
    let apply = ["status", "--write-summary", "--apply", token, "--yes"];
    s.apply(&["node", "attach", "--source", "new.md"]);
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert!(fs::read_to_string(&summary).unwrap().contains("old.md"));
    assert!(!s.call(&args, 0).to_string().contains("old.md"));
    s.apply(&["node", "detach"]);
    s.apply(&["status", "--write-summary", "--include-grant-paths"]);
    let detached = fs::read_to_string(&summary).unwrap();
    assert!(detached.contains("Local mount: detached"));
    assert!(!detached.contains("old.md") && !detached.contains("new.md"));

    let preview = s.call(&args, 0);
    let token = preview["preview_token"].as_str().unwrap();
    let apply = ["status", "--write-summary", "--apply", token, "--yes"];
    fs::remove_file(&summary).unwrap();
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert!(!summary.exists());
    fs::write(&summary, detached + "\nHandwritten content.\n").unwrap();
    let edited = fs::read(&summary).unwrap();
    for argv in [&args[..], &apply[..]] {
        assert_eq!(s.call(argv, 3)["code"], "summary_conflict");
        assert_eq!(fs::read(&summary).unwrap(), edited);
    }
}

#[test]
fn status_summary_refuses_external_and_conflicting_projects() {
    let s = Sandbox::new();
    let args = ["status", "--write-summary"];
    s.apply(&["node", "attach", "--external"]);
    assert_eq!(s.call(&args, 1)["code"], "invalid_target");
    assert!(!s.project.join(".acf").exists());
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let preview = s.call(&args, 0);
    let token = preview["preview_token"].as_str().unwrap();
    let node_path = s.project.join(".acf/node.toml");
    let original = fs::read_to_string(&node_path).unwrap();
    let changed = original.replace(
        original.split('"').nth(1).unwrap(),
        "00000000-0000-0000-0000-000000000000",
    );
    fs::write(node_path, changed).unwrap();
    assert_eq!(
        s.call(&["status", "--write-summary", "--apply", token, "--yes"], 3)["code"],
        "mount_conflict"
    );
    assert!(!s.project.join(".acf/status.local.md").exists());
}

#[test]
fn status_summary_refuses_unsafe_targets() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let args = ["status", "--write-summary"];
    let summary = s.project.join(".acf/status.local.md");
    let external = s.dir.path().join("other.md");
    fs::write(&external, "do not replace").unwrap();
    #[cfg(target_os = "linux")]
    {
        std::os::unix::fs::symlink(&external, &summary).unwrap();
        assert_eq!(s.call(&args, 1)["code"], "filesystem");
        fs::remove_file(&summary).unwrap();
    }
    fs::hard_link(&external, &summary).unwrap();
    assert_eq!(s.call(&args, 1)["code"], "source_unavailable");
    fs::remove_file(&summary).unwrap();
    s.file(".acf/STATUS.LOCAL.MD", "case variant");
    assert_eq!(s.call(&args, 3)["code"], "summary_conflict");
    assert_eq!(fs::read_to_string(external).unwrap(), "do not replace");
    assert_eq!(
        fs::read_to_string(s.project.join(".acf/STATUS.LOCAL.MD")).unwrap(),
        "case variant"
    );
}

#[test]
fn restore_declaration_recovers_only_the_missing_node_for_the_same_mount() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.file("README.md", "original evidence");
    let checkpoint = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "PRIVATE_TASK",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let id = checkpoint["task_id"].as_str().unwrap();
    let original = s.call(&["status"], 0);
    let scope = &original["mount"]["scope"];
    let registry_path = s.dir.path().join("data/registry.sqlite");
    let state_path = s
        .dir
        .path()
        .join("data/nodes")
        .join(scope["node_id"].as_str().unwrap())
        .join("mounts")
        .join(scope["mount_id"].as_str().unwrap())
        .join("state.sqlite");
    let registry = fs::read(&registry_path).unwrap();
    let state = fs::read(&state_path).unwrap();
    let acf = s.project.join(".acf");
    let node = fs::read_to_string(acf.join("node.toml")).unwrap();
    fs::create_dir(acf.join("knowledge")).unwrap();
    s.file(".acf/knowledge/example.md", "not in the registry");
    fs::remove_dir_all(&acf).unwrap();
    s.file("README.md", "evidence changed since checkpoint");
    assert_eq!(s.call(&["task", "resume", id], 3)["code"], "mount_conflict");
    let report = s.call(&["status", "--explain"], 0);
    assert!(
        report["next_steps"]
            .to_string()
            .contains("node restore-declaration")
    );

    let args = ["node", "restore-declaration"];
    let preview = s.call(&args, 0);
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["details"]["path"], ".acf/node.toml");
    assert_eq!(preview["details"]["create_directory"], true);
    assert_eq!(preview["details"]["mount_state"], "active");
    assert_eq!(preview["details"]["after"], node);
    assert!(!preview.to_string().contains("PRIVATE_TASK"));
    assert!(!preview.to_string().contains("README.md"));
    let token = preview["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["node", "restore-declaration", "--yes"], 2)["code"],
        "invalid_arguments"
    );
    assert_eq!(
        s.call(&["node", "restore-declaration", "--apply", token], 2)["code"],
        "invalid_arguments"
    );
    let out = s.command_at(&s.project).args(args).output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["applied"],
        false
    );
    assert!(!acf.exists());
    let applied = s.call(
        &["node", "restore-declaration", "--apply", token, "--yes"],
        0,
    );
    assert_eq!(applied["path"], ".acf/node.toml");
    assert_eq!(applied["node_id"], scope["node_id"]);
    assert_eq!(applied["mount_state"], "active");
    assert_eq!(fs::read_to_string(acf.join("node.toml")).unwrap(), node);
    assert_eq!(fs::read_dir(&acf).unwrap().count(), 1);
    assert_eq!(fs::read(registry_path).unwrap(), registry);
    assert_eq!(fs::read(state_path).unwrap(), state);
    assert_eq!(s.call(&["status"], 0), original);
    let resumed = s.call(&["task", "resume", id], 0);
    assert_eq!(resumed["record"]["task_id"], id);
    assert_eq!(resumed["needs_review"], true);
    assert_eq!(resumed["source_review"][0]["state"], "changed");
    assert_eq!(s.call(&args, 3)["code"], "node_conflict");
    assert!(!s.dir.path().join("cache").exists());
    let caps = s.call(&["capabilities"], 0);
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "node restore-declaration")
    );
    assert!(caps["commands"].as_array().unwrap().iter().any(|c| c == &serde_json::json!({"name":"node restore-declaration","writeScope":"project","readOnly":false,"requiresNetwork":false})));
}

#[test]
fn restore_declaration_preserves_siblings_and_never_reactivates_a_detached_mount() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let original = s.call(&["status"], 0);
    s.file(".acf/keep.md", "existing project content");
    fs::remove_file(s.project.join(".acf/node.toml")).unwrap();
    let args = ["node", "restore-declaration"];
    let report = s.call(&["status", "--explain"], 0);
    assert_eq!(report["declaration"]["state"], "absent");
    assert_eq!(report["mount"]["reason"], "declaration_missing");
    let preview = s.call(&args, 0);
    assert_eq!(preview["details"]["create_directory"], false);
    let token = preview["preview_token"].as_str().unwrap();
    s.apply(&["node", "detach"]);
    assert_eq!(
        s.call(
            &["node", "restore-declaration", "--apply", token, "--yes"],
            3
        )["code"],
        "stale_preview"
    );
    assert!(!s.project.join(".acf/node.toml").exists());
    let detached = s.apply(&args);
    assert_eq!(detached["mount_state"], "detached");
    let mut expected = original;
    expected["mount"]["active"] = false.into();
    assert_eq!(s.call(&["status"], 0), expected);
    assert_eq!(s.call(&["task", "list"], 1)["code"], "not_attached");
    assert_eq!(
        fs::read_to_string(s.project.join(".acf/keep.md")).unwrap(),
        "existing project content"
    );
}

#[test]
fn restore_declaration_does_not_reinstate_revoked_grants() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.file("README.md", "source for private record");
    let checkpoint = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "test",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let id = checkpoint["task_id"].as_str().unwrap();
    let node_path = s.project.join(".acf/node.toml");
    let original = fs::read(&node_path).unwrap();
    fs::remove_file(&node_path).unwrap();
    let args = ["node", "restore-declaration"];
    let old_preview = s.call(&args, 0);
    fs::write(&node_path, original).unwrap();
    s.apply(&["node", "attach", "--source", "docs/", "--source", ".docs/"]);
    let restricted_mount = s.call(&["status"], 0)["mount"].clone();
    fs::remove_file(&node_path).unwrap();
    let token = old_preview["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(
            &["node", "restore-declaration", "--apply", token, "--yes"],
            3
        )["code"],
        "stale_preview"
    );
    assert!(!node_path.exists());
    s.apply(&args);
    assert_eq!(s.call(&["status"], 0)["mount"], restricted_mount);
    assert_eq!(s.call(&["task", "resume", id], 0)["state"], "restricted");
}

#[test]
fn restore_declaration_refuses_wrong_working_copies_and_external_mounts() {
    let s = Sandbox::new();
    let args = ["node", "restore-declaration"];
    assert_eq!(s.call(&args, 1)["code"], "not_attached");
    assert!(!s.dir.path().join("data").exists());
    s.apply(&["node", "attach", "--external"]);
    assert_eq!(s.call(&args, 1)["code"], "invalid_target");
    assert!(!s.project.join(".acf").exists());

    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    fs::remove_dir_all(s.project.join(".acf")).unwrap();
    let preview = s.call(&args, 0);
    let token = preview["preview_token"].as_str().unwrap();
    let moved = s.dir.path().join("moved");
    fs::rename(&s.project, &moved).unwrap();
    fs::create_dir(&s.project).unwrap();
    let apply = ["node", "restore-declaration", "--apply", token, "--yes"];
    assert_eq!(s.at(&moved, &apply, 1)["code"], "not_attached");
    assert_eq!(s.call(&apply, 3)["code"], "mount_conflict");
    assert!(!s.project.join(".acf").exists());
    assert!(!moved.join(".acf").exists());
}

#[test]
fn restore_declaration_refuses_changed_or_occupied_targets() {
    let s = Sandbox::new();
    let args = ["node", "restore-declaration"];
    s.call(&["init", "--yes"], 0);
    let acf = s.project.join(".acf");
    let node = acf.join("node.toml");
    fs::remove_file(&node).unwrap();
    let preview = s.call(&args, 0);
    let token = preview["preview_token"].as_str().unwrap();
    let apply = ["node", "restore-declaration", "--apply", token, "--yes"];
    fs::rename(&acf, s.dir.path().join("old-acf")).unwrap();
    fs::create_dir(&acf).unwrap();
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert!(!node.exists());
    let preview = s.call(&args, 0);
    let token = preview["preview_token"].as_str().unwrap();
    let apply = ["node", "restore-declaration", "--apply", token, "--yes"];
    s.file(".acf/node.toml", "foreign or unreadable format");
    assert_eq!(s.call(&apply, 3)["code"], "node_conflict");
    assert_eq!(
        fs::read_to_string(&node).unwrap(),
        "foreign or unreadable format"
    );
    fs::remove_file(&node).unwrap();
    s.file(".acf/NODE.TOML", "case variant");
    assert_eq!(s.call(&args, 3)["code"], "node_conflict");
    assert_eq!(
        fs::read_to_string(acf.join("NODE.TOML")).unwrap(),
        "case variant"
    );
    fs::remove_dir_all(&acf).unwrap();
    s.file(".acf", "not a directory");
    assert_eq!(s.call(&args, 3)["code"], "node_conflict");
    assert_eq!(fs::read_to_string(&acf).unwrap(), "not a directory");
}

#[cfg(target_os = "linux")]
#[test]
fn restore_declaration_never_follows_links() {
    let s = Sandbox::new();
    let args = ["node", "restore-declaration"];
    s.call(&["init", "--yes"], 0);
    let acf = s.project.join(".acf");
    let node = acf.join("node.toml");
    fs::remove_file(&node).unwrap();
    let outside = s.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(outside.join("does-not-exist"), &node).unwrap();
    assert_eq!(s.call(&args, 3)["code"], "node_conflict");
    assert!(fs::symlink_metadata(&node).unwrap().is_symlink());
    fs::remove_dir_all(&acf).unwrap();
    std::os::unix::fs::symlink(&outside, &acf).unwrap();
    assert_eq!(s.call(&args, 3)["code"], "node_conflict");
    assert!(fs::symlink_metadata(&acf).unwrap().is_symlink());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn private_backup_round_trip_preserves_history_without_restoring_registry() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.file("README.md", "snapshot test evidence");
    let checkpoint = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "PRIVATE_BACKUP_TASK",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let task = checkpoint["task_id"].as_str().unwrap();
    let run = s.call(
        &[
            "run",
            "record",
            "--task",
            task,
            "--action",
            "private backup run",
            "--outcome",
            "succeeded",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let saved = s.call(&["status"], 0);
    let scope = &saved["mount"]["scope"];
    let data = s.dir.path().join("data");
    let registry = fs::read(data.join("registry.sqlite")).unwrap();
    let path = data
        .join("nodes")
        .join(scope["node_id"].as_str().unwrap())
        .join("mounts")
        .join(scope["mount_id"].as_str().unwrap())
        .join("state.sqlite");
    let state = fs::read(&path).unwrap();
    let preview = s.call(&["backup", "create"], 0);
    let id = preview["details"]["snapshot"]["backup_id"]
        .as_str()
        .unwrap();
    let args = [
        "backup",
        "create",
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ];
    assert_eq!(preview["applied"], false);
    assert_eq!(
        preview["details"]["snapshot"]["records"],
        serde_json::json!({"tasks":1,"runs":1,"memories":0})
    );
    assert_eq!(preview["details"]["encrypted"], false);
    assert!(!preview.to_string().contains("PRIVATE_BACKUP_TASK"));
    assert!(!data.join("backups").exists());
    assert_eq!(
        s.call(&["backup", "create", "--yes"], 2)["code"],
        "invalid_arguments"
    );
    assert_eq!(s.call(&["backup", "inspect", id], 1)["code"], "not_found");
    let applied = s.call(&args, 0);
    let backup = data.join("backups").join(format!("{id}.json"));
    assert_eq!(applied["backup_id"], id);
    assert_eq!(
        fs::canonicalize(applied["path"].as_str().unwrap()).unwrap(),
        fs::canonicalize(&backup).unwrap()
    );
    assert_eq!(acf_core::hash(&fs::read(&backup).unwrap()), id);
    assert_eq!(s.call(&args, 3)["code"], "name_conflict");
    assert_eq!(fs::read(&path).unwrap(), state);
    assert_eq!(
        s.call(&["backup", "restore", id], 3)["code"],
        "backup_conflict"
    );
    fs::remove_file(&path).unwrap();
    s.file("README.md", "new evidence after database loss");
    assert_eq!(s.call(&["backup", "inspect", id], 0)["records"]["runs"], 1);
    let restore = ["backup", "restore", id];
    assert_eq!(s.call(&restore, 0)["details"]["create_state"], true);
    assert!(!path.exists());
    let restored = s.apply(&restore);
    assert_eq!(restored["remapped_mount"], false);
    assert_eq!(s.call(&["status"], 0), saved);
    assert_eq!(fs::read(data.join("registry.sqlite")).unwrap(), registry);
    let resumed = s.call(&["task", "resume", task], 0);
    assert_eq!(resumed["record"], checkpoint);
    assert_eq!(resumed["needs_review"], true);
    assert_eq!(
        s.call(&["run", "show", run["run_id"].as_str().unwrap()], 0)["record"],
        run
    );
    assert_eq!(s.call(&restore, 3)["code"], "backup_conflict");
    assert_eq!(fs::read_dir(s.project.join(".acf")).unwrap().count(), 1);
    assert!(!s.dir.path().join("cache").exists());
}

#[test]
fn private_backup_migration_requires_target_grants_and_rechecks_verification() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.file("README.md", "migrate this verified quote");
    let memory = s.call(
        &[
            "memory",
            "add",
            "--kind",
            "fact",
            "--title",
            "sample",
            "--body",
            "migrate this verified quote",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let memory_id = memory["id"].as_str().unwrap();
    s.call(
        &[
            "memory",
            "verify-quote",
            memory_id,
            "--expected",
            "1",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let applied = s.apply(&["backup", "create"]);
    let id = applied["backup_id"].as_str().unwrap();
    let dest = s.dir.path().join("same-node");
    fs::create_dir_all(dest.join(".acf")).unwrap();
    fs::copy(
        s.project.join(".acf/node.toml"),
        dest.join(".acf/node.toml"),
    )
    .unwrap();
    fs::copy(s.project.join("README.md"), dest.join("README.md")).unwrap();
    s.apply_at(&dest, &["node", "attach"]);
    let restore = ["backup", "restore", id];
    assert_eq!(s.at(&dest, &restore, 4)["code"], "not_granted");
    assert!(
        s.at(&dest, &["memory", "list"], 0)["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.apply_at(&dest, &["node", "attach", "--source", "README.md"]);
    let mount = s.at(&dest, &["status"], 0)["mount"].clone();
    let pending = s.at(&dest, &restore, 0);
    assert_eq!(pending["details"]["memories_to_reverify"], 1);
    assert_eq!(pending["details"]["remap_mount"], true);
    let token = pending["preview_token"].as_str().unwrap();
    fs::write(dest.join("extra.md"), "additional target grant").unwrap();
    s.apply_at(
        &dest,
        &[
            "node",
            "attach",
            "--source",
            "README.md",
            "--source",
            "extra.md",
        ],
    );
    assert_eq!(
        s.at(
            &dest,
            &["backup", "restore", id, "--apply", token, "--yes"],
            3
        )["code"],
        "stale_preview"
    );
    s.apply_at(&dest, &["node", "attach", "--source", "README.md"]);
    assert_eq!(s.apply_at(&dest, &restore)["remapped_mount"], true);
    let restored = s.at(&dest, &["memory", "show", memory_id], 0);
    assert_eq!(restored["record"]["scope"], mount["scope"]);
    assert_eq!(restored["record"]["revision"], 2);
    assert_eq!(restored["record"]["status"], "candidate");
    assert!(restored["record"].get("verification").is_none());
    assert_eq!(s.at(&dest, &["status"], 0)["mount"], mount);
    assert_eq!(
        s.call(&["memory", "show", memory_id], 0)["record"]["status"],
        "verified"
    );

    let unrelated = s.dir.path().join("another-node");
    fs::create_dir(&unrelated).unwrap();
    s.at(&unrelated, &["init", "--yes"], 0);
    assert_eq!(s.at(&unrelated, &restore, 3)["code"], "mount_conflict");
    s.apply(&["node", "attach", "--source", ".docs/"]);
    assert_eq!(s.call(&["backup", "create"], 4)["code"], "not_granted");
}

#[test]
fn private_backup_can_move_to_an_independent_data_root_without_a_registry_copy() {
    let source = Sandbox::new();
    source.call(&["init", "--yes"], 0);
    let checkpoint = source.call(&["task", "checkpoint", "--goal", "portable", "--yes"], 0);
    let backup = source.apply(&["backup", "create"]);
    let id = backup["backup_id"].as_str().unwrap();

    let target = Sandbox::new();
    fs::create_dir(target.project.join(".acf")).unwrap();
    fs::copy(
        source.project.join(".acf/node.toml"),
        target.project.join(".acf/node.toml"),
    )
    .unwrap();
    target.apply(&["node", "attach"]);
    let target_mount = target.call(&["status"], 0)["mount"].clone();
    assert_eq!(
        target.call(&["backup", "inspect", id], 1)["code"],
        "not_found"
    );
    let vault = target.dir.path().join("data/backups");
    let mut builder = fs::DirBuilder::new();
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(false).create(&vault).unwrap();
    fs::copy(
        backup["path"].as_str().unwrap(),
        vault.join(format!("{id}.json")),
    )
    .unwrap();
    assert_eq!(
        target.call(&["backup", "inspect", id], 0)["records"]["tasks"],
        1
    );
    assert_eq!(
        target.apply(&["backup", "restore", id])["remapped_mount"],
        true
    );
    let resumed = target.call(
        &["task", "resume", checkpoint["task_id"].as_str().unwrap()],
        0,
    );
    assert_eq!(resumed["record"]["scope"], target_mount["scope"]);
    assert_eq!(resumed["record"]["goal"], "portable");
    assert_eq!(target.call(&["status"], 0)["mount"], target_mount);
}

#[test]
fn private_backup_apply_rejects_stale_and_corrupt_payloads() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    assert_eq!(s.call(&["backup", "create"], 1)["code"], "not_found");
    let t = s.call(&["task", "checkpoint", "--goal", "one", "--yes"], 0);
    let first = s.call(&["backup", "create"], 0);
    let token = first["preview_token"].as_str().unwrap();
    s.call(
        &[
            "task",
            "checkpoint",
            "--task",
            t["task_id"].as_str().unwrap(),
            "--expected",
            "1",
            "--goal",
            "two",
            "--yes",
        ],
        0,
    );
    assert_eq!(
        s.call(&["backup", "create", "--apply", token, "--yes"], 3)["code"],
        "stale_preview"
    );
    assert!(!s.dir.path().join("data/backups").exists());
    let backup = s.apply(&["backup", "create"]);
    let id = backup["backup_id"].as_str().unwrap();
    let path = s.dir.path().join("data/backups").join(format!("{id}.json"));
    let original = fs::read(&path).unwrap();
    assert_eq!(
        s.call(&["backup", "inspect", "../registry.sqlite"], 2)["code"],
        "invalid_input"
    );
    fs::write(&path, b"changed").unwrap();
    assert_eq!(
        s.call(&["backup", "inspect", id], 1)["code"],
        "invalid_backup"
    );
    assert_eq!(
        s.call(&["backup", "restore", id], 1)["code"],
        "invalid_backup"
    );
    fs::write(&path, original).unwrap();
    assert_eq!(s.call(&["backup", "inspect", id], 0)["records"]["tasks"], 1);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = fs::metadata(&path).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            s.call(&["backup", "inspect", id], 1)["code"],
            "unsafe_storage"
        );
    }
}

#[test]
fn quick_init_help_preview_and_defaults() {
    let s = Sandbox::new();
    let help = s.call(&["init"], 0);
    let help = help["init_help"].as_str().unwrap();
    let human_help = s.command_at(&s.project).arg("init").output().unwrap();
    assert!(human_help.status.success());
    assert_eq!(
        String::from_utf8(human_help.stdout).unwrap().trim_end(),
        help.trim_end()
    );
    for hint in [
        "acf init --yes",
        "acf init --preview",
        "--no-instructions",
        "README.md",
        "docs/",
        ".docs/",
        "acf node attach",
    ] {
        assert!(help.contains(hint));
    }
    let caps = s.call(&["capabilities"], 0);
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "init")
    );
    let preview = s.call(&["init", "--preview"], 0);
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["details"]["instructions"]["path"], "AGENTS.md");
    assert_eq!(preview["details"]["instructions"]["change"], "create");
    assert!(!s.project.join(".acf").exists());
    assert!(!s.project.join("AGENTS.md").exists());
    assert!(!s.dir.path().join("data").exists());
    let token = preview["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["init", "--apply", token], 2)["code"],
        "invalid_arguments"
    );
    assert_eq!(
        s.call(&["init", "--no-instructions", "--apply", token, "--yes"], 3)["code"],
        "stale_preview"
    );
    let applied = s.call(&["init", "--apply", token, "--yes"], 0);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["mount"]["grants"], preview["details"]["grants"]);
    assert_eq!(
        applied["mount"]["grants"],
        serde_json::json!([
            {"path": ".docs/", "required": false},
            {"path": "README.md", "required": false},
            {"path": "docs/", "required": false}
        ])
    );
    assert!(
        applied["next_steps"]["add_grant_example"]
            .as_str()
            .unwrap()
            .contains("node attach")
    );
    assert!(s.project.join(".acf/node.toml").exists());
    for path in ["README.md", "docs", ".docs"] {
        assert!(!s.project.join(path).exists());
    }
    assert_eq!(applied["instructions"]["state"], "installed");
    assert_eq!(
        fs::read_to_string(s.project.join("AGENTS.md")).unwrap(),
        preview["details"]["instructions"]["after"]
            .as_str()
            .unwrap()
    );
    assert!(
        preview["details"]["instructions"]["after"]
            .as_str()
            .unwrap()
            .contains("### ACF change endnotes")
    );
    let instructions = s.call(&["instructions", "status"], 0);
    assert_eq!(instructions["state"], "installed");
    assert_eq!(instructions["block_version"], "v9");
    assert_eq!(instructions["policy"], "read-only");
    assert_eq!(s.call(&["status"], 0)["mount"], applied["mount"]);
    assert_eq!(s.call(&["init", "--yes"], 3)["code"], "mount_conflict");
    assert_eq!(s.call(&["status"], 0)["mount"], applied["mount"]);

    s.file("extra.md", "new source");
    let attach = s.apply(&[
        "node",
        "attach",
        "--source",
        "README.md",
        "--source",
        "docs/",
        "--source",
        ".docs/",
        "--source",
        "extra.md",
    ]);
    assert_eq!(attach["mount"]["grants"].as_array().unwrap().len(), 4);
}

#[test]
fn quick_init_directory_grants_are_bounded_and_revocable() {
    let s = Sandbox::new();
    for dir in ["docs", ".docs/nested", "docs-other", "docs/.hidden"] {
        fs::create_dir_all(s.project.join(dir)).unwrap();
    }
    for path in [
        "docs/guide.md",
        ".docs/nested/guide.md",
        "docs/secret.md",
        "docs-other/guide.md",
        "docs/.hidden/guide.md",
        "docs/private.bin",
    ] {
        s.file(path, "directory sample body");
    }
    s.file("README.md", "project overview");
    s.call(&["init", "--yes"], 0);
    let context = |path, code| {
        s.call(
            &["context", "build", "--goal", "guide", "--path", path],
            code,
        )
    };
    let baseline = s.call(&["context", "build", "--goal", "guide"], 0);
    assert!(!baseline.to_string().contains("directory sample body"));
    for path in ["docs/guide.md", ".docs/nested/guide.md"] {
        assert!(
            context(path, 0)
                .to_string()
                .contains("directory sample body")
        );
    }
    for path in [
        "docs/",
        "docs-other/guide.md",
        "docs/../README.md",
        "docs/secret.md",
        "docs/.hidden/guide.md",
        "docs/private.bin",
    ] {
        assert_eq!(context(path, 4)["code"], "not_granted");
    }
    #[cfg(target_os = "linux")]
    {
        std::os::unix::fs::symlink(s.project.join("docs-other"), s.project.join("docs/linked"))
            .unwrap();
        let linked = context("docs/linked/guide.md", 0);
        assert_eq!(linked["unavailable"][0], "docs/linked/guide.md");
        assert!(!linked.to_string().contains("directory sample body"));
    }
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "guide",
            "--source",
            ".docs/nested/guide.md",
            "--yes",
        ],
        0,
    );
    let id = task["task_id"].as_str().unwrap();
    assert_eq!(
        s.call(&["task", "resume", id], 0)["source_review"][0]["state"],
        "current"
    );
    s.apply(&["node", "attach", "--source", "README.md"]);
    assert_eq!(context(".docs/nested/guide.md", 4)["code"], "not_granted");
    assert_eq!(s.call(&["task", "resume", id], 0)["state"], "restricted");
}

#[test]
fn quick_init_respects_existing_declarations_and_stale_previews() {
    let s = Sandbox::new();
    let preview = s.call(&["init", "--preview"], 0);
    let node = s.apply(&["node", "init"]);
    let token = preview["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["init", "--apply", token, "--yes"], 3)["code"],
        "stale_preview"
    );
    assert_eq!(s.call(&["status"], 0)["mount"], Value::Null);
    assert_eq!(s.call(&["init", "--yes"], 0)["node"], node["node"]);

    let other = Sandbox::new();
    fs::create_dir(other.project.join(".acf")).unwrap();
    other.file(".acf/node.toml", "unknown = true\n");
    assert_eq!(other.call(&["init", "--yes"], 3)["code"], "node_conflict");
    assert_eq!(
        fs::read_to_string(other.project.join(".acf/node.toml")).unwrap(),
        "unknown = true\n"
    );
    assert!(!other.dir.path().join("data").exists());
}

#[test]
fn quick_init_rejects_stale_instruction_preview_and_preserves_existing_content() {
    let s = Sandbox::new();
    s.file("AGENTS.md", "Original instructions.\n");
    let preview = s.call(&["init", "--preview"], 0);
    assert_eq!(preview["details"]["instructions"]["change"], "edit");
    let token = preview["preview_token"].as_str().unwrap();
    let edited = "Edited instructions.\n";
    s.file("AGENTS.md", edited);
    assert_eq!(
        s.call(&["init", "--apply", token, "--yes"], 3)["code"],
        "stale_preview"
    );
    assert!(!s.project.join(".acf").exists());
    assert!(!s.dir.path().join("data").exists());
    let applied = s.call(&["init", "--yes"], 0);
    assert_eq!(applied["instructions"]["change"], "edit");
    s.call(&["off", "--yes"], 0);
    assert_eq!(
        fs::read_to_string(s.project.join("AGENTS.md")).unwrap(),
        edited
    );
    assert_eq!(s.call(&["status"], 0)["mount"], applied["mount"]);
}

#[test]
fn quick_init_keeps_existing_instruction_policy() {
    let s = Sandbox::new();
    s.call(&["on", "--policy", "private", "--yes"], 0);
    let applied = s.call(&["init", "--yes"], 0);
    assert_eq!(applied["instructions"]["change"], "unchanged");
    assert_eq!(s.call(&["instructions", "status"], 0)["policy"], "private");
}

#[test]
fn quick_init_can_skip_conflicting_instructions() {
    let s = Sandbox::new();
    let original = "<!-- acf:instructions unknown -->\n";
    s.file("AGENTS.md", original);
    assert_eq!(
        s.call(&["init", "--yes"], 3)["code"],
        "instructions_conflict"
    );
    assert!(!s.project.join(".acf").exists());
    assert!(!s.dir.path().join("data").exists());
    let pre = s.call(&["init", "--no-instructions", "--preview"], 0);
    assert_eq!(pre["details"]["instructions"], Value::Null);
    let token = pre["preview_token"].as_str().unwrap();
    let applied = s.call(&["init", "--no-instructions", "--apply", token, "--yes"], 0);
    assert_eq!(applied["instructions"], Value::Null);
    assert_eq!(s.call(&["status"], 0)["mount"], applied["mount"]);
    assert_eq!(
        fs::read_to_string(s.project.join("AGENTS.md")).unwrap(),
        original
    );
}

#[test]
fn document_names_use_the_shared_format_without_writing() {
    let s = Sandbox::new();
    for dir in ["docs", ".docs"] {
        fs::create_dir(s.project.join(dir)).unwrap();
        s.file(&format!("{dir}/overview.md"), "existing content");
    }
    let caps = s.call(&["capabilities"], 0);
    assert!(caps["commands"].as_array().unwrap().iter().any(|cmd| {
        cmd["name"] == "doc name" && cmd["readOnly"] == true && cmd["writeScope"] == "none"
    }));
    let doc = s.call(
        &[
            "doc",
            "name",
            "--keywords",
            "NameRules",
            "--title",
            "命名: \"规范\"",
            "--summary",
            "重点：日期\n与冲突检查",
            "--created-date",
            "20261114",
        ],
        0,
    );
    assert_eq!(doc["filename"], "79738885-NameRules-20261114.md");
    assert_eq!(
        doc["frontmatter"],
        "---\ntitle: \"命名: \\\"规范\\\"\"\nkind: document\nsummary: \"重点：日期 与冲突检查\"\ncreated_at: \"2026-11-14\"\n---\n"
    );
    let name = |date, collision| {
        let mut args = vec![
            "doc",
            "name",
            "--keywords",
            "NameRules",
            "--created-date",
            date,
        ];
        if let Some(key) = collision {
            args.extend(["--collision-key", key]);
        }
        s.call(&args, 0)["filename"].as_str().unwrap().to_owned()
    };
    let older = name("20261114", None);
    assert_eq!(older, "79738885-NameRules-20261114.md");
    assert!(name("20261115", None) < older);
    assert_eq!(
        name("20261114", Some("k7m2q9")),
        "79738885-NameRules-k7m2q9-20261114.md"
    );
    let utc_date = || chrono::Utc::now().format("%Y%m%d").to_string();
    let before = utc_date();
    let current = s.call(&["doc", "name", "--keywords", "NameRules"], 0);
    let date = current["created_date"].as_str().unwrap();
    assert!(date == before || date == utc_date()); // Allow a call across UTC midnight.
    assert_eq!(current["filename"], name(date, None));
    for dir in ["docs", ".docs"] {
        assert_eq!(fs::read_dir(s.project.join(dir)).unwrap().count(), 1);
        assert_eq!(
            fs::read(s.project.join(dir).join("overview.md")).unwrap(),
            b"existing content"
        );
    }
    assert_eq!(fs::read_dir(&s.project).unwrap().count(), 2);
    assert!(!s.dir.path().join("data").exists());
    assert!(!s.dir.path().join("cache").exists());
}

#[test]
fn document_names_reject_invalid_parts() {
    let s = Sandbox::new();
    for (keywords, date, collision) in [
        ("../NameRules", "20261114", "k1"),
        ("NameRules", "20260229", "k1"),
        ("NameRules", "2026-11-14", "k1"),
        ("NameRules", "00000101", "k1"),
        ("NameRules", "20261114", "X/"),
    ] {
        assert_eq!(
            s.call(
                &[
                    "doc",
                    "name",
                    "--keywords",
                    keywords,
                    "--created-date",
                    date,
                    "--collision-key",
                    collision
                ],
                2
            )["code"],
            "invalid_name"
        );
    }
}

#[test]
fn instructions_preview_scope_and_lifecycle() {
    let s = Sandbox::new();
    let path = s.project.join("AGENTS.md");
    let status = || s.call(&["instructions", "status"], 0);
    assert_eq!(status()["state"], "absent");
    let preview = s.call(&["on"], 0);
    assert_eq!(preview["details"]["change"], "create");
    assert_eq!(preview["details"]["policy"], "read-only");
    assert!(!path.exists());
    let token = preview["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["on", "--policy", "shared", "--apply", token, "--yes"], 3)["code"],
        "stale_preview"
    );
    s.call(&["instructions", "install", "--apply", token, "--yes"], 0);
    let block = fs::read_to_string(&path).unwrap();
    assert!(block.is_ascii());
    assert!(
        block
            .starts_with("---\ntitle: \"ACF project instructions\"\nkind: instructions\nsummary: ")
    );
    assert!(block.contains("\n---\n<!-- acf:instructions v9 created -->\n"));
    assert_eq!(preview["details"]["after"], block);
    for rule in [
        "### New Markdown filenames",
        "`docs/` or `.docs/`",
        "`.acf/knowledge/`",
        "<reverse-date>-<YYYYMMDD>-<task-number>",
        "99999999 - YYYYMMDD",
        "79738780-20261219-01/\n      00-RelayRefactor.md\n      01-ReviewRelayLogic.md\n      02-AddRegressionTestCases.md",
        "79738780-20261219-02/\n      00-AtlasA0Acceptance.md\n      01-ConfirmAcceptanceScope.md",
        "case-only matches",
        "Do not overwrite",
        "Preserve required stable paths",
        "acf doc name --keywords",
        "for `data.frontmatter`, not `data.filename`",
        "Each document's `created_at` is its own UTC creation date",
    ] {
        assert!(block.contains(rule), "missing naming rule: {rule}");
    }
    let (_, naming) = block.split_once("### New Markdown filenames").unwrap();
    let (naming, _) = naming.split_once("### ACF change endnotes").unwrap();
    for rule in [
        "as the baseline, not the complete metadata",
        "Reuse the project's existing keys, value types, and status vocabulary",
        "kind: development-plan",
        "status: in-progress",
        "in_progress:",
        "next_priority:",
        "replace `kind` rather than adding a duplicate key",
        "preserve unrelated fields and `created_at`",
        "not to ACF-managed knowledge or export schemas",
    ] {
        assert!(
            naming.contains(rule),
            "missing document metadata rule: {rule}"
        );
    }
    for rule in [
        "### ACF change endnotes",
        "every task's final reply, including read-only tasks",
        "horizontal rule (`---`",
        "under `.acf/`",
        "`data.mount.grants`",
        "[docs/overview.md](docs/overview.md)",
        "Do not count reads, previews or pre-existing changes",
        "If there were no in-scope changes, say so explicitly",
        "grant coverage could not be verified",
    ] {
        assert!(block.contains(rule), "missing endnote rule: {rule}");
    }
    assert_eq!(status()["policy"], "read-only");
    assert_eq!(status()["block_version"], "v9");
    let skill = s.call(&["resource", "skill"], 0);
    let skill = skill["content"].as_str().unwrap();
    assert!(skill.contains("`docs/` or `.docs/`"));
    assert!(skill.contains("<reverse-date>-<YYYYMMDD>-<task-number>"));
    assert!(skill.contains("00-<PascalCaseKeywords>.md"));
    assert!(skill.contains("01-<PascalCaseKeywords>.md"));
    assert!(skill.contains("for `data.frontmatter`, not `data.filename`"));
    assert!(skill.contains("`next_priority`"));
    assert!(skill.contains("## ACF change endnotes"));
    for source in [block.as_str(), skill] {
        let (_, structure) = source
            .split_once("## Markdown structure and links")
            .unwrap();
        for rule in [
            "not a fixed line, character or token limit",
            "Reuse existing topic documents",
            "not numbered parts",
            "single-file",
            "relative Markdown links",
            "back to the overview",
            "one authoritative source",
            "unrelated files or ACF-managed records",
        ] {
            assert!(structure.contains(rule), "missing structure rule: {rule}");
        }
    }
    for policy in ["private", "shared"] {
        s.apply(&["on", "--policy", policy]);
        assert_eq!(status()["policy"], policy);
        assert_eq!(s.apply(&["on"])["change"], "unchanged");
    }
    assert_eq!(s.apply(&["instructions", "remove"])["change"], "edit");
    assert!(fs::read(&path).unwrap().is_empty());
    assert_eq!(status()["exists"], true);
    assert_eq!(status()["state"], "absent");
    assert_eq!(s.apply(&["off"])["change"], "unchanged");
    assert!(!s.project.join(".acf").exists());
    assert!(!s.dir.path().join("data").exists());
    assert!(!s.dir.path().join("cache").exists());
}

#[test]
fn off_keeps_a_file_created_by_on_and_does_not_create_a_missing_file() {
    let s = Sandbox::new();
    let path = s.project.join("AGENTS.md");
    assert_eq!(s.call(&["off", "--yes"], 0)["change"], "unchanged");
    assert!(!path.exists());

    assert_eq!(s.call(&["on", "--yes"], 0)["change"], "create");
    let before = fs::read_to_string(&path).unwrap();
    let preview = s.call(&["off"], 0);
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["details"]["change"], "edit");
    assert_eq!(preview["details"]["before"], before);
    assert_eq!(preview["details"]["after"], "");
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    let token = preview["preview_token"].as_str().unwrap();
    let applied = s.call(&["off", "--apply", token, "--yes"], 0);
    assert_eq!(applied["change"], "edit");
    assert_eq!(applied["state"], "absent");
    assert!(fs::read(&path).unwrap().is_empty());

    assert_eq!(s.call(&["on", "--yes"], 0)["change"], "edit");
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .starts_with("<!-- acf:instructions v9 existing -->")
    );
    assert_eq!(s.call(&["off", "--yes"], 0)["change"], "edit");
    assert!(fs::read(&path).unwrap().is_empty());
}

#[test]
fn instruction_switches_preview_when_redirected_and_apply_with_yes() {
    let s = Sandbox::new();
    let path = s.project.join("AGENTS.md");
    let original = "# Project rules\nKeep this line.\n";
    s.file("AGENTS.md", original);

    for (switch, instruction, expected_state) in
        [("on", "install", "installed"), ("off", "remove", "absent")]
    {
        let before = fs::read(&path).unwrap();
        let mut args = vec![switch];
        if switch == "on" {
            args.extend(["--policy", "private"]);
        }
        let preview = s.call(&args, 0);
        assert_eq!(preview["applied"], false);
        assert_eq!(preview["details"]["change"], "edit");
        let token = preview["preview_token"].as_str().unwrap();
        assert_eq!(
            s.call(&[switch, "--apply", token], 2)["code"],
            "invalid_arguments"
        );

        // Without --json, redirected output must still contain just a preview.
        let out = s.command_at(&s.project).args(&args).output().unwrap();
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
        let redirected: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(redirected["applied"], false);
        assert_eq!(redirected["details"], preview["details"]);

        assert_eq!(s.call(&["instructions", instruction], 0)["applied"], false);
        for flag in ["--yes", "--apply"] {
            let mut low_level = vec!["instructions", instruction, flag];
            if flag == "--apply" {
                low_level.push(token);
            }
            assert_eq!(s.call(&low_level, 2)["code"], "invalid_arguments");
        }
        assert_eq!(fs::read(&path).unwrap(), before);

        args.push("--yes");
        let applied = s.call(&args, 0);
        assert_eq!(applied["applied"], true);
        assert_eq!(applied["change"], "edit");
        assert_eq!(applied["state"], expected_state);
        if switch == "on" {
            assert_eq!(applied["policy"], "private");
        }
        let after = fs::read(&path).unwrap();
        assert_ne!(after, before);

        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(s.call(&args, 0)["change"], "unchanged");
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read(&path).unwrap(), after);
    }
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert_eq!(
        s.call(&["off", "--policy", "private"], 2)["code"],
        "invalid_arguments"
    );
}

#[test]
fn legacy_instructions_can_be_removed_or_upgraded_without_changing_scope() {
    let v4 = format!(
        "<!-- acf:instructions v4 created private -->\n{}<!-- /acf:instructions -->\n",
        include_str!("../crates/acf-runtime/src/instructions-v3.md")
            .replace("\r\n", "\n")
            .replace("{{scope}}", "Save substantive progress as private checkpoints and deduplicated private candidates. Shared notes require separate authorization.")
    );
    let v3 = format!(
        "<!-- acf:instructions v3 created read-only b46456ffc720184a3db7ae7597d8f8b8980c75a002051a25276377f5f6e41b21 -->\n{}<!-- /acf:instructions -->\n",
        include_str!("../crates/acf-runtime/src/instructions-v3.md")
            .replace("\r\n", "\n")
            .replace("{{scope}}", "Do not persist checkpoints, private memory or shared notes without separate authorization.")
    );
    let v5 = v4
        .replacen("v4 created", "v5 created", 1)
        .replace(
            "<!-- /acf:instructions -->",
            concat!(
                "- Start each new document with YAML front matter. Pass `--title` and `--summary` to `acf doc name` and copy `data.frontmatter` to the very top, before the heading. Use a short summary of the purpose and key findings, without secrets or unapproved information. Preserve existing metadata on edits.\n",
                "<!-- /acf:instructions -->",
            ),
        );
    let v6 = v5.replacen("v5 created", "v6 created", 1).replace(
        "<!-- /acf:instructions -->",
        &format!(
            "{}<!-- /acf:instructions -->",
            include_str!("../crates/acf-runtime/src/instructions-endnotes.md")
                .replace("\r\n", "\n")
        ),
    );
    let v7 = v6.replacen("v6 created", "v7 created", 1).replace(
        "\n### ACF change endnotes",
        &format!(
            "{}\n### ACF change endnotes",
            include_str!("../crates/acf-runtime/src/instructions-document-metadata.md")
                .replace("\r\n", "\n")
        ),
    );
    let v8 = v7.replacen("v7 created", "v8 created", 1).replace(
        "\n### ACF change endnotes",
        &format!(
            "{}\n### ACF change endnotes",
            include_str!("../crates/acf-runtime/src/instructions-document-structure.md")
                .replace("\r\n", "\n")
        ),
    );
    for (version, policy, legacy) in [
        (
            "v1",
            "private",
            include_str!("fixtures/instructions-v1-private.md"),
        ),
        (
            "v2",
            "private",
            include_str!("fixtures/instructions-v2-private.md"),
        ),
        ("v3", "read-only", v3.as_str()),
        ("v4", "private", v4.as_str()),
        ("v5", "private", v5.as_str()),
        ("v6", "private", v6.as_str()),
        ("v7", "private", v7.as_str()),
        ("v8", "private", v8.as_str()),
    ] {
        let s = Sandbox::new();
        let legacy = legacy.replace("\r\n", "\n");
        let path = s.project.join("AGENTS.md");
        s.file("AGENTS.md", &legacy);
        let status = || s.call(&["instructions", "status"], 0);
        assert_eq!(status()["state"], "installed");
        assert_eq!(status()["block_version"], version);
        assert_eq!(s.apply(&["off"])["change"], "edit");
        assert!(fs::read(&path).unwrap().is_empty());

        let user_rules = "# Project rules\r\nKeep these bytes";
        let original = legacy.replace('\n', "\r\n") + user_rules;
        s.file("AGENTS.md", &original);
        let preview = s.call(&["on"], 0);
        assert_eq!(preview["details"]["change"], "edit");
        assert_eq!(preview["details"]["policy"], policy);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        let token = preview["preview_token"].as_str().unwrap();
        s.call(&["on", "--apply", token, "--yes"], 0);
        assert_eq!(status()["block_version"], "v9");
        assert_eq!(status()["policy"], policy);
        let upgraded = fs::read_to_string(&path).unwrap();
        assert!(upgraded.contains("### New Markdown filenames"));
        assert!(upgraded.contains("00-<PascalCaseKeywords>.md"));
        assert!(!upgraded.contains("use the same filename format as `.acf/knowledge/`"));
        assert!(upgraded.contains("### Markdown structure and links"));
        assert!(upgraded.contains("### ACF change endnotes"));
        assert!(upgraded.ends_with(user_rules));
        assert!(!upgraded.replace("\r\n", "").contains('\n'));
        assert_eq!(s.apply(&["on"])["change"], "unchanged");
        assert_eq!(s.apply(&["off"])["change"], "edit");
        assert_eq!(fs::read_to_string(path).unwrap(), user_rules);
    }

    for (version, legacy) in [("v6", v6), ("v7", v7), ("v8", v8)] {
        let s = Sandbox::new();
        let customized = legacy.replace("Plans, passing tests", "Our plans, passing tests");
        s.file("AGENTS.md", &customized);
        let status = s.call(&["instructions", "status"], 0);
        assert_eq!(status["block_version"], version);
        assert_eq!(status["state"], "customized");
        assert_eq!(s.apply(&["on"])["change"], "unchanged");
        assert_eq!(
            fs::read_to_string(s.project.join("AGENTS.md")).unwrap(),
            customized
        );
    }
}

#[test]
fn instructions_preserve_existing_bytes_and_new_user_content() {
    for original in [
        "",
        "---\ntitle: \"ACF project instructions\"\nkind: instructions\nsummary: \"Project workflow, approval boundaries, and Markdown conventions for agents.\"\n---\n",
        "\u{feff}---\r\ntitle: Example\r\n---\r\n# 手写\r\nNo final newline",
        "# Project rules\nAsk before publishing.\n",
    ] {
        let s = Sandbox::new();
        let name = "agents.md";
        let path = s.project.join(name);
        s.file(name, original);
        let preview = s.call(&["on"], 0);
        assert_eq!(preview["details"]["path"], name);
        assert!(preview["details"]["host_filename_notice"].is_string());
        s.apply(&["on"]);
        let managed = fs::read_to_string(&path).unwrap();
        if original.starts_with('\u{feff}') {
            assert!(managed.starts_with("\u{feff}---\r\ntitle: Example\r\n---\r\n<!-- acf:"));
            assert!(!managed.replace("\r\n", "").contains('\n'));
        }
        assert_eq!(s.apply(&["off"])["change"], "edit");
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    }
    let s = Sandbox::new();
    s.apply(&["on"]);
    let managed = fs::read_to_string(s.project.join("AGENTS.md")).unwrap();
    s.file("AGENTS.md", &(managed + "New user rules\n"));
    s.apply(&["off"]);
    assert_eq!(
        fs::read(s.project.join("AGENTS.md")).unwrap(),
        b"New user rules\n"
    );
}

#[test]
fn removal_does_not_delete_edited_frontmatter() {
    let s = Sandbox::new();
    s.call(&["on", "--yes"], 0);
    let path = s.project.join("AGENTS.md");
    let text = fs::read_to_string(&path).unwrap();
    let text = text.replace("ACF project instructions", "Team instructions");
    s.file("AGENTS.md", &text);
    assert_eq!(s.call(&["on", "--yes"], 0)["change"], "unchanged");
    assert_eq!(s.apply(&["off"])["change"], "edit");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        text.split_once("<!-- acf:").unwrap().0
    );
}

#[test]
fn instructions_refuse_stale_or_unowned_edits() {
    let s = Sandbox::new();
    s.file("AGENTS.md", "outside the block");
    s.apply(&["on"]);
    let managed = fs::read_to_string(s.project.join("AGENTS.md")).unwrap();
    let preview = s.call(&["off"], 0);
    s.file("AGENTS.md", &(managed.clone() + " changed"));
    assert_eq!(
        s.call(
            &[
                "off",
                "--apply",
                preview["preview_token"].as_str().unwrap(),
                "--yes"
            ],
            3
        )["code"],
        "stale_preview"
    );
    let modified = managed.replace("Plans, passing tests", "My plans, passing tests");
    s.file("AGENTS.md", &modified);
    let status = s.call(&["instructions", "status"], 0);
    assert_eq!(status["state"], "customized");
    assert!(
        status["review"]["current"]
            .as_str()
            .unwrap()
            .contains("My plans")
    );
    assert!(!status["review"].to_string().contains("outside the block"));
    assert_eq!(s.call(&["on", "--yes"], 0)["change"], "unchanged");
    assert_eq!(
        s.call(&["off", "--yes"], 3)["code"],
        "instructions_conflict"
    );
    assert_eq!(
        s.call(&["on", "--policy", "shared", "--yes"], 3)["code"],
        "instructions_conflict"
    );
    assert_eq!(
        fs::read_to_string(s.project.join("AGENTS.md")).unwrap(),
        modified
    );
    for drift in [
        managed.replace("<!-- /acf:instructions -->", ""),
        managed.repeat(2),
    ] {
        s.file("AGENTS.md", &drift);
        assert_eq!(s.call(&["off"], 3)["code"], "instructions_conflict");
        assert_eq!(s.call(&["on"], 3)["code"], "instructions_conflict");
        assert_eq!(
            fs::read_to_string(s.project.join("AGENTS.md")).unwrap(),
            drift
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn instructions_refuse_name_ambiguity_and_links() {
    let s = Sandbox::new();
    s.file("AGENTS.md", "first");
    s.file("agents.md", "second");
    assert_eq!(s.call(&["on"], 3)["code"], "instructions_conflict");
    let link = s.project.join("agents.md");
    fs::remove_file(&link).unwrap();
    fs::hard_link(s.project.join("AGENTS.md"), s.dir.path().join("link")).unwrap();
    assert_eq!(s.call(&["on"], 1)["code"], "source_unavailable");
    fs::remove_file(s.project.join("AGENTS.md")).unwrap();
    std::os::unix::fs::symlink(s.dir.path().join("link"), link).unwrap();
    assert_eq!(s.call(&["on"], 1)["code"], "filesystem");
    assert_eq!(fs::read(s.dir.path().join("link")).unwrap(), b"first");
}

#[test]
fn capabilities_report_the_build_platform() {
    let s = Sandbox::new();
    let caps = s.call(&["capabilities"], 0);
    assert_eq!(caps["platform"], std::env::consts::OS);
    let command = caps["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "memory share-update");
    assert_eq!(command.is_some(), cfg!(windows));
    if let Some(command) = command {
        assert_eq!(command["writeScope"], "project");
        assert_eq!(command["readOnly"], false);
    }
    assert_eq!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "memory share-update"),
        cfg!(windows)
    );
    #[cfg(not(windows))]
    assert_eq!(
        s.call(&["memory", "share-update"], 2)["code"],
        "invalid_arguments"
    );
}
#[test]
fn only_explicit_release_operations_can_use_the_network() {
    let s = Sandbox::new();
    let caps = s.call(&["capabilities"], 0);
    assert_eq!(caps["network"], true);
    assert_eq!(caps["networkByDefault"], false);
    let online: Vec<_> = caps["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["requiresNetwork"] == true)
        .collect();
    assert_eq!(online.len(), 3);
    assert_eq!(online[2]["name"], "update --online");
    assert_eq!(online[2]["readOnly"], false);
    assert_eq!(
        s.call(&["update", "--online", "--yes"], 1)["code"],
        "unmanaged_install"
    );
    assert_eq!(online[1]["name"], "update --from");
    assert_eq!(online[1]["writeScope"], "installation");
    assert_eq!(
        s.call(&["update", "--rollback", "--yes"], 1)["code"],
        "unmanaged_install"
    );
    assert_eq!(online[0]["name"], "update --check");
    assert_eq!(online[0]["readOnly"], true);
    assert_eq!(online[0]["writeScope"], "none");
    for args in [
        &["update"][..],
        &["update", "--yes"],
        &["update", "--check", "--yes"],
        &["update", "--online"],
        &["update", "--online", "--yes", "--check"],
        &["update", "--online", "--yes", "--rehearsal"],
        &["update", "--online", "--yes", "--rollback"],
        &[
            "update", "--online", "--yes", "--from", ".", "--to", "1.0.0", "--commit", "bad",
        ],
    ] {
        assert_eq!(s.call(args, 2)["code"], "invalid_arguments");
    }
    assert!(
        s.call(&["update", "--help"], 0)["text"]
            .as_str()
            .unwrap()
            .contains("--check")
    );
    assert!(!s.dir.path().join("data").exists());
    assert!(!s.dir.path().join("cache").exists());
    assert_eq!(fs::read_dir(&s.project).unwrap().count(), 0);
}

#[test]
fn readonly_until_exact_approval() {
    let s = Sandbox::new();
    s.file("README.md", "alpha");
    for a in [
        &["paths"][..],
        &["inspect"],
        &["status"],
        &["capabilities"],
        &["node", "init"],
        &["node", "attach", "--external", "--source", "README.md"],
    ] {
        s.call(a, 0);
    }
    assert!(!s.project.join(".acf").exists());
    assert!(!s.dir.path().join("data").exists());
    assert!(!s.dir.path().join("cache").exists());
    let a = ["node", "attach", "--external", "--source", "README.md"];
    let pre = s.call(&a, 0);
    s.file("README.md", "beta");
    let mut cmd = a.to_vec();
    cmd.extend(["--apply", pre["preview_token"].as_str().unwrap(), "--yes"]);
    assert_eq!(s.call(&cmd, 3)["code"], "stale_preview");
    assert!(!s.dir.path().join("data").exists());
    assert_eq!(s.call(&["bad-command"], 2)["code"], "invalid_arguments");
}
#[test]
fn contextual_checkpoint_across_processes() {
    let s = Sandbox::new();
    s.file("AGENTS.md", "original instructions\r\n");
    s.file("Cargo.toml", "[package]\nname='example'\n");
    s.file("ui.md", "colour palette");
    s.apply(&["node", "init"]);
    s.apply(&[
        "node",
        "attach",
        "--rule",
        "AGENTS.md",
        "--source",
        "Cargo.toml",
        "--source",
        "ui.md",
    ]);
    let ctx = |goal: &str| s.call(&["context", "build", "--goal", goal], 0);
    let build = ctx("build");
    assert_eq!(build["host_injection"], "unknown");
    assert!(
        build["bundle"]["deferred"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "ui.md")
    );
    let ui = ctx("colour");
    assert!(
        ui["bundle"]["deferred"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "Cargo.toml")
    );
    assert_eq!(
        s.call(&["context", "build", "--goal", "test", "--budget", "2"], 4)["code"],
        "budget_blocked"
    );
    let t = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "review",
            "--hypothesis",
            "possible drift",
            "--next",
            "review source",
            "--source",
            "ui.md",
            "--yes",
        ],
        0,
    );
    let id = t["task_id"].as_str().unwrap();
    let r = s.call(
        &[
            "run",
            "record",
            "--task",
            id,
            "--action",
            "checked colour",
            "--outcome",
            "succeeded",
            "--source",
            "ui.md",
            "--yes",
        ],
        0,
    );
    assert_eq!(r["task_id"], id);
    let export = [
        "run",
        "export",
        r["run_id"].as_str().unwrap(),
        "--keywords",
        "ReviewResult",
        "--summary",
        "Approved summary only",
    ];
    let report = s.apply(&export);
    let exported = fs::read_to_string(s.project.join(report["path"].as_str().unwrap())).unwrap();
    let (header, body) = exported
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---\n")
        .unwrap();
    assert!(header.contains("source_revision: 1"));
    assert!(header.contains("kind: run-report\nsummary: \"Approved summary only\""));
    assert!(body.contains("Approved summary only"));
    assert!(!exported.contains("checked colour"));
    let second = s.apply(&export);
    assert_ne!(report["path"], second["path"]);
    assert_eq!(s.call(&export, 3)["code"], "name_conflict");
    assert_eq!(
        fs::read_to_string(s.project.join(report["path"].as_str().unwrap())).unwrap(),
        exported
    );
    s.file("ui.md", "changed");
    let v = s.call(&["task", "resume", id], 0);
    assert_eq!(v["needs_review"], true);
    assert_eq!(v["source_review"][0]["state"], "changed");
    let bundle = s.call(&["context", "build", "--goal", "review", "--task", id], 0);
    assert_eq!(bundle["task"]["needs_review"], true);
    assert!(bundle["task"].get("record").is_none());
    let args = [
        "task",
        "checkpoint",
        "--task",
        id,
        "--expected",
        "1",
        "--goal",
        "new",
        "--source",
        "ui.md",
        "--yes",
    ];
    assert_eq!(s.call(&args, 0)["revision"], 2);
    assert_eq!(s.call(&args, 3)["code"], "revision_conflict");
    s.apply(&["node", "detach"]);
    assert_eq!(s.call(&["task", "resume", id], 1)["code"], "not_attached");
    assert_eq!(
        fs::read(s.project.join("AGENTS.md")).unwrap(),
        b"original instructions\r\n"
    );
    assert!(s.project.join(".acf/node.toml").is_file());
    s.apply(&["node", "attach", "--source", "ui.md"]);
    assert_eq!(s.call(&["task", "resume", id], 0)["record"]["revision"], 2);
}
#[test]
fn memory_freshness_cache_and_revocation() {
    let s = Sandbox::new();
    s.file("README.md", "documented invariant");
    s.apply(&["node", "attach", "--external", "--source", "README.md"]);
    let v = s.call(
        &[
            "memory",
            "add",
            "--kind",
            "fact",
            "--title",
            "sample",
            "--body",
            "documented invariant",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let id = v["id"].as_str().unwrap();
    assert!(
        s.call(&["memory", "search", "invariant"], 0)["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        s.call(
            &[
                "memory",
                "verify-quote",
                id,
                "--expected",
                "1",
                "--source",
                "README.md",
                "--yes"
            ],
            0
        )["status"],
        "verified"
    );
    assert_eq!(
        s.call(&["memory", "search", "invariant"], 0)["items"][0]["record"]["id"],
        id
    );
    s.call(&["index", "status"], 0);
    assert!(!s.dir.path().join("cache").exists());
    s.call(&["index", "refresh", "--yes"], 0);
    assert_eq!(
        s.call(
            &["context", "build", "--goal", "use fact", "--memory", id],
            0
        )["memory"]["quotation"],
        "documented invariant"
    );
    s.file("README.md", "changed source");
    assert_eq!(
        s.call(
            &["context", "build", "--goal", "use fact", "--memory", id],
            1
        )["code"],
        "not_verified"
    );
    assert_eq!(
        s.call(&["index", "status"], 0)["changes"][0]["change"],
        "modified"
    );
    assert!(
        s.call(&["memory", "search", "invariant"], 0)["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fs::remove_dir_all(s.dir.path().join("cache")).unwrap();
    assert_eq!(s.call(&["memory", "show", id], 0)["needs_review"], true);
    s.apply(&["node", "attach", "--external"]);
    assert_eq!(s.call(&["memory", "show", id], 0)["state"], "restricted");
    assert!(!s.project.join(".acf").exists());
}
#[test]
fn private_state_is_mount_local_and_shared_markdown_is_portable() {
    let s = Sandbox::new();
    s.apply(&["node", "init"]);
    s.apply(&["node", "attach"]);
    let v = s.call(
        &[
            "memory",
            "add",
            "--kind",
            "decision",
            "--title",
            "private",
            "--body",
            "private text",
            "--yes",
        ],
        0,
    );
    let share = [
        "memory",
        "share-new",
        "--kind",
        "decision",
        "--title",
        "Quoted: \"UTC\"",
        "--keywords",
        "TimeZone",
        "--body",
        "Team uses UTC.",
    ];
    let preview = s.call(&share, 0);
    assert_eq!(preview["details"]["summary"], "Team uses UTC.");
    let doc = s.apply(&share);
    let path = doc["path"].as_str().unwrap();
    let name = Path::new(path).file_stem().unwrap().to_str().unwrap();
    let parts: Vec<_> = name.split('-').collect();
    assert_eq!(parts[1], "TimeZone");
    assert_eq!(
        parts[0].parse::<u32>().unwrap() + parts[2].parse::<u32>().unwrap(),
        99999999
    );
    let team = fs::read_to_string(s.project.join(path)).unwrap();
    let (header, body) = team
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---\n")
        .unwrap();
    assert!(header.contains("status: candidate"));
    assert!(header.contains("summary: \"Team uses UTC.\""));
    assert!(body.contains("Team uses UTC."));
    assert!(!team.contains("private text"));
    let clone = s.dir.path().join("clone");
    fs::create_dir_all(clone.join(".acf")).unwrap();
    fs::copy(
        s.project.join(".acf/node.toml"),
        clone.join(".acf/node.toml"),
    )
    .unwrap();
    s.apply_at(&clone, &["node", "attach"]);
    assert_eq!(
        s.at(&clone, &["memory", "show", v["id"].as_str().unwrap()], 1)["code"],
        "not_found"
    );
    assert_ne!(
        s.call(&["status"], 0)["mount"]["scope"]["mount_id"],
        s.at(&clone, &["status"], 0)["mount"]["scope"]["mount_id"]
    );
}
#[test]
fn routing_is_evidence_not_authority() {
    let s = Sandbox::new();
    s.apply(&["node", "init"]);
    s.file(
        ".acf/routes.toml",
        "schema_version=1\n[[route]]\ngoal_contains='ship'\nsource='release.md'\nrequired=true\n",
    );
    s.file("release.md", "review exact artifact first");
    s.apply(&["node", "attach", "--source", ".acf/routes.toml"]);
    assert_eq!(
        s.call(&["context", "build", "--goal", "ship"], 4)["code"],
        "not_granted"
    );
    s.apply(&[
        "node",
        "attach",
        "--source",
        ".acf/routes.toml",
        "--source",
        "release.md",
    ]);
    let b = s.call(&["context", "build", "--goal", "ship"], 0);
    assert_eq!(
        b["bundle"]["fragments"][0]["text"],
        "review exact artifact first"
    );
    assert_eq!(b["routes"]["release.md"], true);
    assert!(
        s.call(&["context", "build", "--goal", "adjust colors"], 0)["bundle"]["fragments"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.file("release.md", "maintainer edit");
    assert_eq!(
        s.call(&["context", "build", "--goal", "ship"], 0)["bundle"]["fragments"][0]["text"],
        "maintainer edit"
    );
}
#[test]
fn two_writers_one_revision() {
    let s = Sandbox::new();
    s.apply(&["node", "attach", "--external"]);
    let t = s.call(&["task", "checkpoint", "--goal", "v1", "--yes"], 0);
    let id = t["task_id"].as_str().unwrap();
    let invoke = || {
        Command::new(env!("CARGO_BIN_EXE_acf"))
            .current_dir(&s.project)
            .env("ACF_DATA_HOME", s.dir.path().join("data"))
            .env("ACF_CACHE_HOME", s.dir.path().join("cache"))
            .args([
                "--json",
                "task",
                "checkpoint",
                "--task",
                id,
                "--expected",
                "1",
                "--goal",
                "v2",
                "--yes",
            ])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut a = invoke();
    let mut b = invoke();
    let mut codes = [
        a.wait().unwrap().code().unwrap(),
        b.wait().unwrap().code().unwrap(),
    ];
    codes.sort();
    assert_eq!(codes, [0, 3]);
}
#[test]
fn refuses_overlapping_roots_without_writing() {
    let s = Sandbox::new();
    let data = s.dir.path().join("data");
    let out = Command::new(env!("CARGO_BIN_EXE_acf"))
        .current_dir(&s.project)
        .env("ACF_DATA_HOME", &data)
        .env("ACF_CACHE_HOME", data.join("child"))
        .args(["paths", "--json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["error"]["code"],
        "invalid_root"
    );
    assert!(!data.exists());
}
#[test]
fn rejects_unsafe_inputs_and_never_takes_over() {
    let s = Sandbox::new();
    s.file("README.md", "inputs");
    fs::hard_link(s.project.join("README.md"), s.project.join("hardlink.md")).unwrap();
    assert_eq!(
        s.call(
            &["node", "attach", "--external", "--source", "hardlink.md"],
            1,
        )["code"],
        "source_unavailable"
    );
    #[cfg(target_os = "linux")]
    {
        std::os::unix::fs::symlink(s.project.join("README.md"), s.project.join("linked.md"))
            .unwrap();
        s.call(
            &["node", "attach", "--external", "--source", "linked.md"],
            1,
        );
    }
    s.call(
        &["node", "attach", "--external", "--source", "../escape.md"],
        2,
    );
    s.call(
        &["node", "attach", "--external", "--source", ".env.json"],
        2,
    );
    s.file(".acf", "belongs to another tool");
    s.call(&["node", "init"], 3);
    assert_eq!(
        fs::read_to_string(s.project.join(".acf")).unwrap(),
        "belongs to another tool"
    );
    assert!(!s.dir.path().join("data").exists());
}

#[cfg(windows)]
#[test]
fn windows_shared_update_requires_exact_preview_and_revision() {
    let s = Sandbox::new();
    let node = s.apply(&["node", "init"]);
    s.apply(&["node", "attach"]);
    let original_body = "A longer original body that must be completely removed.";
    let doc = s.apply(&[
        "memory",
        "share-new",
        "--kind",
        "fact",
        "--title",
        "Quoted: \"UTC\"",
        "--keywords",
        "TimeZone",
        "--body",
        original_body,
    ]);
    let path = doc["path"].as_str().unwrap();
    let file = s.project.join(path);
    let original = fs::read_to_string(&file).unwrap();
    let body = "New body.\n\nFull replacement.";
    let args = [
        "memory",
        "share-update",
        "--path",
        path,
        "--expected",
        "1",
        "--body",
        body,
    ];
    let preview = s.call(&args, 0);
    let details = &preview["details"];
    assert_eq!(details["update"], path);
    assert_eq!(details["expected"], 1);
    assert_eq!(details["revision"], 2);
    assert_eq!(details["before"], original_body);
    assert_eq!(details["after"], body);
    assert_eq!(details["summary"], "New body. Full replacement.");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let mut apply = args.to_vec();
    apply.extend([
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ]);
    let mut altered = apply.clone();
    altered[7] = "Unreviewed replacement";
    assert_eq!(s.call(&altered, 3)["code"], "stale_preview");
    let body_at = original.rfind(original_body).unwrap();
    let edited = format!(
        "{}Manual change with the same revision.\n",
        &original[..body_at]
    );
    s.file(path, &edited);
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);

    let updated = s.apply(&args);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["id"], doc["id"]);
    assert_eq!(updated["path"], path);
    let written = fs::read_to_string(&file).unwrap();
    let (header, written_body) = written.split_once("\n---\n\n").unwrap();
    assert_eq!(written_body, format!("{body}\n"));
    assert!(
        header
            .lines()
            .any(|line| line == "summary: \"New body. Full replacement.\"")
    );
    let fixed_fields = |header: &str| {
        header
            .lines()
            .filter(|line| {
                !["updated_at: ", "revision: ", "summary: "]
                    .iter()
                    .any(|key| line.starts_with(key))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        fixed_fields(header),
        fixed_fields(original.split_once("\n---\n\n").unwrap().0)
    );
    assert_eq!(s.call(&apply, 3)["code"], "revision_conflict");
    assert_eq!(fs::read_to_string(&file).unwrap(), written);

    let check = |p: &str, code| {
        s.call(
            &[
                "memory",
                "share-update",
                "--path",
                p,
                "--expected",
                "2",
                "--body",
                "Replacement",
            ],
            code,
        )
    };
    assert_eq!(check("../escape.md", 2)["code"], "invalid_path");
    assert_eq!(check("README.md", 2)["code"], "invalid_path");
    assert_eq!(
        check(".acf/knowledge/facts/nested/note.md", 2)["code"],
        "invalid_path"
    );
    let plain = ".acf/knowledge/facts/plain.md";
    s.file(plain, "Ordinary Markdown");
    assert_eq!(check(plain, 1)["code"], "unsupported_note");
    for bad in [
        written.replace("status: candidate", "status: verified"),
        written.replace("sources: []", "extra: preserve me\nsources: []"),
    ] {
        s.file(path, &bad);
        assert_eq!(check(path, 1)["code"], "unsupported_note");
        assert_eq!(fs::read_to_string(&file).unwrap(), bad);
    }
    let foreign = written.replace(
        node["node"]["node_id"].as_str().unwrap(),
        "00000000-0000-0000-0000-000000000001",
    );
    s.file(path, &foreign);
    assert_eq!(check(path, 4)["code"], "not_granted");
    assert_eq!(fs::read_to_string(&file).unwrap(), foreign);
    s.file(path, &written);
    fs::hard_link(&file, s.project.join("alias.md")).unwrap();
    assert_eq!(check(path, 1)["code"], "source_unavailable");

    s.apply(&["node", "detach"]);
    assert_eq!(check(path, 1)["code"], "not_attached");
    let external = Sandbox::new();
    external.apply(&["node", "attach", "--external"]);
    assert_eq!(external.call(&args, 4)["code"], "not_granted");
    assert!(!external.project.join(".acf").exists());
}

#[cfg(windows)]
#[test]
fn windows_rejects_junctions_and_ambiguous_components() {
    let s = Sandbox::new();
    let outside = s.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("README.md"), "outside").unwrap();
    for (cwd, link, target) in [
        (s.project.as_path(), "linked", "..\\outside"),
        (s.dir.path(), "data", "outside"),
    ] {
        let out = Command::new("cmd.exe")
            .current_dir(cwd)
            .args(["/d", "/c", "mklink", "/J", link, target])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    // The storage junction is rejected even just querying the paths.
    assert_eq!(s.call(&["paths"], 1)["code"], "invalid_root");
    fs::remove_dir(s.dir.path().join("data")).unwrap();
    s.call(&["--project", "linked", "inspect"], 1);
    s.call(
        &[
            "node",
            "attach",
            "--external",
            "--source",
            "linked/README.md",
        ],
        1,
    );
    for path in [
        "NUL.md",
        "CoM¹.txt",
        "doc. /README.md",
        "doc./README.md",
        "README.md:more.txt",
        "bad?/README.md",
    ] {
        assert_eq!(
            s.call(&["node", "attach", "--external", "--source", path], 2)["code"],
            "invalid_path"
        );
    }
    assert!(!s.dir.path().join("data").exists());
}

#[cfg(windows)]
#[test]
fn windows_path_case_keeps_mount_identity_and_detects_overlap() {
    let s = Sandbox::new();
    s.file("README.md", "source");
    let mounted = s.apply(&["node", "attach", "--external", "--source", "readme.MD"]);
    let alternate = s.project.with_file_name("PROJECT");
    let alt = alternate.to_str().unwrap();
    let status = s.call(&["--project", alt, "status"], 0);
    assert_eq!(status["mount"]["scope"], mounted["mount"]["scope"]);
    assert_eq!(status["project"], s.call(&["status"], 0)["project"]);
    for (data, cache, args) in [
        (
            s.dir.path().join("data"),
            s.dir.path().join("DATA").join("cache"),
            &["paths"][..],
        ),
        (
            alternate.join("local-state"),
            s.dir.path().join("cache"),
            &["inspect"][..],
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_acf"))
            .current_dir(&s.project)
            .env("ACF_DATA_HOME", data)
            .env("ACF_CACHE_HOME", cache)
            .args(["--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["error"]["code"],
            "invalid_root"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_rejects_broad_storage_acls() {
    let s = Sandbox::new();
    s.apply(&["node", "attach", "--external"]);
    let assert_unsafe = || {
        assert_eq!(s.call(&["status"], 1)["code"], "unsafe_storage");
    };
    // Everyone SID, independent of the system display language.
    let grant = |path: &Path| {
        let out = Command::new("icacls.exe")
            .arg(path)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let data = s.dir.path().join("data");
    let journal = data.join("registry.sqlite-journal");
    fs::write(&journal, "unexpected journal").unwrap();
    grant(&journal);
    assert_unsafe();
    assert_eq!(fs::read_to_string(&journal).unwrap(), "unexpected journal");
    fs::remove_file(&journal).unwrap();
    grant(&data.join("registry.sqlite"));
    assert_unsafe();
    grant(&data);
    assert_unsafe();
}
