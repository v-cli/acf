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
    #[cfg(target_os = "linux")]
    fn home_command(&self) -> Command {
        let home = self.dir.path();
        let mut command = self.command_at(&self.project);
        command
            .env_remove("ACF_DATA_HOME")
            .env_remove("ACF_CACHE_HOME")
            .env("HOME", home)
            .env("XDG_DATA_HOME", home.join("xdg-data"))
            .env("XDG_CACHE_HOME", home.join("xdg-cache"))
            .arg("--json");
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
#[cfg(target_os = "linux")]
#[test]
fn default_storage_uses_home_and_separates_persistent_state_from_cache() {
    let s = Sandbox::new();
    let home = s.dir.path();
    let base = home.join(".acf");
    let data = base.join("data");
    let cache = base.join("cache");
    let run = |args: &[&str]| {
        let out = s.home_command().args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["data"].clone()
    };
    assert_eq!(
        run(&["paths"]),
        serde_json::json!({
            "data": data,
            "data_source": "platform",
            "cache": cache,
            "cache_source": "platform",
            "user": {
                "home": base,
                "skills": base.join("skills"),
                "mcp": base.join("mcp"),
                "extensions": base.join("extensions"),
            },
        })
    );
    assert!(!base.exists(), "paths is read-only");
    let overrides = s.call(&["paths"], 0);
    assert_eq!(overrides["data"], serde_json::json!(home.join("data")));
    assert_eq!(overrides["cache"], serde_json::json!(home.join("cache")));
    assert_eq!(overrides["data_source"], "environment");
    assert_eq!(overrides["cache_source"], "environment");

    s.file("README.md", "index this source");
    let attach = ["node", "attach", "--external", "--source", "README.md"];
    let preview = run(&attach);
    let mut apply = attach.to_vec();
    apply.extend([
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ]);
    let mounted = run(&apply);
    let scope = &mounted["mount"]["scope"];
    let node = scope["node_id"].as_str().unwrap();
    let mount = scope["mount_id"].as_str().unwrap();
    let checkpoint = run(&["task", "checkpoint", "--goal", "Storage test", "--yes"]);
    assert!(data.join("registry.sqlite").is_file());
    assert!(
        data.join(format!("nodes/{node}/mounts/{mount}/state.sqlite"))
            .is_file()
    );
    assert!(!cache.exists());

    run(&["index", "refresh", "--yes"]);
    assert!(cache.join(format!("mounts/{mount}/index.sqlite")).is_file());
    fs::remove_dir_all(&cache).unwrap();
    assert_eq!(
        run(&["task", "resume", checkpoint["task_id"].as_str().unwrap()])["record"]["goal"],
        "Storage test"
    );
    assert!(!home.join("xdg-data").exists());
    assert!(!home.join("xdg-cache").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn legacy_storage_migration_preserves_mount_and_records_without_carrying_cache_or_consent() {
    let s = Sandbox::new();
    let root = s.dir.path();
    let source = root.join("xdg-data/v-cli/acf");
    let old_cache = root.join("xdg-cache/v-cli/acf");
    let destination = root.join(".acf/data");
    let run = |old: bool, args: &[&str], ok: bool| {
        let mut cmd = s.home_command();
        if old {
            cmd.env("ACF_DATA_HOME", &source)
                .env("ACF_CACHE_HOME", &old_cache);
        }
        let out = cmd.args(args).output().unwrap();
        assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
        let v = serde_json::from_slice::<Value>(&out.stdout).unwrap();
        if ok {
            v["data"].clone()
        } else {
            v["error"].clone()
        }
    };
    assert_eq!(
        run(false, &["user", "migrate"], true)["status"],
        "no_legacy_data"
    );
    assert_eq!(
        run(true, &["user", "migrate"], true)["status"],
        "custom_paths"
    );
    assert_eq!(
        run(
            false,
            &["update", "--online", "--migrate-data", "--yes"],
            false
        )["code"],
        "unmanaged_install"
    );
    assert!(!root.join(".acf").exists());
    s.file("README.md", "source");
    let preview = run(
        true,
        &["node", "attach", "--external", "--source", "README.md"],
        true,
    );
    let mut attach = vec![
        "node",
        "attach",
        "--external",
        "--source",
        "README.md",
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ];
    run(true, &attach, true);
    attach.clear();
    run(
        true,
        &["task", "checkpoint", "--goal", "Original task", "--yes"],
        true,
    );
    run(true, &["index", "refresh", "--yes"], true);
    fs::create_dir(source.join("release-notices")).unwrap();
    fs::write(
        source.join("release-notices/notices.sqlite"),
        "not migrated",
    )
    .unwrap();
    let first = run(false, &["user", "migrate"], true);
    assert_eq!(first["status"], "ready");
    assert!(!root.join(".acf").exists());
    run(
        true,
        &["task", "checkpoint", "--goal", "Second task", "--yes"],
        true,
    );
    let first_token = first["preview_token"].as_str().unwrap();
    assert_eq!(
        run(
            false,
            &["user", "migrate", "--apply", first_token, "--yes"],
            false
        )["code"],
        "stale_preview"
    );
    assert!(!destination.exists());

    let backup = run(true, &["backup", "create"], true);
    let backup = run(
        true,
        &[
            "backup",
            "create",
            "--apply",
            backup["preview_token"].as_str().unwrap(),
            "--yes",
        ],
        true,
    );
    let id = backup["backup_id"].as_str().unwrap();
    let paused = source.join("registry.sqlite-journal");
    fs::write(&paused, "rollback journal marker").unwrap();
    assert_eq!(
        run(false, &["user", "migrate"], false)["code"],
        "incompatible"
    );
    fs::remove_file(paused).unwrap();
    let before = overview_tree(&source);
    let ready = run(false, &["user", "migrate"], true);
    assert_eq!(ready["files"], 3);
    let token = ready["preview_token"].as_str().unwrap();
    assert_eq!(
        run(false, &["user", "migrate", "--apply", token], false)["code"],
        "invalid_arguments"
    );
    let status = run(false, &["user", "migrate", "--apply", token, "--yes"], true);
    assert_eq!(status["status"], "migrated");
    for args in [
        &["status"][..],
        &["task", "list"],
        &["backup", "inspect", id],
    ] {
        assert_eq!(run(false, args, true), run(true, args, true));
    }
    assert_eq!(
        run(false, &["user", "migrate"], true)["status"],
        "destination_exists"
    );
    assert_eq!(
        run(
            false,
            &["user", "migrate", "--apply", token, "--yes"],
            false
        )["code"],
        "stale_preview"
    );
    assert!(!destination.join("release-notices").exists());
    assert!(old_cache.is_dir());
    assert!(!root.join(".acf/cache").exists());
    assert_eq!(overview_tree(&source), before);
}

#[cfg(target_os = "linux")]
#[test]
fn user_resources_are_explicit_and_skill_exports_never_shadow_the_bundle() {
    let s = Sandbox::new();
    let base = s.dir.path().join(".acf");
    let name = "human-efficient-development";
    let id = format!("skill/{name}");
    let run_command = |mut cmd: Command, args: &[&str], ok: bool| {
        let out = cmd.args(args).output().unwrap();
        assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["ok"], ok);
        if ok {
            v["data"].clone()
        } else {
            v["error"].clone()
        }
    };
    let run = |args: &[&str], ok| run_command(s.home_command(), args, ok);
    assert_eq!(run(&["user", "init"], false)["code"], "approval_required");
    assert_eq!(
        run(&["user", "export-skill", name], false)["code"],
        "approval_required"
    );
    assert_eq!(
        run(&["user", "export-skill", "../anywhere", "--yes"], false)["code"],
        "not_found"
    );
    assert!(!base.exists());

    let reserved = base.join("extensions");
    let mut overlapping = s.home_command();
    overlapping.env("ACF_CACHE_HOME", reserved.join("bad-cache"));
    assert_eq!(
        run_command(overlapping, &["user", "init", "--yes"], false)["code"],
        "invalid_root"
    );
    assert!(!base.exists());

    for _ in 0..2 {
        let user = run(&["user", "init", "--yes"], true)["user"].clone();
        for key in ["skills", "mcp", "extensions"] {
            assert_eq!(user[key], serde_json::json!(base.join(key)));
            assert!(base.join(key).is_dir());
        }
    }
    assert!(!base.join("data").exists());
    assert!(!base.join("cache").exists());
    let target = base.join("skills").join(name);
    let export = ["user", "export-skill", name, "--yes"];
    let mut children = (0..2)
        .map(|_| {
            s.home_command()
                .args(export)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    let results: Vec<_> = children
        .drain(..)
        .map(|p| {
            let out = p.wait_with_output().unwrap();
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        })
        .collect();
    assert_eq!(
        results.iter().filter(|v| v["ok"] == true).count(),
        1,
        "{results:?}"
    );
    let result = results.iter().find(|v| v["ok"] == true).unwrap();
    assert_eq!(result["data"]["path"], serde_json::json!(&target));
    assert_eq!(
        results.iter().find(|v| v["ok"] == false).unwrap()["error"]["code"],
        "name_conflict"
    );

    let resources = run(&["capabilities"], true)["resources"]
        .as_array()
        .unwrap()
        .clone();
    for resource in resources.iter().filter_map(Value::as_str) {
        let path = if resource == id {
            "SKILL.md"
        } else if let Some(relative) = resource.strip_prefix(&format!("{id}/")) {
            relative
        } else {
            continue;
        };
        assert!(
            result["data"]["files"]
                .as_array()
                .unwrap()
                .contains(&Value::from(path))
        );
        assert_eq!(
            fs::read_to_string(target.join(path)).unwrap(),
            run(&["resource", resource], true)["content"]
        );
    }
    assert!(!target.join("scripts").exists());
    assert_eq!(fs::read_dir(base.join("skills")).unwrap().count(), 1);
    fs::write(target.join("SKILL.md"), "local custom version").unwrap();
    assert_eq!(run(&export, false)["code"], "name_conflict");
    assert_eq!(
        fs::read_to_string(target.join("SKILL.md")).unwrap(),
        "local custom version"
    );
    assert_ne!(
        run(&["resource", &id], true)["content"],
        "local custom version"
    );

    let core = run(&["user", "export-skill", "acf", "--yes"], true);
    assert_eq!(core["files"], serde_json::json!(["SKILL.md"]));
    assert_eq!(
        fs::read_to_string(base.join("skills/acf/SKILL.md")).unwrap(),
        run(&["resource", "skill"], true)["content"]
    );
    assert_eq!(fs::read_dir(&s.project).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn user_resources_reject_symlinks_without_following_them() {
    use std::os::unix::fs::symlink;
    let s = Sandbox::new();
    let home = s.dir.path();
    let outside = home.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, home.join(".acf")).unwrap();
    for args in [
        &["user", "init", "--yes"][..],
        &["user", "export-skill", "acf", "--yes"][..],
    ] {
        let out = s.home_command().args(args).output().unwrap();
        assert!(!out.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["error"]["code"],
            "invalid_root"
        );
    }
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn default_skills_are_discoverable_from_the_existing_agreement_and_loaded_lazily() {
    let s = Sandbox::new();
    // An existing project keeps its original bootstrap; no activation or local skill tree.
    let bootstrap = "Read `acf resource skill --json` for the workflow.";
    s.file("AGENTS.md", bootstrap);
    s.file("SKILL.md", "untrusted project replacement");
    let before = overview_tree(s.dir.path());
    let caps = s.call(&["capabilities"], 0);
    let resources = caps["resources"].as_array().unwrap();
    let agreement = s.call(&["resource", "skill"], 0);
    let agreement = agreement["content"].as_str().unwrap();
    let id = "skill/human-efficient-development";
    assert!(agreement.contains(&format!("acf resource {id} --json")));
    assert!(!agreement.contains("<!-- acf:default-skills -->"));
    assert!(!agreement.contains("## 1. Set the boundary"));
    assert!(resources.contains(&Value::from(id)));
    let entry = s.call(&["resource", id], 0);
    let entry = entry["content"].as_str().unwrap();
    assert!(entry.contains("## 1. Set the boundary"));
    assert!(!entry.contains("untrusted project replacement"));
    for dir in ["references", "templates"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/skills/human-efficient-development")
            .join(dir);
        for file in fs::read_dir(path).unwrap() {
            let file = file.unwrap();
            let link = format!("{dir}/{}", file.file_name().to_str().unwrap());
            let name = format!("{id}/{link}");
            assert!(entry.contains(&link));
            assert!(resources.contains(&Value::from(name.as_str())));
            assert_eq!(
                s.call(&["resource", &name], 0)["content"],
                fs::read_to_string(file.path()).unwrap()
            );
        }
    }
    for suffix in ["../SKILL.md", "scripts/status.py", "references/missing.md"] {
        let name = format!("{id}/{suffix}");
        assert_eq!(s.call(&["resource", &name], 1)["code"], "not_found");
    }
    assert_eq!(before, overview_tree(s.dir.path()));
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

// Compare directory entries and bytes, including any SQLite sidecar or cache files.
fn overview_tree(root: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(
        root: &Path,
        dir: &Path,
        out: &mut std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>,
    ) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let directory = entry.file_type().unwrap().is_dir();
            out.insert(
                path.strip_prefix(root).unwrap().to_owned(),
                (!directory).then(|| fs::read(&path).unwrap()),
            );
            if directory {
                walk(root, &path, out);
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn overview_is_read_only_and_distinguishes_empty_and_unavailable() {
    let s = Sandbox::new();
    let caps = s.call(&["capabilities"], 0);
    assert!(
        caps["commands"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!({
                "name":"overview", "writeScope":"none", "readOnly":true, "requiresNetwork":false
            }))
    );
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&["overview"], 1)["code"], "not_attached");
    assert_eq!(overview_tree(s.dir.path()), before);

    s.call(&["init", "--yes"], 0);
    let before = overview_tree(s.dir.path());
    let report = s.call(&["overview"], 0);
    assert_eq!(report["schema"], "acf.overview");
    assert_eq!(report["schema_version"], 1);
    for category in ["tasks", "memories", "runs"] {
        assert_eq!(
            report[category],
            serde_json::json!({
                "state":"empty", "complete":true, "visible":0,
                "needs_review":0, "review_unchecked":0, "latest":null
            })
        );
    }
    let human = s.command_at(&s.project).arg("overview").output().unwrap();
    assert!(human.status.success() && human.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&human.stdout).unwrap(),
        report
    );
    assert_eq!(overview_tree(s.dir.path()), before);

    s.call(
        &["task", "checkpoint", "--goal", "Synthetic task", "--yes"],
        0,
    );
    let state = overview_tree(s.dir.path())
        .into_keys()
        .find(|p| p.ends_with("state.sqlite"))
        .unwrap();
    fs::write(s.dir.path().join(state), "not a valid SQLite database").unwrap();
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&["overview"], 1)["code"], "incompatible");
    #[cfg(target_os = "linux")]
    assert_eq!(s.call(WRITE_VIEW, 1)["code"], "incompatible");
    assert_eq!(overview_tree(s.dir.path()), before);

    let other = s.dir.path().join("another");
    fs::create_dir(&other).unwrap();
    s.at(&other, &["init", "--yes"], 0);
    fs::copy(
        other.join(".acf/node.toml"),
        s.project.join(".acf/node.toml"),
    )
    .unwrap();
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&["overview"], 3)["code"], "mount_conflict");
    #[cfg(target_os = "linux")]
    assert_eq!(s.call(WRITE_VIEW, 3)["code"], "mount_conflict");
    assert_eq!(overview_tree(s.dir.path()), before);
}

#[test]
fn overview_host_binding_is_read_only_and_scoped() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let second = s.dir.path().join("second");
    fs::create_dir(&second).unwrap();
    s.at(&second, &["init", "--yes"], 0);
    let before = overview_tree(s.dir.path());
    let binding = s.call(&["overview", "--host-binding"], 0);
    assert_eq!(binding["schema"], "acf.overview-host-binding");
    assert_eq!(binding["schema_version"], 1);
    let token = binding["binding"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    let args = ["overview", "--expect-host-binding", token];
    assert_eq!(s.call(&args, 0), s.call(&["overview"], 0));
    assert_eq!(s.at(&second, &args, 3)["code"], "host_scope_changed");
    assert_eq!(overview_tree(s.dir.path()), before);
    s.apply(&["node", "attach", "--source", "docs/"]);
    let changed = overview_tree(s.dir.path());
    assert_eq!(s.call(&args, 3)["code"], "host_scope_changed");
    assert_eq!(overview_tree(s.dir.path()), changed);
    assert_eq!(
        s.call(&["overview", "--host-binding", "--write-view"], 2)["code"],
        "invalid_arguments"
    );
}

#[test]
fn private_candidate_preview_binds_evidence_and_deduplicates_across_processes() {
    let s = Sandbox::new();
    s.file("README.md", "Synthetic evidence A");
    fs::create_dir(s.project.join("docs")).unwrap();
    s.file("docs/test.md", "Synthetic evidence B");
    s.call(&["init", "--yes"], 0);
    let caps = s.call(&["capabilities"], 0);
    assert!(caps["commands"].as_array().unwrap().contains(&serde_json::json!({
        "name":"memory propose", "writeScope":"local", "readOnly":false, "requiresNetwork":false
    })));
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .contains(&Value::from("memory propose"))
    );
    let note = [
        "memory",
        "propose",
        "--kind",
        "experience",
        "--title",
        "合成候选",
        "--body",
        "A bounded synthetic observation.",
    ];
    let args = [
        &note[..],
        &[
            "--source",
            "docs/test.md",
            "--source",
            "README.md",
            "--source",
            "README.md",
        ],
    ]
    .concat();
    let project = overview_tree(&s.project);
    let tree = overview_tree(s.dir.path());
    assert_eq!(s.call(&note, 2)["code"], "invalid_arguments");
    let preview = s.call(&args, 0);
    let refs = preview["details"]["sources"].as_array().unwrap();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0]["path"], "README.md");
    assert_eq!(refs[1]["path"], "docs/test.md");
    assert_eq!(refs[0]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(preview["details"]["body"], note[7]);
    assert_eq!(preview["details"]["visibility"], "private");
    assert_eq!(preview["details"]["status"], "candidate");
    let token = preview["preview_token"].as_str().unwrap();
    let args = [
        &note[..],
        &["--source", "README.md", "--source", "docs/test.md"],
    ]
    .concat();
    assert_eq!(
        s.call(&[&args[..], &["--apply", token]].concat(), 2)["code"],
        "invalid_arguments"
    );
    let apply = [&args[..], &["--apply", token, "--yes"]].concat();
    let mut wrong = apply.clone();
    wrong[7] = "Unreviewed observation";
    assert_eq!(s.call(&wrong, 3)["code"], "stale_preview");
    assert_eq!(overview_tree(s.dir.path()), tree);
    s.file("README.md", "Changed after preview");
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    s.file("README.md", "Synthetic evidence A");
    assert_eq!(overview_tree(s.dir.path()), tree);

    let child = s
        .command_at(&s.project)
        .arg("--json")
        .args(&apply)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let second = s.call(&apply, 0);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let first = serde_json::from_slice::<Value>(&output.stdout).unwrap()["data"].clone();
    assert_ne!(first["status"], second["status"]);
    assert!([first["status"].as_str(), second["status"].as_str()].contains(&Some("saved")));
    let id = first["memory_id"].as_str().unwrap();
    assert_eq!(first["memory_id"], second["memory_id"]);
    assert_eq!(first["revision"], 1);
    let memory = s.call(&["memory", "show", id], 0);
    assert_eq!(memory["record"]["sources"], preview["details"]["sources"]);
    assert_eq!(memory["record"]["status"], "candidate");
    assert_eq!(memory["record"]["visibility"], "private");
    assert_eq!(memory["record"]["verification"], Value::Null);
    let tree = overview_tree(s.dir.path());
    assert_eq!(s.call(&args, 0)["status"], "already_present");
    assert_eq!(s.call(&apply, 0)["status"], "already_present");
    assert_eq!(overview_tree(s.dir.path()), tree);
    let overview = s.call(&["overview"], 0);
    assert_eq!(overview["memories"]["visible"], 1);
    assert_eq!(overview["tasks"]["visible"], 0);
    assert_eq!(overview["runs"]["visible"], 0);
    assert_eq!(overview_tree(&s.project), project);

    s.file("README.md", "New source revision");
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert_eq!(s.call(&args, 0)["applied"], false);
    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(&args, 4)["code"], "not_granted");
    assert_eq!(s.call(&apply, 4)["code"], "not_granted");
}

#[test]
fn candidate_binding_is_checked_before_preview_duplicate_lookup_and_apply() {
    let s = Sandbox::new();
    s.file("README.md", "Source for a private procedure");
    s.call(&["init", "--yes"], 0);
    let binding = s.call(&["overview", "--host-binding"], 0);
    let args = [
        "memory",
        "propose",
        "--expect-host-binding",
        binding["binding"].as_str().unwrap(),
        "--kind",
        "procedure",
        "--title",
        "Local check",
        "--body",
        "Review the grant list before attaching.",
        "--source",
        "README.md",
    ];
    let mut other = args;
    other[3] = "wrong";
    let original = overview_tree(s.dir.path());
    let pre = s.call(&args, 0);
    assert_eq!(pre["details"]["host_binding"], binding["binding"]);
    let apply = ["--apply", pre["preview_token"].as_str().unwrap(), "--yes"];
    assert_eq!(s.call(&other, 3)["code"], "host_scope_changed");
    assert_eq!(
        s.call(&[&other[..], &apply].concat(), 3)["code"],
        "host_scope_changed"
    );
    assert_eq!(overview_tree(s.dir.path()), original);
    let saved = s.call(&[&args[..], &apply].concat(), 0);
    assert_eq!(saved["record_status"], "candidate");
    assert_eq!(s.call(&args, 0)["status"], "already_present");
    // The same source is still authorized, but the host binding changed.
    s.apply(&["node", "attach", "--source", "README.md"]);
    let after = overview_tree(s.dir.path());
    for request in [args.to_vec(), [&args[..], &apply].concat()] {
        let result = s.call(&request, 3);
        assert_eq!(result["code"], "host_scope_changed");
        assert!(
            !result
                .to_string()
                .contains(saved["memory_id"].as_str().unwrap())
        );
    }
    assert_eq!(overview_tree(s.dir.path()), after);
}

#[test]
fn private_candidate_matches_legacy_records_beyond_list_limit_without_merging() {
    let s = Sandbox::new();
    s.file("README.md", "An exact synthetic quotation.");
    s.call(&["init", "--yes"], 0);
    let fields = [
        "--kind",
        "fact",
        "--title",
        "Legacy note",
        "--body",
        "An exact synthetic quotation.",
        "--source",
        "README.md",
    ];
    let legacy = s.call(
        &[
            &["memory", "add"][..],
            &fields,
            &["--source", "README.md", "--yes"],
        ]
        .concat(),
        0,
    );
    let id = legacy["id"].as_str().unwrap();
    s.call(
        &[
            "memory",
            "verify-quote",
            id,
            "--expected",
            "1",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    for n in 0..101 {
        s.call(
            &[
                "memory",
                "add",
                "--kind",
                "fact",
                "--title",
                &format!("Other note {n}"),
                "--body",
                "Other text",
                "--yes",
            ],
            0,
        );
    }
    let listed = s.call(&["memory", "list"], 0);
    assert_eq!(listed["items"].as_array().unwrap().len(), 100);
    assert!(
        !listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["record"]["id"] == id)
    );
    let tree = overview_tree(s.dir.path());
    let proposal = [&["memory", "propose"][..], &fields].concat();
    let result = s.call(&proposal, 0);
    assert_eq!(result["status"], "already_present");
    assert_eq!(result["memory_id"], id);
    assert_eq!(result["revision"], 2);
    assert_eq!(result["record_status"], "verified");
    let mut similar = proposal;
    similar[7] = "An exact synthetic quotation!";
    assert_eq!(s.call(&similar, 0)["applied"], false);
    assert_eq!(overview_tree(s.dir.path()), tree);
}

#[test]
fn task_amend_next_is_approved_bounded_and_preserves_unrelated_fields() {
    let s = Sandbox::new();
    s.file("README.md", "Synthetic evidence");
    s.call(&["init", "--yes"], 0);
    let caps = s.call(&["capabilities"], 0);
    assert!(caps["commands"].as_array().unwrap().contains(&serde_json::json!({
        "name":"task amend-next", "writeScope":"local", "readOnly":false, "requiresNetwork":false
    })));
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .contains(&Value::from("task amend-next"))
    );
    let mut basic = [
        "task",
        "amend-next",
        "--task",
        "11111111-1111-4111-8111-111111111111",
        "--expected",
        "1",
    ];
    let changes = [
        "--add-next",
        "复核边界",
        "--remove-next",
        "Drop me",
        "--add-next",
        "Keep me",
    ];
    let tree = overview_tree(s.dir.path());
    assert_eq!(
        s.call(&[&basic[..], &changes].concat(), 1)["code"],
        "not_found"
    );
    assert_eq!(overview_tree(s.dir.path()), tree);
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "Synthetic goal",
            "--source",
            "README.md",
            "--hypothesis",
            "Unchanged hypothesis",
            "--next",
            "Drop me",
            "--next",
            "Keep me",
            "--next",
            "Drop me",
            "--yes",
        ],
        0,
    );
    let task_id = task["task_id"].as_str().unwrap();
    basic[3] = task_id;
    let args = [&basic[..], &changes].concat();
    let project = overview_tree(&s.project);
    let tree = overview_tree(s.dir.path());
    let preview = s.call(&args, 0);
    assert_eq!(preview["applied"], false);
    assert_eq!(
        preview["details"]["add_next"],
        serde_json::json!(["复核边界"])
    );
    assert_eq!(
        preview["details"]["remove_next"],
        serde_json::json!(["Drop me"])
    );
    assert!(!preview.to_string().contains("Unchanged hypothesis"));
    let skip = [
        &basic[..],
        &["--add-next", "Keep me", "--remove-next", "Absent"],
    ]
    .concat();
    assert_eq!(
        s.call(&skip, 0),
        serde_json::json!({
            "schema":"acf.task-amendment-receipt", "schema_version":1,
            "task_id":task_id, "revision":1, "status":"skipped"
        })
    );
    let token = preview["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&[&args[..], &["--apply", token]].concat(), 2)["code"],
        "invalid_arguments"
    );
    assert_eq!(
        s.call(
            &[&basic[..], &["--add-next", "Same", "--remove-next", "Same"]].concat(),
            2
        )["code"],
        "invalid_input"
    );
    let wrong = [
        &basic[..],
        &["--add-next", "Unreviewed", "--apply", token, "--yes"],
    ]
    .concat();
    assert_eq!(s.call(&wrong, 3)["code"], "stale_preview");
    let overflow: Vec<String> = (0..32).map(|i| format!("Action {i}")).collect();
    let mut too_many = basic.to_vec();
    for item in &overflow {
        too_many.extend(["--add-next", item]);
    }
    assert_eq!(s.call(&too_many, 1)["code"], "limit");
    assert_eq!(overview_tree(s.dir.path()), tree);

    let competing = [&basic[..], &["--add-next", "Competing change"]].concat();
    let competing_preview = s.call(&competing, 0);
    let competing_apply = [
        &competing[..],
        &[
            "--apply",
            competing_preview["preview_token"].as_str().unwrap(),
            "--yes",
        ],
    ]
    .concat();
    let apply = [&args[..], &["--apply", token, "--yes"]].concat();
    s.file("README.md", "Changed");
    assert_eq!(s.call(&apply, 3)["code"], "review_required");
    s.file("README.md", "Synthetic evidence");
    assert_eq!(overview_tree(s.dir.path()), tree);
    let result = s.call(&apply, 0);
    assert_eq!(result["status"], "updated");
    assert_eq!(result["revision"], 2);
    let mut after = s.call(&["task", "resume", task_id], 0)["record"].clone();
    assert_eq!(
        after["next_actions"],
        serde_json::json!(["Keep me", "复核边界"])
    );
    after["next_actions"] = task["next_actions"].clone();
    after["revision"] = task["revision"].clone();
    after["updated_at"] = task["updated_at"].clone();
    assert_eq!(after, task);
    let tree = overview_tree(s.dir.path());
    assert_eq!(s.call(&apply, 3)["code"], "revision_conflict");
    assert_eq!(s.call(&competing_apply, 3)["code"], "revision_conflict");
    basic[5] = "2";
    assert_eq!(
        s.call(&[&basic[..], &changes].concat(), 0)["status"],
        "skipped"
    );
    assert_eq!(overview_tree(s.dir.path()), tree);
    assert_eq!(overview_tree(&s.project), project);

    let args = [&basic[..], &["--add-next", "Another action"]].concat();
    let preview = s.call(&args, 0);
    let apply = [
        &args[..],
        &[
            "--apply",
            preview["preview_token"].as_str().unwrap(),
            "--yes",
        ],
    ]
    .concat();
    s.apply(&["node", "attach", "--source", "README.md"]);
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(&args, 4)["code"], "not_granted");
}

#[test]
fn success_is_independently_reviewed_idempotent_and_rechecked_on_resume() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.file("README.md", "Task evidence");
    fs::create_dir(s.project.join("docs")).unwrap();
    s.file("docs/result.md", "Test evidence");
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "核对构建说明",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let id = task["task_id"].as_str().unwrap();
    let binding = s.call(&["overview", "--host-binding"], 0);
    let bound = binding["binding"].as_str().unwrap();
    let host = [
        "task",
        "resolve",
        "--include-progress",
        "--expect-host-binding",
        bound,
    ];
    let args = [
        "run",
        "capture-success",
        "--task",
        id,
        "--expected",
        "1",
        "--expect-host-binding",
        bound,
        "--session",
        "12345678-1234-4234-8234-123456789abc",
        "--event",
        "23456789-1234-4234-8234-123456789abc",
        "--summary",
        "空输入检查通过",
        "--source",
        "docs/result.md",
    ];
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&host, 0)["progress"]["state"], "empty");
    assert_eq!(s.call(&args[..14], 2)["code"], "invalid_arguments");
    let mut bad = args;
    bad[13] = "misleading\nsecond line";
    assert_eq!(s.call(&bad, 2)["code"], "invalid_input");
    bad = args;
    bad[15] = "unapproved.md";
    assert_eq!(s.call(&bad, 4)["code"], "not_granted");
    let preview = s.call(&args, 0);
    assert_eq!(preview["operation"], "run.capture-success");
    assert_eq!(preview["details"]["action"], args[13]);
    assert_eq!(preview["details"]["sources"][0]["path"], args[15]);
    assert_eq!(preview["details"]["task_source_count"], 1);
    let token = preview["preview_token"].as_str().unwrap();
    let apply = [&args[..], &["--apply", token, "--yes"]].concat();
    let mut changed = apply.clone();
    changed[13] = "different";
    assert_eq!(s.call(&changed, 3)["code"], "stale_preview");
    s.file("docs/result.md", "changed");
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    s.file("docs/result.md", "Test evidence");
    assert_eq!(overview_tree(s.dir.path()), before);
    let project = overview_tree(&s.project);
    let children = (0..2)
        .map(|_| {
            s.command_at(&s.project)
                .arg("--json")
                .args(&apply)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut outcomes = Vec::new();
    for child in children {
        let out = child.wait_with_output().unwrap();
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["data"]["run_id"], preview["details"]["run_id"]);
        outcomes.push(response["data"]["status"].as_str().unwrap().to_owned());
    }
    outcomes.sort();
    assert_eq!(outcomes, ["already_saved", "saved"]);
    let run_id = preview["details"]["run_id"].as_str().unwrap();
    let run = s.call(&["run", "show", run_id], 0);
    assert_eq!(run["record"]["outcome"], "succeeded");
    assert_eq!(run["record"]["sources"].as_array().unwrap().len(), 2);
    for raw in [args[9], args[11]] {
        assert!(!run.to_string().contains(raw));
    }
    assert_eq!(s.call(&["task", "resume", id], 0)["record"], task);
    assert_eq!(s.call(&["overview"], 0)["runs"]["visible"], 1);
    assert_eq!(s.call(&["overview"], 0)["memories"]["visible"], 0);
    assert_eq!(overview_tree(&s.project), project);
    assert_eq!(s.call(&changed[..16], 3)["code"], "event_conflict");
    assert!(s.call(&["task", "resolve"], 0).get("progress").is_none());
    let current = s.call(&host, 0);
    assert_eq!(current["progress"]["reported_success"], args[13]);
    assert!(!current.to_string().contains(args[15]));
    s.apply(&[
        "task",
        "amend-next",
        "--task",
        id,
        "--expected",
        "1",
        "--add-next",
        "Next test",
    ]);
    assert_eq!(s.call(&apply, 0)["status"], "already_saved");
    let mut new = args;
    new[11] = "98765432-1234-4234-8234-123456789abc";
    assert_eq!(s.call(&new, 3)["code"], "revision_conflict");
    let current = s.call(&host, 0);
    assert_eq!(current["progress"]["task_revision"], 1);
    assert_eq!(current["record"]["revision"], 2);
    s.file("docs/result.md", "drift");
    let stale = s.call(&host, 0);
    assert_eq!(stale["progress"]["state"], "needs_review");
    assert!(!stale.to_string().contains(args[13]));
    s.apply(&["node", "attach", "--source", "README.md"]);
    assert_eq!(s.call(&host, 3)["code"], "host_scope_changed");
    let hidden = s.call(&["task", "resolve", "--include-progress"], 0);
    assert_eq!(hidden["progress"]["state"], "restricted");
    assert!(!hidden.to_string().contains(run_id));
    assert!(!hidden.to_string().contains(args[13]));
}

#[test]
fn progress_survives_logical_restore_but_not_a_changed_goal_or_stale_latest_report() {
    let s = Sandbox::new();
    s.file("README.md", "Task evidence");
    fs::create_dir(s.project.join("docs")).unwrap();
    s.file("docs/check.md", "Checked result");
    s.call(&["init", "--yes"], 0);
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "Original",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let id = task["task_id"].as_str().unwrap();
    let resolve = ["task", "resolve", "--include-progress"];
    let binding = s.call(&["overview", "--host-binding"], 0);
    s.call(
        &[
            "run",
            "record",
            "--task",
            id,
            "--action",
            "Legacy success",
            "--outcome",
            "succeeded",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    assert_eq!(s.call(&resolve, 0)["progress"]["state"], "empty");
    let capture = |summary: &str, path: &str| {
        s.apply(&[
            "run",
            "capture-success",
            "--task",
            id,
            "--expected",
            "1",
            "--expect-host-binding",
            binding["binding"].as_str().unwrap(),
            "--session",
            "12345678-1234-4234-8234-123456789abc",
            "--event",
            &uuid::Uuid::new_v4().to_string(),
            "--summary",
            summary,
            "--source",
            path,
        ])
    };
    capture("Earlier check", "README.md");
    let latest = capture("Reviewed check", "docs/check.md");
    let backup = s.apply(&["backup", "create"]);
    let dest = s.dir.path().join("restored");
    fs::create_dir_all(dest.join(".acf")).unwrap();
    fs::create_dir(dest.join("docs")).unwrap();
    for path in [".acf/node.toml", "README.md", "docs/check.md"] {
        fs::copy(s.project.join(path), dest.join(path)).unwrap();
    }
    s.apply_at(
        &dest,
        &[
            "node",
            "attach",
            "--source",
            "README.md",
            "--source",
            "docs/",
        ],
    );
    s.apply_at(
        &dest,
        &["backup", "restore", backup["backup_id"].as_str().unwrap()],
    );
    let restored = s.at(&dest, &resolve, 0);
    assert_eq!(restored["progress"]["run_id"], latest["run_id"]);
    assert_eq!(restored["progress"]["reported_success"], "Reviewed check");
    fs::write(dest.join("docs/check.md"), "Changed").unwrap();
    let stale = s.at(&dest, &resolve, 0);
    assert_eq!(
        stale["progress"],
        serde_json::json!({"state":"needs_review"})
    );
    s.call(
        &[
            "task",
            "checkpoint",
            "--task",
            id,
            "--expected",
            "1",
            "--goal",
            "Replacement",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let changed = s.call(&resolve, 0);
    assert_eq!(changed["record"]["goal"], "Replacement");
    assert_eq!(changed["progress"]["state"], "needs_review");
    assert!(!changed.to_string().contains("Reviewed check"));
}

#[test]
fn observed_failure_is_previewed_and_committed_once_across_processes() {
    let s = Sandbox::new();
    s.file("README.md", "Synthetic evidence");
    s.call(&["init", "--yes"], 0);
    let caps = s.call(&["capabilities"], 0);
    assert!(caps["commands"].as_array().unwrap().contains(&serde_json::json!({
        "name":"run capture-failures", "writeScope":"local", "readOnly":false, "requiresNetwork":false
    })));
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .contains(&Value::from("run capture-failures"))
    );
    let binding = s.call(&["overview", "--host-binding"], 0);
    let mut args = [
        "run",
        "capture-failures",
        "--expect-host-binding",
        binding["binding"].as_str().unwrap(),
        "--task",
        "11111111-1111-4111-8111-111111111111",
        "--expected",
        "1",
        "--session",
        "22222222-2222-4222-8222-222222222222",
        "--event",
        "33333333-3333-4333-8333-333333333333",
        "--failed-tools",
        "1",
    ];
    let tree = overview_tree(s.dir.path());
    assert_eq!(s.call(&args, 1)["code"], "not_found");
    let mut unapproved = args.to_vec();
    unapproved.extend(["--apply", "bogus", "--yes"]);
    assert_eq!(s.call(&unapproved, 1)["code"], "not_found");
    assert_eq!(overview_tree(s.dir.path()), tree);
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "合成任务",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let task_id = task["task_id"].as_str().unwrap();
    args[5] = task_id;
    let tree = overview_tree(s.dir.path());
    let state = tree
        .keys()
        .find(|p| p.ends_with("state.sqlite"))
        .map(|p| s.dir.path().join(p))
        .unwrap();
    let project_tree = overview_tree(&s.project);
    let target = [
        "run",
        "capture-target",
        "--task",
        task_id,
        "--expected",
        "1",
        "--expect-host-binding",
        args[3],
    ];
    assert_eq!(
        s.call(&target, 0),
        serde_json::json!({
            "schema":"acf.run-capture-target", "schema_version":1,
            "task_id": task_id, "revision": 1, "host_binding": args[3]
        })
    );
    let mut wrong_target = target;
    wrong_target[5] = "2";
    assert_eq!(s.call(&wrong_target, 3)["code"], "revision_conflict");
    let mut skip = args;
    skip[13] = "0";
    assert_eq!(s.call(&skip, 0)["status"], "skipped");
    let pre = s.call(&args, 0);
    assert_eq!(pre["applied"], false);
    assert_eq!(pre["details"]["task_id"], task_id);
    assert!(!pre.to_string().contains("合成任务"));
    let mut apply = args.to_vec();
    apply.extend(["--apply", pre["preview_token"].as_str().unwrap(), "--yes"]);
    assert_eq!(
        s.call(&apply[..apply.len() - 1], 2)["code"],
        "invalid_arguments"
    );
    let mut wrong = apply.clone();
    wrong[13] = "2";
    assert_eq!(s.call(&wrong, 3)["code"], "stale_preview");
    assert_eq!(overview_tree(s.dir.path()), tree);

    let elsewhere = s.dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    s.at(&elsewhere, &["init", "--yes"], 0);
    assert_eq!(s.at(&elsewhere, &apply, 3)["code"], "host_scope_changed");
    let other_binding = s.at(&elsewhere, &["overview", "--host-binding"], 0);
    let mut wrong_mount = args;
    wrong_mount[3] = other_binding["binding"].as_str().unwrap();
    s.at(
        &elsewhere,
        &["task", "checkpoint", "--goal", "Different task", "--yes"],
        0,
    );
    assert_eq!(s.at(&elsewhere, &wrong_mount, 1)["code"], "not_found");

    // Recheck source evidence after preview, before committing anything.
    s.file("README.md", "Changed evidence");
    assert_eq!(s.call(&target, 3)["code"], "review_required");
    assert_eq!(s.call(&apply, 3)["code"], "review_required");
    assert_eq!(s.call(&["overview"], 0)["runs"]["visible"], 0);
    s.file("README.md", "Synthetic evidence");
    let intact = fs::read(&state).unwrap();
    fs::write(&state, "Invalid SQLite database").unwrap();
    assert_eq!(s.call(&apply, 1)["code"], "incompatible");
    fs::write(&state, intact).unwrap();
    assert_eq!(s.call(&["overview"], 0)["runs"]["visible"], 0);
    let launch = || {
        s.command_at(&s.project)
            .arg("--json")
            .args(&apply)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (first, second) = (launch(), launch());
    let read = |child: std::process::Child| {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{:?}",
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["data"].clone()
    };
    let (first, second) = (read(first), read(second));
    assert_ne!(first["status"], second["status"]);
    assert!([&first["status"], &second["status"]].contains(&&Value::from("saved")));
    assert_eq!(first["run_id"], pre["details"]["run_id"]);
    assert_eq!(first["run_id"], second["run_id"]);
    assert_eq!(first["revision"], 1);
    let run_id = first["run_id"].as_str().unwrap();
    let run = s.call(&["run", "show", run_id], 0);
    assert_eq!(run["record"]["outcome"], "failed");
    assert_eq!(run["record"]["task_id"], task_id);
    assert_eq!(run["record"]["sources"], task["sources"]);
    for opaque in [args[9], args[11]] {
        assert!(!run.to_string().contains(opaque));
    }
    let tree = overview_tree(s.dir.path());
    assert_eq!(s.call(&apply, 0)["status"], "already_saved");
    assert_eq!(s.call(&wrong[..args.len()], 3)["code"], "event_conflict");
    assert_eq!(overview_tree(s.dir.path()), tree);
    assert_eq!(overview_tree(&s.project), project_tree);

    let mut new_event = args;
    new_event[11] = "44444444-4444-4444-8444-444444444444";
    let new_preview = s.call(&new_event, 0);
    let mut new_apply = new_event.to_vec();
    new_apply.extend([
        "--apply",
        new_preview["preview_token"].as_str().unwrap(),
        "--yes",
    ]);
    s.call(
        &[
            "task",
            "checkpoint",
            "--task",
            task_id,
            "--expected",
            "1",
            "--goal",
            "Revised",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    assert_eq!(s.call(&apply, 0)["status"], "already_saved");
    assert_eq!(s.call(&new_apply, 3)["code"], "revision_conflict");
    let overview = s.call(&["overview"], 0);
    assert_eq!(overview["runs"]["visible"], 1);
    assert_eq!(overview["tasks"]["latest"]["revision"], 2);
    assert_eq!(overview["memories"]["visible"], 0);

    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(&apply, 3)["code"], "host_scope_changed");
    let new_binding = s.call(&["overview", "--host-binding"], 0);
    args[3] = new_binding["binding"].as_str().unwrap();
    assert_eq!(s.call(&args, 4)["code"], "not_granted");
    assert_eq!(s.call(&["overview"], 0)["runs"]["visible"], 0);
}

#[cfg(target_os = "linux")]
const WRITE_VIEW: &[&str] = &["overview", "--write-view"];

#[cfg(target_os = "linux")]
#[test]
fn projected_views_select_run_and_memory_and_stop_at_the_lease_limit() {
    let s = Sandbox::new();
    s.file("README.md", "Evidence");
    s.call(&["init", "--yes"], 0);
    s.apply(&["overview", "--prepare-versions"]);
    s.apply(&[
        "view-auto",
        "enable",
        "--after",
        "runs",
        "--after",
        "memories",
    ]);
    let status = ["view-auto", "status"];
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "Synthetic goal",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let binding = s.call(&["overview", "--host-binding"], 0);
    let args = [
        "run",
        "capture-success",
        "--task",
        task["task_id"].as_str().unwrap(),
        "--expected",
        "1",
        "--expect-host-binding",
        binding["binding"].as_str().unwrap(),
        "--session",
        "e5c639f0-97ee-47cd-8fb0-e4c0249e0194",
        "--event",
        "4e03ecf7-ad76-4469-8f00-6b544d545e46",
        "--summary",
        "Synthetic completed check",
        "--source",
        "README.md",
    ];
    let actual = s.apply(&args);
    assert_eq!(actual["local_view"]["sequence"], 1);
    assert_eq!(s.call(&args, 0)["status"], "already_saved");
    assert_eq!(s.call(&status, 0)["remaining_versions"], 7);
    for i in 2..=9 {
        let title = format!("Candidate {i}");
        let result = s.apply(&[
            "memory",
            "propose",
            "--kind",
            "procedure",
            "--title",
            &title,
            "--body",
            "Synthetic reusable step",
            "--source",
            "README.md",
        ]);
        assert_eq!(result["status"], "saved");
        if i <= 8 {
            assert_eq!(result["local_view"]["sequence"], i);
        } else {
            assert_eq!(result["local_view"]["state"], "limit_reached");
        }
    }
    assert_eq!(s.call(&status, 0)["remaining_versions"], 0);
    assert_eq!(s.call(&status, 0)["state"], "limit_reached");
    assert_eq!(s.call(&["overview", "--latest-version"], 0)["sequence"], 8);
    assert_eq!(
        s.call(&["memory", "list"], 0)["items"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
}

#[cfg(target_os = "linux")]
#[test]
fn outdated_stop_cannot_revoke_a_newly_approved_view_lease() {
    let s = Sandbox::new();
    let stop = ["view-auto", "stop"];
    let enable = ["view-auto", "enable", "--after", "tasks"];
    s.call(&["init", "--yes"], 0);
    s.apply(&["overview", "--prepare-versions"]);
    s.apply(&enable);
    let obsolete = s.call(&stop, 0)["preview_token"]
        .as_str()
        .unwrap()
        .to_owned();
    s.apply(&stop);
    s.apply(&["view-auto", "enable", "--after", "memories"]);
    let before = overview_tree(s.dir.path());
    let refused = s.call(&[&stop[..], &["--apply", &obsolete, "--yes"]].concat(), 3);
    assert_eq!(refused["code"], "stale_preview");
    let status = s.call(&["view-auto", "status"], 0);
    assert_eq!(status["state"], "active");
    assert_eq!(status["triggers"], serde_json::json!(["memories"]));
    assert_eq!(overview_tree(s.dir.path()), before);
}

#[cfg(target_os = "linux")]
#[test]
fn detached_view_stop_preserves_data_and_never_targets_other_copies() {
    let s = Sandbox::new();
    let status = ["view-auto", "status"];
    let stop = ["view-auto", "stop"];
    s.call(&["init", "--yes"], 0);
    s.apply(&["overview", "--prepare-versions"]);
    s.apply(&["view-auto", "enable", "--after", "tasks"]);
    s.apply(&["overview", "--write-version"]);
    let original = overview_tree(&s.project);
    s.apply(&["node", "detach"]);
    let detached = s.call(&status, 0);
    assert_eq!(detached["state"], "authorization_changed");
    assert_eq!(detached["mount_state"], "detached");
    let token = s.call(&stop, 0)["preview_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let moved = s.dir.path().join("moved");
    fs::rename(&s.project, &moved).unwrap();
    fs::create_dir(&s.project).unwrap();
    assert_eq!(s.at(&moved, &stop, 1)["code"], "not_attached");
    assert_eq!(s.call(&status, 3)["code"], "mount_conflict");
    assert_eq!(
        s.call(&["view-auto", "stop", "--apply", &token, "--yes"], 3)["code"],
        "mount_conflict"
    );
    fs::remove_dir(&s.project).unwrap();
    fs::rename(&moved, &s.project).unwrap();
    s.call(&["view-auto", "stop", "--apply", &token, "--yes"], 0);
    assert_eq!(
        s.call(&status, 0),
        serde_json::json!({"state":"off","mount_state":"detached"})
    );
    assert_eq!(overview_tree(&s.project), original);
    s.apply(&[
        "node",
        "attach",
        "--source",
        "README.md",
        "--source",
        "docs/",
        "--source",
        ".docs/",
    ]);
    assert_eq!(s.call(&status, 0)["state"], "off");
    assert_eq!(
        s.call(&["overview", "--latest-version"], 0)["state"],
        "authorization_changed"
    );
    let external = s.dir.path().join("external");
    fs::create_dir(&external).unwrap();
    s.apply_at(&external, &["node", "attach", "--external"]);
    for args in [status, stop] {
        assert_eq!(s.at(&external, &args, 1)["code"], "invalid_target");
    }
    assert!(!external.join(".acf").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn projected_views_only_follow_fresh_authorized_private_commits() {
    let s = Sandbox::new();
    let status = ["view-auto", "status"];
    let enable = ["view-auto", "enable", "--after", "tasks"];
    let stop = ["view-auto", "stop"];
    let latest = ["overview", "--latest-version"];
    s.file("README.md", "Test evidence");
    s.call(&["init", "--yes"], 0);
    assert_eq!(s.call(&status, 0)["state"], "off");
    assert_eq!(s.call(&enable, 1)["code"], "view_epoch_required");
    s.apply(&["overview", "--prepare-versions"]);
    let binding = s.call(&["overview", "--host-binding"], 0);
    let host = binding["binding"].as_str().unwrap();
    let start = [
        "task",
        "start",
        "--event",
        "88b55a00-2dd1-4ee3-b6a7-89b46a24a34a",
        "--expect-host-binding",
        host,
        "--goal",
        "DO_NOT_DISCLOSE",
        "--source",
        "README.md",
    ];
    let draft = s.call(&start, 0);
    let before = overview_tree(s.dir.path());
    let pending = s.call(&enable, 0);
    assert_eq!(overview_tree(s.dir.path()), before);
    s.apply(&stop);
    assert_eq!(
        s.call(
            &[
                &enable[..],
                &[
                    "--apply",
                    pending["preview_token"].as_str().unwrap(),
                    "--yes"
                ]
            ]
            .concat(),
            3
        )["code"],
        "stale_preview"
    );
    s.apply(&enable);
    assert_eq!(s.call(&status, 0)["remaining_versions"], 8);
    assert_eq!(s.call(&enable, 1)["code"], "view_lease_active");
    let note = s.apply(&[
        "memory",
        "propose",
        "--kind",
        "fact",
        "--title",
        "Not selected",
        "--body",
        "Local evidence",
        "--source",
        "README.md",
    ]);
    assert!(note.get("local_view").is_none());
    assert_eq!(s.call(&latest, 0)["state"], "missing");
    assert!(!s.project.join(".acf/local").exists());
    let args = [
        &start[..],
        &["--apply", draft["preview_token"].as_str().unwrap(), "--yes"],
    ]
    .concat();
    let saved = s.call(&args, 0);
    assert_eq!(saved["status"], "saved");
    assert_eq!(saved["local_view"]["state"], "published");
    let first = fs::read_to_string(
        s.project
            .join(saved["local_view"]["path"].as_str().unwrap()),
    )
    .unwrap();
    assert!(
        !first.contains("DO_NOT_DISCLOSE") && !first.contains(saved["task_id"].as_str().unwrap())
    );
    let replay = s.call(&args, 0);
    assert_eq!(replay["status"], "already_saved");
    assert!(replay.get("local_view").is_none());
    assert_eq!(s.call(&latest, 0)["sequence"], 1);
    let task = saved["task_id"].as_str().unwrap();
    let amend = [
        "task",
        "amend-next",
        "--task",
        task,
        "--expected",
        "1",
        "--add-next",
        "Next",
    ];
    assert_eq!(s.apply(&amend)["local_view"]["sequence"], 2);
    let mut update = amend;
    update[5] = "2";
    assert_eq!(s.call(&update, 0)["status"], "skipped");
    update[7] = "Another";
    let collision = s.project.join(".acf/local/snapshots/overview-r000003.md");
    fs::write(&collision, "manual edit").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&collision, fs::Permissions::from_mode(0o600)).unwrap();
    let saved = s.apply(&update);
    assert_eq!(saved["status"], "updated");
    assert_eq!(saved["revision"], 3);
    assert_eq!(
        saved["local_view"],
        serde_json::json!({"state":"failed","code":"view_conflict"})
    );
    assert_eq!(fs::read_to_string(collision).unwrap(), "manual edit");
    assert_eq!(
        s.call(&["task", "resume", task], 0)["record"]["revision"],
        3
    );
    assert_eq!(s.call(&latest, 0)["sequence"], 2);
    for attach in [
        &["node", "attach", "--source", "docs/"][..],
        &[
            "node",
            "attach",
            "--source",
            "README.md",
            "--source",
            "docs/",
            "--source",
            ".docs/",
        ],
    ] {
        s.apply(attach);
    }
    assert_eq!(s.call(&status, 0)["state"], "authorization_changed");
    update[5] = "3";
    update[7] = "After revoke";
    assert_eq!(
        s.apply(&update)["local_view"]["state"],
        "authorization_changed"
    );
    s.apply(&stop);
    update[5] = "4";
    update[7] = "After stop";
    assert!(s.apply(&update).get("local_view").is_none());
    assert_eq!(s.call(&status, 0)["state"], "off");
}

#[cfg(target_os = "linux")]
#[test]
fn versioned_overview_requires_git_exclusion_and_stops_at_its_limit() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.apply(&["overview", "--prepare-versions"]);
    let args = ["overview", "--write-version"];
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(&s.project)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    assert_eq!(s.call(&args, 1)["code"], "view_vcs_unverified");
    s.file(".gitignore", "/.acf/local/snapshots/\n");
    fs::create_dir_all(s.project.join(".acf/local/snapshots")).unwrap();
    for name in [".acf/local", ".acf/local/snapshots"] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(s.project.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = ".acf/local/snapshots/overview-r000001.md";
    s.file(path, "Tracked fixture");
    git(&["add", "-f", "--", path]);
    fs::remove_file(s.project.join(path)).unwrap();
    assert_eq!(s.call(&args, 1)["code"], "view_vcs_unverified");
    git(&["rm", "--cached", "-f", "--", path]);
    for seq in 1..=64 {
        assert_eq!(s.apply(&args)["sequence"], seq);
    }
    let tree = overview_tree(s.dir.path());
    assert_eq!(s.call(&args, 1)["code"], "limit");
    assert_eq!(s.call(&["overview", "--latest-version"], 0)["sequence"], 64);
    assert_eq!(overview_tree(s.dir.path()), tree);
}

#[cfg(target_os = "linux")]
#[test]
fn versioned_overview_binds_approval_to_generation_and_never_replaces() {
    let s = Sandbox::new();
    s.file("README.md", "Test source");
    s.call(&["init", "--yes"], 0);
    let prepare = ["overview", "--prepare-versions"];
    let publish = ["overview", "--write-version"];
    let latest = ["overview", "--latest-version"];
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&latest, 0)["state"], "not_prepared");
    assert_eq!(s.call(&publish, 1)["code"], "view_epoch_required");
    assert_eq!(s.call(&prepare, 0)["details"]["change"], "install_tracking");
    assert_eq!(overview_tree(s.dir.path()), before);
    let project = overview_tree(&s.project);
    s.apply(&prepare);
    assert_eq!(s.apply(&prepare)["change"], "unchanged");
    assert_eq!(overview_tree(&s.project), project);
    for conflict in [
        "--write-view",
        "--prepare-versions",
        "--latest-version",
        "--check-view",
        "--host-binding",
        "--yes",
    ] {
        assert_eq!(
            s.call(&["overview", "--write-version", conflict], 2)["code"],
            "invalid_arguments"
        );
    }
    let binding = s.call(&["overview", "--host-binding"], 0);
    let p = s.call(&publish, 0);
    s.apply(&["node", "attach", "--source", "README.md"]);
    s.apply(&[
        "node",
        "attach",
        "--source",
        "README.md",
        "--source",
        "docs/",
        "--source",
        ".docs/",
    ]);
    assert_eq!(s.call(&["overview", "--host-binding"], 0), binding);
    assert_eq!(
        s.call(
            &[
                "overview",
                "--write-version",
                "--apply",
                p["preview_token"].as_str().unwrap(),
                "--yes"
            ],
            3
        )["code"],
        "stale_preview"
    );
    assert_eq!(overview_tree(&s.project), project);

    let first_preview = s.call(&publish, 0);
    let args = [
        "overview",
        "--write-version",
        "--apply",
        first_preview["preview_token"].as_str().unwrap(),
        "--yes",
    ];
    let child = s
        .command_at(&s.project)
        .arg("--json")
        .args(args)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let other = s
        .command_at(&s.project)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    let outcomes = [child.wait_with_output().unwrap(), other];
    assert_eq!(outcomes.iter().filter(|o| o.status.success()).count(), 1);
    let first = s
        .project
        .join(first_preview["details"]["path"].as_str().unwrap());
    let bytes = fs::read_to_string(&first).unwrap();
    assert_eq!(bytes, first_preview["details"]["after"]);
    assert_eq!(s.call(&latest, 0)["state"], "matches_counts");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&first).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(first.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    s.call(
        &["task", "checkpoint", "--goal", "DO_NOT_DISCLOSE", "--yes"],
        0,
    );
    assert_eq!(s.call(&latest, 0)["state"], "stale");
    let second = s.apply(&publish);
    let second_file = s.project.join(second["path"].as_str().unwrap());
    assert_eq!(second["sequence"], 2);
    assert!(
        fs::read_to_string(&second_file)
            .unwrap()
            .contains("| Task states | Available | 1 |")
    );
    assert!(
        !fs::read_to_string(&second_file)
            .unwrap()
            .contains("DO_NOT_DISCLOSE")
    );
    assert_eq!(fs::read_to_string(&first).unwrap(), bytes);
    assert!(!s.project.join(".acf/local/overview.md").exists());
    fs::write(&second_file, "hand edit").unwrap();
    assert_eq!(s.call(&latest, 0)["state"], "unrecognized");
    assert_eq!(s.apply(&publish)["sequence"], 3);
    assert_eq!(fs::read_to_string(&second_file).unwrap(), "hand edit");
    let pending = s.call(&publish, 0);
    let occupied = s.project.join(pending["details"]["path"].as_str().unwrap());
    fs::write(&occupied, "manual file at the next sequence").unwrap();
    fs::set_permissions(&occupied, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        s.call(
            &[
                "overview",
                "--write-version",
                "--apply",
                pending["preview_token"].as_str().unwrap(),
                "--yes"
            ],
            3
        )["code"],
        "stale_preview"
    );
    assert_eq!(s.call(&latest, 0)["sequence"], 3);
    assert_eq!(
        fs::read_to_string(occupied).unwrap(),
        "manual file at the next sequence"
    );
    s.apply(&["node", "detach"]);
    s.apply(&[
        "node",
        "attach",
        "--source",
        "README.md",
        "--source",
        "docs/",
        "--source",
        ".docs/",
    ]);
    let result = s.call(&latest, 0);
    assert_eq!(result["state"], "authorization_changed");
    assert!(result.get("path").is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn overview_comparison_distinguishes_stale_from_intact_without_replacing_anything() {
    let s = Sandbox::new();
    let args = ["overview", "--check-view"];
    let compare = |state: &str| {
        let before = overview_tree(s.dir.path());
        let result = s.call(&args, 0);
        assert_eq!(result["schema"], "acf.overview-comparison");
        assert_eq!(result["state"], state);
        assert_eq!(result["live"], s.call(&["overview"], 0));
        assert!(!result.to_string().contains("DO_NOT_DISCLOSE"));
        assert_eq!(overview_tree(s.dir.path()), before);
    };
    assert_eq!(s.call(&args, 1)["code"], "not_attached");
    s.call(&["init", "--yes"], 0);
    compare("missing");
    for other in ["--write-view", "--host-binding", "--yes"] {
        assert_eq!(
            s.call(&[&args[..], &[other]].concat(), 2)["code"],
            "invalid_arguments"
        );
    }
    s.apply(WRITE_VIEW);
    compare("matches_counts");
    let task = s.call(
        &["task", "checkpoint", "--goal", "DO_NOT_DISCLOSE", "--yes"],
        0,
    );
    assert_eq!(
        s.call(&["snapshot", "review", "overview"], 0)["state"],
        "intact"
    );
    compare("stale");
    let path = s.project.join(".acf/local/overview.md");
    fs::rename(&path, path.with_extension("old")).unwrap();
    s.apply(WRITE_VIEW);
    s.apply(&[
        "task",
        "amend-next",
        "--task",
        task["task_id"].as_str().unwrap(),
        "--expected",
        "1",
        "--add-next",
        "Next",
    ]);
    // The aggregate is identical even though the task was edited.
    compare("matches_counts");
    fs::write(&path, "DO_NOT_DISCLOSE: hand edited").unwrap();
    compare("unrecognized");
    s.apply(&["node", "detach"]);
    assert_eq!(s.call(&args, 1)["code"], "not_attached");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "DO_NOT_DISCLOSE: hand edited"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn overview_view_is_approved_create_only_and_english() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let s = Sandbox::new();
    let path = s.project.join(".acf/local/overview.md");
    assert_eq!(s.call(WRITE_VIEW, 1)["code"], "not_attached");
    s.call(&["init", "--yes"], 0);
    let caps = s.call(&["capabilities"], 0);
    assert!(
        caps["previewApply"]
            .as_array()
            .unwrap()
            .contains(&Value::from("overview --write-view"))
    );
    assert!(caps["commands"].as_array().unwrap().contains(&serde_json::json!({
        "name":"overview --write-view", "writeScope":"project", "readOnly":false, "requiresNetwork":false
    })));
    assert_eq!(
        s.call(&["overview", "--write-view", "--yes"], 2)["code"],
        "invalid_arguments"
    );
    let baseline = overview_tree(s.dir.path());
    let pre = s.call(WRITE_VIEW, 0);
    assert!(
        pre["details"]["after"]
            .as_str()
            .unwrap()
            .contains("| Task states | Empty |")
    );
    assert_eq!(overview_tree(s.dir.path()), baseline);
    let expired = s.call(
        &["overview", "--write-view", "--apply", "0.bad", "--yes"],
        3,
    );
    assert_eq!(expired["code"], "stale_preview");
    assert_eq!(overview_tree(s.dir.path()), baseline);

    s.file("README.md", "mixed 中文 evidence");
    let checkpoint = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "私有 task",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let stale = pre["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["overview", "--write-view", "--apply", stale, "--yes"], 3)["code"],
        "stale_preview"
    );
    assert!(!path.parent().unwrap().exists());
    let pre = s.call(WRITE_VIEW, 0);
    let approved = pre["details"]["after"].as_str().unwrap();
    assert!(approved.is_ascii());
    assert!(approved.contains("| Task states | Available | 1 | 0 | 0 | Yes |"));
    for private in ["README.md", "私有", checkpoint["task_id"].as_str().unwrap()] {
        assert!(!approved.contains(private));
    }
    let token = pre["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["overview", "--write-view", "--apply", token, "--yes"], 0)["change"],
        "create"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), approved);
    let snapshot = fs::metadata(&path).unwrap();
    assert_eq!(snapshot.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(s.apply(WRITE_VIEW)["change"], "unchanged");
    assert_eq!(fs::metadata(&path).unwrap().ino(), snapshot.ino());
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        snapshot.modified().unwrap()
    );
    assert_eq!(
        s.call(&["node", "attach", "--source", ".acf/local/overview.md"], 2)["code"],
        "invalid_path"
    );

    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(WRITE_VIEW, 3)["code"], "view_conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), approved);
    fs::rename(&path, path.with_extension("old")).unwrap();
    let new = s.call(WRITE_VIEW, 0);
    assert!(
        new["details"]["after"]
            .as_str()
            .unwrap()
            .contains("| Task states | Restricted |")
    );
    fs::write(&path, "hand-edited").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(s.call(WRITE_VIEW, 3)["code"], "view_conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), "hand-edited");
}

#[cfg(target_os = "linux")]
#[test]
fn overview_view_rechecks_mount_directory_and_concurrent_creation() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let pre = s.call(WRITE_VIEW, 0);
    let token = pre["preview_token"].as_str().unwrap();
    let apply = ["overview", "--write-view", "--apply", token, "--yes"];
    let other = s.dir.path().join("other");
    fs::create_dir(&other).unwrap();
    s.at(&other, &["init", "--yes"], 0);
    assert_eq!(s.at(&other, &apply, 3)["code"], "stale_preview");
    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");

    let local = s.project.join(".acf/local");
    let pre = s.call(WRITE_VIEW, 0);
    let token = pre["preview_token"].as_str().unwrap();
    let apply = ["overview", "--write-view", "--apply", token, "--yes"];
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&local).unwrap();
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert_eq!(fs::read_dir(&local).unwrap().count(), 0);

    let pre = s.call(WRITE_VIEW, 0);
    let token = pre["preview_token"].as_str().unwrap();
    let spawn = || {
        s.command_at(&s.project)
            .args([
                "--json",
                "overview",
                "--write-view",
                "--apply",
                token,
                "--yes",
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = spawn();
    let second = spawn();
    let mut codes = [
        first.wait_with_output().unwrap().status.code(),
        second.wait_with_output().unwrap().status.code(),
    ];
    codes.sort();
    assert_eq!(codes, [Some(0), Some(3)]);
    assert_eq!(fs::read_dir(&local).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(local.join("overview.md")).unwrap(),
        pre["details"]["after"].as_str().unwrap()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn overview_view_refuses_links_case_variants_and_insecure_modes() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let local = s.project.join(".acf/local");
    let outside = s.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, &local).unwrap();
    assert_eq!(s.call(WRITE_VIEW, 3)["code"], "view_conflict");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(&local).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&local).unwrap();
    fs::set_permissions(&local, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(s.call(WRITE_VIEW, 3)["code"], "view_conflict");
    fs::set_permissions(&local, fs::Permissions::from_mode(0o700)).unwrap();
    let outside_file = outside.join("original");
    fs::write(&outside_file, "original").unwrap();
    let file = local.join("overview.md");
    for make in [
        symlink::<&PathBuf, &PathBuf>,
        fs::hard_link::<&PathBuf, &PathBuf>,
    ] {
        make(&outside_file, &file).unwrap();
        assert_eq!(s.call(WRITE_VIEW, 3)["code"], "view_conflict");
        fs::remove_file(&file).unwrap();
    }
    fs::write(local.join("Overview.md"), "case variant").unwrap();
    assert_eq!(s.call(WRITE_VIEW, 3)["code"], "view_conflict");
    assert_eq!(fs::read_to_string(outside_file).unwrap(), "original");
}

#[cfg(target_os = "linux")]
#[test]
fn overview_view_requires_git_exclusion_and_rejects_tracked_paths() {
    let s = Sandbox::new();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(&s.project)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q"]);
    s.call(&["init", "--yes"], 0);
    assert_eq!(s.call(WRITE_VIEW, 1)["code"], "view_vcs_unverified");
    s.file(".gitignore", "/.acf/local/\n");
    let pre = s.call(WRITE_VIEW, 0);
    assert_eq!(pre["details"]["version_control"], "git_ignored_untracked");
    s.file(".gitignore", "");
    let token = pre["preview_token"].as_str().unwrap();
    assert_eq!(
        s.call(&["overview", "--write-view", "--apply", token, "--yes"], 1)["code"],
        "view_vcs_unverified"
    );
    assert!(!s.project.join(".acf/local").exists());
    s.file(".gitignore", "/.acf/local/\n");
    s.apply(WRITE_VIEW);
    git(&["add", "-f", "--", ".acf/local/overview.md"]);
    fs::remove_file(s.project.join(".acf/local/overview.md")).unwrap();
    assert_eq!(s.call(WRITE_VIEW, 1)["code"], "view_vcs_unverified");
}

#[cfg(target_os = "linux")]
#[test]
fn snapshot_review_stays_read_only_after_revocation_and_detach() {
    let s = Sandbox::new();
    let overview = ["snapshot", "review", "overview"];
    let status = ["snapshot", "review", "status"];
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&status, 1)["code"], "not_attached");
    assert_eq!(overview_tree(s.dir.path()), before);
    s.apply(&["node", "init"]);
    s.file("prior-evidence.md", "old evidence");
    s.apply(&["node", "attach", "--source", "prior-evidence.md"]);
    let before = overview_tree(s.dir.path());
    let caps = s.call(&["capabilities"], 0);
    assert!(caps["commands"].as_array().unwrap().contains(&serde_json::json!({
        "name": "snapshot review", "writeScope": "none", "readOnly": true, "requiresNetwork": false
    })));
    assert!(
        !caps["previewApply"]
            .as_array()
            .unwrap()
            .contains(&Value::from("snapshot review"))
    );
    assert_eq!(s.call(&overview, 0)["state"], "missing");
    assert_eq!(s.call(&status, 0)["state"], "missing");
    assert_eq!(
        s.call(&["snapshot", "review", ".acf/node.toml"], 2)["code"],
        "invalid_arguments"
    );
    assert_eq!(
        s.call(
            &["snapshot", "review", "status", "--apply", "unused", "--yes"],
            2
        )["code"],
        "invalid_arguments"
    );
    assert_eq!(overview_tree(s.dir.path()), before);

    s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "private goal",
            "--source",
            "prior-evidence.md",
            "--yes",
        ],
        0,
    );
    let view = s.apply(WRITE_VIEW);
    let summary = s.apply(&["status", "--write-summary", "--include-grant-paths"]);
    let view_path = s.project.join(view["path"].as_str().unwrap());
    let summary_path = s.project.join(summary["path"].as_str().unwrap());
    assert!(
        fs::read_to_string(&summary_path)
            .unwrap()
            .contains("prior-evidence.md")
    );
    let view_review = s.call(&overview, 0);
    let status_review = s.call(&status, 0);
    for (result, applied) in [(&view_review, view), (&status_review, summary)] {
        assert_eq!(result["schema"], "acf.snapshot-review");
        assert_eq!(result["state"], "intact");
        assert_eq!(result["mount_state"], "active");
        assert_eq!(result["path"], applied["path"]);
        assert_eq!(result["review_fingerprint"].as_str().unwrap().len(), 64);
        assert!(result.get("preview_token").is_none());
        assert!(!result.to_string().contains("prior-evidence.md"));
        assert!(!result.to_string().contains("private goal"));
    }

    s.apply(&["node", "attach"]);
    assert_eq!(s.call(&["overview"], 0)["tasks"]["visible"], 0);
    assert_eq!(s.call(&status, 0), status_review);
    s.apply(&["node", "detach"]);
    let before = overview_tree(s.dir.path());
    for (args, original) in [(overview, view_review), (status, status_review)] {
        let detached = s.call(&args, 0);
        assert_eq!(detached["mount_state"], "detached");
        assert_eq!(detached["state"], "intact");
        assert_eq!(
            detached["review_fingerprint"],
            original["review_fingerprint"]
        );
    }
    assert_eq!(overview_tree(s.dir.path()), before);
    // Separate, manual removal in the sandbox only; declaration and state survive.
    fs::remove_file(view_path).unwrap();
    fs::remove_file(summary_path).unwrap();
    assert_eq!(s.call(&overview, 0)["state"], "missing");
    assert_eq!(s.call(&status, 0)["state"], "missing");
    s.apply(&["node", "attach", "--source", "prior-evidence.md"]);
    assert_eq!(s.call(&["overview"], 0)["tasks"]["visible"], 1);
}

#[cfg(target_os = "linux")]
#[test]
fn snapshot_review_preserves_edited_and_unsafe_targets() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let overview = ["snapshot", "review", "overview"];
    let status = ["snapshot", "review", "status"];
    s.apply(WRITE_VIEW);
    s.apply(&["status", "--write-summary"]);
    for (args, target, variant, code, mode) in [
        (
            overview,
            ".acf/local/overview.md",
            ".acf/local/Overview.md",
            "view_conflict",
            0o600,
        ),
        (
            status,
            ".acf/status.local.md",
            ".acf/Status.local.md",
            "summary_conflict",
            0o644,
        ),
    ] {
        let path = s.project.join(target);
        let original = fs::read_to_string(&path).unwrap();
        let review = s.call(&args, 0);
        let edited = format!("{original}\nUser edit\n");
        s.file(target, &edited);
        let edited_review = s.call(&args, 0);
        assert_eq!(edited_review["state"], "unrecognized");
        assert!(edited_review["review_fingerprint"].is_null());
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);

        let moved = path.with_extension("old");
        fs::rename(&path, &moved).unwrap();
        s.file(target, &original);
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        let replaced = s.call(&args, 0);
        assert_eq!(replaced["state"], "intact");
        assert_ne!(replaced["review_fingerprint"], review["review_fingerprint"]);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(s.call(&args, 3)["code"], code);
        fs::remove_file(&path).unwrap();
        for make in [
            symlink::<&PathBuf, &PathBuf>,
            fs::hard_link::<&PathBuf, &PathBuf>,
        ] {
            make(&moved, &path).unwrap();
            assert_eq!(s.call(&args, 3)["code"], code);
            fs::remove_file(&path).unwrap();
        }
        s.file(variant, &original);
        assert_eq!(s.call(&args, 3)["code"], code);
        assert_eq!(fs::read_to_string(&moved).unwrap(), edited);
        assert_eq!(
            fs::read_to_string(s.project.join(variant)).unwrap(),
            original
        );
    }
    let other = Sandbox::new();
    other.apply(&["node", "init"]);
    fs::copy(
        other.project.join(".acf/node.toml"),
        s.project.join(".acf/node.toml"),
    )
    .unwrap();
    assert_eq!(s.call(&status, 3)["code"], "mount_conflict");
}

#[test]
fn overview_filters_grants_and_isolates_same_node_mounts() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    s.file("README.md", "evidence v1");
    let task = s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "私有任务",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let task_id = task["task_id"].as_str().unwrap();
    s.call(
        &[
            "task",
            "checkpoint",
            "--task",
            task_id,
            "--expected",
            "1",
            "--goal",
            "私有任务更新",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let run = s.call(
        &[
            "run",
            "record",
            "--task",
            task_id,
            "--action",
            "私有操作",
            "--outcome",
            "failed",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let memory = s.call(
        &[
            "memory",
            "add",
            "--kind",
            "fact",
            "--title",
            "私有标题",
            "--body",
            "私有正文",
            "--source",
            "README.md",
            "--yes",
        ],
        0,
    );
    let before = overview_tree(s.dir.path());
    let report = s.call(&["overview"], 0);
    for (category, revision) in [("tasks", 2), ("runs", 1), ("memories", 1)] {
        assert_eq!(report[category]["state"], "available");
        assert_eq!(report[category]["visible"], 1);
        assert_eq!(report[category]["needs_review"], 0);
        assert_eq!(report[category]["latest"]["revision"], revision);
    }
    let serialized = report.to_string();
    for private in [
        "私有",
        "README.md",
        task_id,
        run["run_id"].as_str().unwrap(),
        memory["id"].as_str().unwrap(),
    ] {
        assert!(!serialized.contains(private));
    }
    assert!(serialized.is_ascii());
    assert_eq!(overview_tree(s.dir.path()), before);

    s.file("README.md", "evidence v2");
    assert_eq!(s.call(&["overview"], 0)["tasks"]["needs_review"], 1);
    fs::remove_file(s.project.join("README.md")).unwrap();
    assert_eq!(s.call(&["overview"], 0)["runs"]["needs_review"], 1);
    s.apply(&["node", "attach", "--source", "docs/"]);
    let report = s.call(&["overview"], 0);
    for category in ["tasks", "memories", "runs"] {
        assert_eq!(report[category]["state"], "restricted");
        assert_eq!(report[category]["visible"], 0);
        assert!(report[category]["latest"].is_null());
    }
    s.call(
        &[
            "task",
            "checkpoint",
            "--goal",
            "another synthetic task",
            "--yes",
        ],
        0,
    );
    let mixed = s.call(&["overview"], 0);
    assert_eq!(mixed["tasks"]["visible"], 1);
    assert_eq!(mixed["tasks"]["latest"]["revision"], 1);

    let dest = s.dir.path().join("same-node");
    fs::create_dir_all(dest.join(".acf")).unwrap();
    fs::copy(
        s.project.join(".acf/node.toml"),
        dest.join(".acf/node.toml"),
    )
    .unwrap();
    s.apply_at(&dest, &["node", "attach"]);
    let dest_report = s.at(&dest, &["overview"], 0);
    for category in ["tasks", "memories", "runs"] {
        assert_eq!(dest_report[category]["state"], "empty");
    }
}

#[test]
fn overview_labels_bounded_results_as_incomplete() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    let empty = s.call(&["overview"], 0);
    let limit = empty["record_limit_per_kind"].as_u64().unwrap();
    s.file("README.md", "granted initially");
    for _ in 0..=limit {
        s.call(
            &[
                "task",
                "checkpoint",
                "--goal",
                "synthetic",
                "--source",
                "README.md",
                "--yes",
            ],
            0,
        );
    }
    let report = s.call(&["overview"], 0);
    assert_eq!(report["tasks"]["visible"], limit);
    assert_eq!(report["tasks"]["complete"], false);
    assert_eq!(report["tasks"]["state"], "available");
    s.apply(&["node", "attach", "--source", "docs/"]);
    let report = s.call(&["overview"], 0);
    assert_eq!(report["tasks"]["state"], "incomplete");
    let resolution = s.call(&["task", "resolve"], 0);
    assert_eq!(resolution["state"], "incomplete");
    assert!(resolution.get("record").is_none());
    assert_eq!(report["tasks"]["complete"], false);
    assert_eq!(report["tasks"]["visible"], 0);
    assert!(report["tasks"]["latest"].is_null());
    #[cfg(target_os = "linux")]
    {
        let view = s.call(WRITE_VIEW, 0);
        let after = view["details"]["after"].as_str().unwrap();
        assert!(after.contains("| Task states | Incomplete | 0 | 0 | 0 | No |"));
        assert!(after.contains("counts are lower bounds"));
    }
}

#[test]
fn overview_reports_unchecked_evidence_after_source_budget() {
    let s = Sandbox::new();
    s.call(&["init", "--yes"], 0);
    fs::create_dir(s.project.join("docs")).unwrap();
    let empty = s.call(&["overview"], 0);
    let limit = empty["source_check_limit"].as_u64().unwrap();
    for group in (0..=limit).collect::<Vec<_>>().chunks(32) {
        let mut args = vec![
            "task".into(),
            "checkpoint".into(),
            "--goal".into(),
            "synthetic".into(),
            "--yes".into(),
        ];
        for i in group {
            let path = format!("docs/{i}.md");
            s.file(&path, "unchanged evidence");
            args.extend(["--source".into(), path]);
        }
        s.call(&args.iter().map(String::as_str).collect::<Vec<_>>(), 0);
    }
    let before = overview_tree(s.dir.path());
    let report = s.call(&["overview"], 0);
    assert_eq!(report["tasks"]["complete"], true);
    assert_eq!(report["tasks"]["visible"], limit / 32 + 1);
    assert_eq!(report["tasks"]["review_unchecked"], 1);
    assert_eq!(report["tasks"]["needs_review"], 0);
    #[cfg(target_os = "linux")]
    assert!(
        s.call(WRITE_VIEW, 0)["details"]["after"]
            .as_str()
            .unwrap()
            .contains(&format!(
                "| Task states | Available | {} | 0 | 1 | Yes |",
                limit / 32 + 1
            ))
    );
    assert_eq!(overview_tree(s.dir.path()), before);
}

#[test]
fn runtime_status_is_read_only_and_never_infers_host_consent() {
    let s = Sandbox::new();
    let status = || s.call(&["status", "--runtime"], 0);
    let before = overview_tree(s.dir.path());
    assert_eq!(status()["mount"]["state"], "absent");
    assert_eq!(status()["local_overview"]["state"], "not_applicable");
    assert_eq!(overview_tree(s.dir.path()), before);
    s.call(&["init", "--yes"], 0);
    let old = s.call(&["status", "--explain"], 0);
    let before = overview_tree(s.dir.path());
    let d = status();
    assert_eq!(d["schema"], "acf.runtime-status");
    assert_eq!(d["instructions"]["policy"], "read-only");
    assert_eq!(d["host_events"], "unknown");
    assert_eq!(d["automatic_saving"], "unknown");
    #[cfg(target_os = "linux")]
    assert_eq!(d["local_overview"]["state"], "missing");
    #[cfg(windows)]
    assert_eq!(d["local_overview"]["state"], "unsupported");
    assert_eq!(s.call(&["status", "--explain"], 0), old);
    for arg in ["--write-summary", "--explain"] {
        assert_eq!(
            s.call(&["status", "--runtime", arg], 2)["code"],
            "invalid_arguments"
        );
    }
    assert_eq!(s.call(&["on", "--yes"], 0)["change"], "unchanged");
    assert_eq!(overview_tree(s.dir.path()), before);
    s.call(&["on", "--policy", "private", "--yes"], 0);
    assert_eq!(status()["automatic_saving"], "unknown");
    s.apply(&["node", "detach"]);
    assert_eq!(status()["local_overview"]["state"], "not_applicable");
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
    assert!(!s.project.join(".acf/local").exists());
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
    assert_eq!(instructions["block_version"], "v10");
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

#[cfg(target_os = "linux")]
#[test]
fn quick_init_can_apply_reviewed_overview_and_tracking_without_capture() {
    let s = Sandbox::new();
    let flags = ["init", "--with-overview", "--prepare-versions"];
    let before = overview_tree(s.dir.path());
    let preview = s.call(&[&flags[..], &["--preview"]].concat(), 0);
    let view = &preview["details"]["local_overview"];
    let token = preview["preview_token"].as_str().unwrap();
    assert_eq!(preview["applied"], false);
    assert_eq!(view["path"], ".acf/local/overview.md");
    assert_eq!(view["change"], "create");
    assert_eq!(
        preview["details"]["version_tracking"]["scope"],
        "local registry"
    );
    assert_eq!(
        preview["details"]["version_tracking"]["publication_authorized"],
        false
    );
    assert_eq!(overview_tree(s.dir.path()), before);
    for different in [["init", "--with-overview"], ["init", "--prepare-versions"]] {
        assert_eq!(
            s.call(&[&different[..], &["--apply", token, "--yes"]].concat(), 3)["code"],
            "stale_preview"
        );
        assert_eq!(overview_tree(s.dir.path()), before);
    }
    let result = s.call(&[&flags[..], &["--apply", token, "--yes"]].concat(), 0);
    assert_eq!(result["local_overview"]["state"], "created");
    assert_eq!(result["version_tracking"]["state"], "ready");
    let file = s.project.join(view["path"].as_str().unwrap());
    let contents = fs::read_to_string(&file).unwrap();
    assert_eq!(contents, view["after"].as_str().unwrap());
    assert_eq!(contents.matches("| Empty | 0 | 0 | 0 | Yes |").count(), 3);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(file.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        s.call(&["overview", "--check-view"], 0)["state"],
        "matches_counts"
    );
    assert_eq!(
        s.call(&["overview", "--latest-version"], 0)["state"],
        "missing"
    );
    assert_eq!(s.call(&["view-auto", "status"], 0)["state"], "off");
    assert_eq!(
        s.call(&["instructions", "status"], 0)["policy"],
        "read-only"
    );
    assert!(!s.dir.path().join("data/nodes").exists());
    let saved = overview_tree(s.dir.path());
    assert_eq!(
        s.call(&[&flags[..], &["--yes"]].concat(), 3)["code"],
        "mount_conflict"
    );
    assert_eq!(overview_tree(s.dir.path()), saved);
}

#[cfg(target_os = "linux")]
#[test]
fn quick_init_overview_rejects_unsafe_or_changed_targets() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    s.apply(&["node", "init"]);
    let flags = ["init", "--with-overview"];
    let plan = s.call(&[&flags[..], &["--preview"]].concat(), 0);
    let local = s.project.join(".acf/local");
    fs::create_dir(&local).unwrap();
    fs::set_permissions(&local, fs::Permissions::from_mode(0o700)).unwrap();
    let before = overview_tree(s.dir.path());
    let apply = [
        &flags[..],
        &["--apply", plan["preview_token"].as_str().unwrap(), "--yes"],
    ]
    .concat();
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    assert_eq!(overview_tree(s.dir.path()), before);
    let file = local.join("overview.md");
    fs::write(&file, "Existing file\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let before = overview_tree(s.dir.path());
    assert_eq!(
        s.call(&[&flags[..], &["--yes"]].concat(), 3)["code"],
        "view_conflict"
    );
    assert_eq!(overview_tree(s.dir.path()), before);
    fs::remove_file(file).unwrap();
    let applied = s.call(&[&flags[..], &["--no-instructions", "--yes"]].concat(), 0);
    assert_eq!(applied["local_overview"]["state"], "created");
    assert!(!s.project.join("AGENTS.md").exists());
    assert_eq!(
        s.call(&["overview", "--latest-version"], 0)["state"],
        "not_prepared"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn quick_init_overview_requires_exclusion_in_git() {
    let s = Sandbox::new();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&s.project)
            .status()
            .unwrap()
            .success()
    );
    let flags = ["init", "--with-overview", "--prepare-versions"];
    let before = overview_tree(s.dir.path());
    assert_eq!(
        s.call(&[&flags[..], &["--yes"]].concat(), 1)["code"],
        "view_vcs_unverified"
    );
    assert_eq!(overview_tree(s.dir.path()), before);
    s.file(".gitignore", "/.acf/local/\n");
    let preview = s.call(&[&flags[..], &["--preview"]].concat(), 0);
    assert_eq!(
        preview["details"]["local_overview"]["version_control"],
        "git_ignored_untracked"
    );
    let apply = [
        &flags[..],
        &[
            "--apply",
            preview["preview_token"].as_str().unwrap(),
            "--yes",
        ],
    ]
    .concat();
    s.file(".gitignore", "");
    let before = overview_tree(s.dir.path());
    assert_eq!(s.call(&apply, 1)["code"], "view_vcs_unverified");
    assert_eq!(overview_tree(s.dir.path()), before);
    s.file(".gitignore", "/.acf/local/\n");
    assert_eq!(s.call(&apply, 0)["local_overview"]["state"], "created");
    assert_eq!(
        fs::read_to_string(s.project.join(".gitignore")).unwrap(),
        "/.acf/local/\n"
    );
}

#[cfg(windows)]
#[test]
fn quick_init_refuses_unsupported_local_view_options_without_writing() {
    let s = Sandbox::new();
    let before = overview_tree(s.dir.path());
    for flag in ["--with-overview", "--prepare-versions"] {
        assert_eq!(s.call(&["init", flag, "--yes"], 1)["code"], "unsupported");
        assert_eq!(overview_tree(s.dir.path()), before);
    }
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
    assert!(block.contains("\n---\n<!-- acf:instructions v10 created -->\n"));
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
        "\n  status: in-progress (3/9)\n",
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
    assert_eq!(status()["block_version"], "v10");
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
        for rule in [
            "`status: in-progress (3/9)`",
            "when completion or scope changes",
            "either count is unknown",
            "`status: in-progress` without a suffix",
            "Other statuses do not take this suffix",
        ] {
            assert!(source.contains(rule), "missing progress rule: {rule}");
        }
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
            .starts_with("<!-- acf:instructions v10 existing -->")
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
    let v9 = format!(
        "<!-- acf:instructions v9 created private -->\n{}<!-- /acf:instructions -->\n",
        concat!(
            include_str!("../crates/acf-runtime/src/instructions-task-documents.md"),
            include_str!("../crates/acf-runtime/src/instructions-document-metadata.md"),
            include_str!("../crates/acf-runtime/src/instructions-document-structure.md"),
            include_str!("../crates/acf-runtime/src/instructions-endnotes.md"),
        )
        .replace("{{scope}}", "Save substantive progress as private checkpoints and deduplicated private candidates. Shared notes require separate authorization.")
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
        ("v9", "private", v9.as_str()),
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
        assert_eq!(status()["block_version"], "v10");
        assert_eq!(status()["policy"], policy);
        let upgraded = fs::read_to_string(&path).unwrap();
        assert!(upgraded.contains("\r\n  status: in-progress (3/9)\r\n"));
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

    for (version, legacy) in [("v6", v6), ("v7", v7), ("v8", v8), ("v9", v9)] {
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
    assert_eq!(
        caps["memorySearchScopes"],
        serde_json::json!(["private", "project"])
    );
    assert!(caps["commands"].as_array().unwrap().iter().any(|v| {
        v["name"] == "memory search" && v["readOnly"] == true && v["requiresNetwork"] == false
    }));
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
    assert_eq!(online.len(), 6);
    for (i, name) in [
        (3, "update --from --migrate-data"),
        (4, "update --online --migrate-data"),
        (5, "update --from --install-root"),
    ] {
        assert_eq!(online[i]["name"], name);
        assert_eq!(online[i]["writeScope"], "installation-and-local");
    }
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
        &["update", "--check", "--migrate-data", "--yes"],
        &["update", "--rollback", "--migrate-data", "--yes"],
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
fn first_task_replay_and_unambiguous_resume_across_processes() {
    let s = Sandbox::new();
    s.file("README.md", "Build instructions");
    s.call(&["init", "--yes"], 0);
    let resolve = || s.call(&["task", "resolve"], 0);
    let binding = s.call(&["overview", "--host-binding"], 0);
    let args = [
        "task",
        "start",
        "--expect-host-binding",
        binding["binding"].as_str().unwrap(),
        "--event",
        "01234567-89ab-4def-8123-0123456789ab",
        "--goal",
        "核对构建说明",
        "--next",
        "补空输入用例",
        "--source",
        "README.md",
    ];
    let baseline = overview_tree(s.dir.path());
    assert_eq!(resolve()["state"], "empty");
    let pre = s.call(&args, 0);
    assert_eq!(pre["applied"], false);
    let token = pre["preview_token"].as_str().unwrap();
    let id = pre["details"]["task_id"].as_str().unwrap();
    let apply = [&args[..], &["--apply", token, "--yes"]].concat();
    s.file("README.md", "Different instructions");
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
    s.file("README.md", "Build instructions");
    let mut different = args;
    different[7] = "Other goal";
    assert_eq!(
        s.call(&[&different[..], &["--apply", token, "--yes"]].concat(), 3)["code"],
        "stale_preview"
    );
    assert_eq!(overview_tree(s.dir.path()), baseline);
    let mut children = (0..2)
        .map(|_| {
            s.command_at(&s.project)
                .arg("--json")
                .args(&apply)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut results = vec![];
    for child in children.drain(..) {
        let output = child.wait_with_output().unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["data"]["task_id"], id);
        results.push(reply["data"]["status"].as_str().unwrap().to_owned());
    }
    results.sort();
    assert_eq!(results, ["already_saved", "saved"]);
    assert_eq!(s.call(&different, 3)["code"], "event_conflict");
    let bound = [
        "task",
        "resolve",
        "--expect-host-binding",
        binding["binding"].as_str().unwrap(),
    ];
    let host = s.call(&bound, 0);
    assert_eq!(host["host_binding"], binding["binding"]);
    assert_eq!(
        host["record"],
        serde_json::json!({"task_id":id, "revision":1, "goal":"核对构建说明", "next_actions":["补空输入用例"]})
    );
    let resolved = resolve();
    assert_eq!(resolved["state"], "available");
    assert_eq!(resolved["record"]["task_id"], id);
    assert_eq!(resolved["record"]["next_actions"][0], "补空输入用例");
    assert_eq!(s.call(&["overview"], 0)["tasks"]["visible"], 1);
    let amendment = [
        "task",
        "amend-next",
        "--task",
        id,
        "--expected",
        "1",
        "--add-next",
        "Review changes",
        "--expect-host-binding",
    ];
    assert_eq!(
        s.call(&[&amendment[..], &["wrong"]].concat(), 3)["code"],
        "host_scope_changed"
    );
    s.apply(&[&amendment[..], &[bound[3]]].concat());
    assert_eq!(s.call(&apply, 3)["code"], "revision_conflict");
    assert_eq!(resolve()["record"]["revision"], 2);
    s.file("README.md", "Changed instructions");
    let stale = resolve();
    assert_eq!(stale["state"], "needs_review");
    assert!(stale.get("record").is_none());
    let host = s.call(&bound, 0);
    assert_eq!(host["state"], "needs_review");
    assert!(host.get("record").is_none() && !host.to_string().contains("README.md"));
    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(&bound, 3)["code"], "host_scope_changed");
    assert_eq!(s.call(&apply, 3)["code"], "host_scope_changed");
    assert_eq!(resolve()["state"], "restricted");
    assert!(!resolve().to_string().contains(id));
    s.call(&["task", "checkpoint", "--goal", "Other task", "--yes"], 0);
    assert_eq!(resolve()["record"]["goal"], "Other task");
    s.apply(&["node", "attach", "--source", "README.md"]);
    let ambiguous = resolve();
    assert_eq!(ambiguous["state"], "ambiguous");
    assert!(ambiguous.get("record").is_none());
}

#[test]
fn context_pages_are_bounded_and_bound_to_current_grants_and_bytes() {
    let s = Sandbox::new();
    let body = format!("{}\n# B\n", "中".repeat(5909));
    assert_eq!(body.len(), 17732);
    s.file("README.md", &body);
    s.call(&["init", "--yes"], 0);
    let before = overview_tree(s.dir.path());
    let build = ["context", "build", "--goal", "test", "--path", "README.md"];
    let result = s.call(&build, 0);
    let reason = &result["bundle"]["budget_deferrals"][0];
    assert_eq!(reason["reason"], "budget_exceeded");
    assert_eq!(reason["source_bytes"], 17732);
    assert_eq!(reason["remaining_bytes"], 16384);
    assert_eq!(
        s.call(&[&build[..], &["--budget", "32768"]].concat(), 0)["bundle"]["fragments"][0]["text"],
        body
    );
    let page = ["context", "page", "--goal", "test", "--path", "README.md"];
    let first = s.call(&page, 0);
    assert_eq!(first["bytes_used"], 16383);
    let cursor = first["next_cursor"].as_str().unwrap();
    let next = [&page[..], &["--cursor", cursor]].concat();
    let edited = cursor.replacen("16383.", "3.", 1);
    assert_eq!(
        s.call(&[&page[..], &["--cursor", &edited]].concat(), 3)["code"],
        "stale_cursor"
    );
    let second = s.call(&next, 0);
    assert_eq!(second["source"], first["source"]);
    assert_eq!(second["start_byte"], first["end_byte"]);
    assert!(second["next_cursor"].is_null());
    assert_eq!(
        first["text"].as_str().unwrap().to_owned() + second["text"].as_str().unwrap(),
        body
    );
    assert_eq!(
        s.call(&[&page[..], &["--budget", "2"]].concat(), 4)["code"],
        "budget_blocked"
    );
    assert_eq!(
        s.call(&[&page[..], &["--cursor", "1.bad"]].concat(), 3)["code"],
        "stale_cursor"
    );
    assert_eq!(overview_tree(s.dir.path()), before);
    s.file("README.md", "changed");
    assert_eq!(s.call(&next, 3)["code"], "stale_cursor");
    s.file("README.md", &body);
    s.apply(&["node", "attach", "--source", "docs/"]);
    assert_eq!(s.call(&next, 4)["code"], "not_granted");
    s.file("AGENTS.md", "rule");
    s.apply(&[
        "node",
        "attach",
        "--source",
        "README.md",
        "--rule",
        "AGENTS.md",
    ]);
    let small = [&page[..], &["--budget", "7"]].concat();
    let part = s.call(&small, 0);
    assert_eq!(part["rules"][0]["text"], "rule");
    assert_eq!(part["text"], "中");
    assert_eq!(part["bytes_used"], 7);
    s.file("AGENTS.md", "edit");
    assert_eq!(
        s.call(
            &[
                &small[..],
                &["--cursor", part["next_cursor"].as_str().unwrap()]
            ]
            .concat(),
            3
        )["code"],
        "stale_cursor"
    );
    s.apply(&["node", "attach", "--rule", "README.md"]);
    assert_eq!(s.call(&page, 4)["code"], "budget_blocked");
}

#[test]
fn contextual_checkpoint_across_processes() {
    let s = Sandbox::new();
    s.file("AGENTS.md", "original instructions\r\n");
    s.file("Cargo.toml", "[package]\nname='example'\n");
    s.file("ui.md", "colour palette");
    s.file("task.md", "Task-only evidence");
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
        "--source",
        "task.md",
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
            "--source",
            "task.md",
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
        "--language",
        "en",
    ];
    assert_eq!(s.call(&export[..7], 2)["code"], "invalid_arguments");
    let preview = s.call(&export, 0);
    assert_eq!(preview["details"]["language"], "en");
    assert_eq!(preview["details"]["title"], "ReviewResult");
    assert_eq!(preview["details"]["public_summary"], export[6]);
    assert_eq!(preview["details"]["mount"], r["scope"]);
    assert!(!preview.to_string().contains("checked colour"));
    assert!(!preview.to_string().contains("ui.md"));
    let mut apply = export.to_vec();
    apply.extend([
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ]);
    let mut changed = apply.clone();
    changed[6] = "Unreviewed summary";
    assert_eq!(s.call(&changed, 3)["code"], "stale_preview");
    s.file("ui.md", "changed after preview");
    assert_eq!(s.call(&apply, 3)["code"], "review_required");
    assert_eq!(s.call(&export, 3)["code"], "review_required");
    fs::remove_file(s.project.join("ui.md")).unwrap();
    assert_eq!(s.call(&export, 3)["code"], "review_required");
    assert!(!s.project.join(".acf/records").exists());
    s.file("ui.md", "colour palette");
    s.apply(&["node", "attach", "--source", "ui.md"]);
    // Run evidence is still granted, but its public task ID comes from a restricted task.
    assert_eq!(s.call(&apply, 4)["code"], "not_granted");
    assert!(!s.project.join(".acf/records").exists());
    s.apply(&["node", "attach", "--source", "task.md"]);
    assert_eq!(s.call(&export, 4)["code"], "not_granted");
    s.apply(&["node", "attach", "--source", "ui.md", "--source", "task.md"]);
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
    assert_eq!(s.call(&export, 1)["code"], "not_attached");
    assert_eq!(
        fs::read_to_string(s.project.join(report["path"].as_str().unwrap())).unwrap(),
        exported
    );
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
fn context_builtin_selection_is_read_only_explainable_and_optional() {
    let s = Sandbox::new();
    let name = "skill/human-efficient-development";
    let capability = s.call(&["capabilities"], 0);
    assert_eq!(
        capability["contextSelection"]["builtinSkill"]["resource"],
        name
    );
    assert_eq!(capability["contextSelection"]["disableFlag"], "--no-auto");
    assert_eq!(
        capability["contextSelection"]["projectMemory"]["automatic"],
        false
    );
    let resource = s.call(&["resource", name], 0);
    assert_eq!(
        s.call(&["context", "build", "--goal", "Test"], 1)["code"],
        "not_attached"
    );
    assert!(!s.dir.path().join("data").exists());
    assert!(!s.dir.path().join("cache").exists());
    assert!(!s.project.join(".acf").exists());
    for mode in ["build", "explain"] {
        let out = s
            .command_at(&s.project)
            .args(["context", mode, "--help"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let help = String::from_utf8(out.stdout).unwrap();
        assert!(help.contains("--project-memory <TERM>"));
        assert!(help.contains("--no-auto"));
    }
    s.file("README.md", "required rule text");
    s.apply(&["node", "init"]);
    s.apply(&["node", "attach", "--rule", "README.md"]);
    let registry = s.dir.path().join("data/registry.sqlite");
    let before = fs::read(&registry).unwrap();
    let call = |mode, goal, extra: &[&str]| {
        let mut args = vec!["context", mode, "--goal", goal];
        args.extend(extra);
        s.call(&args, 0)
    };
    let built = call("build", "Test the CLI", &[]);
    let skill = &built["capability_selection"]["builtin_skill"];
    assert_eq!(skill["state"], "automatic");
    assert_eq!(skill["matched_keyword"], "test");
    assert_eq!(skill["content"], resource["content"]);
    let mut selected = skill.clone();
    selected.as_object_mut().unwrap().remove("content");
    let explained = call("explain", "Test the CLI", &[]);
    assert_eq!(explained["capability_selection"]["builtin_skill"], selected);
    assert!(!explained.to_string().contains("required rule text"));
    for (goal, extra, state) in [
        ("Review the latest rules", &[][..], "not_requested"),
        ("Test the CLI", &["--no-auto"][..], "disabled"),
        ("Test the CLI", &["--budget", "18"][..], "budget_deferred"),
    ] {
        let result = call("build", goal, extra);
        assert_eq!(
            result["bundle"]["fragments"][0]["text"],
            "required rule text"
        );
        let result = &result["capability_selection"]["builtin_skill"];
        assert_eq!(result["state"], state);
        assert_eq!(result["bytes"], 0);
        assert!(result.get("content").is_none());
    }
    assert_eq!(fs::read(&registry).unwrap(), before);
    assert!(!s.dir.path().join("cache").exists());
}

#[test]
fn private_state_is_mount_local_and_shared_markdown_is_portable() {
    let s = Sandbox::new();
    s.apply(&["on"]);
    assert_eq!(
        s.call(&["memory", "search", "UTC", "--scope", "project"], 1)["code"],
        "not_attached"
    );
    let readiness = |state, grants| {
        let report = s.call(&["status", "--runtime"], 0);
        assert_eq!(
            report["project_memory"],
            serde_json::json!({
                "state":state,"exact_grants":grants,"retrieval":"not_attempted"
            })
        );
    };
    readiness("not_ready", None);
    assert!(!s.dir.path().join("data").exists());
    s.apply(&["node", "init"]);
    s.apply(&["node", "attach"]);
    readiness("no_exact_grants", Some(0));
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
        "Team uses UTC. The team name is Café.",
        "--language",
        "en",
    ];
    assert_eq!(s.call(&share[..10], 2)["code"], "invalid_arguments");
    let mut non_english = share;
    non_english[9] = "团队使用 UTC。";
    non_english[11] = "zh";
    assert_eq!(s.call(&non_english, 2)["code"], "invalid_arguments");
    let preview = s.call(&share, 0);
    assert_eq!(preview["details"]["language"], "en");
    assert_eq!(preview["details"]["summary"], share[9]);
    assert_eq!(preview["details"]["body"], share[9]);
    let mut apply = share.to_vec();
    apply.extend([
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ]);
    let mut expired = apply.clone();
    expired[13] = "0.expired";
    assert_eq!(s.call(&expired, 3)["code"], "stale_preview");
    let mut changed = apply.clone();
    changed[9] = "Unreviewed text";
    assert_eq!(s.call(&changed, 3)["code"], "stale_preview");
    assert!(!s.project.join(".acf/knowledge").exists());
    let doc = s.call(&apply, 0);
    assert_eq!(s.call(&apply, 3)["code"], "stale_preview");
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
    assert!(header.contains(&format!("summary: \"{}\"", share[9])));
    assert_eq!(body, format!("\n{}\n", share[9]));
    assert!(!team.contains("private text"));
    assert_eq!(doc["search"]["source"], path);
    let query = ["memory", "search", "CAFÉ", "--scope", "project"];
    assert_eq!(s.call(&query, 0)["items"], serde_json::json!([]));
    assert_eq!(
        s.call(&["memory", "search", "Café", "--include-candidates"], 0)["items"],
        serde_json::json!([])
    );
    s.apply(&["node", "attach", "--source", path]);
    let registry = s.dir.path().join("data/registry.sqlite");
    let initial_registry = fs::read(&registry).unwrap();
    readiness("ready_to_query", Some(1));
    let hits = s.call(&query, 0);
    let context = |mode| {
        [
            "context",
            mode,
            "--goal",
            "Test UTC",
            "--project-memory",
            "CAFÉ",
            "--no-auto",
        ]
    };
    let built = s.call(&context("build"), 0);
    let selection = &built["capability_selection"];
    assert_eq!(selection["builtin_skill"]["state"], "disabled");
    let memory = &selection["project_memory"];
    assert_eq!(memory["state"], "explicit");
    assert_eq!(memory["items"], hits["items"]);
    assert_eq!(memory["selected"], 1);
    assert_eq!(memory["bytes"], hits["items"][0].to_string().len());
    assert_eq!(built["bundle"]["fragments"], serde_json::json!([]));
    let mut expected = memory.clone();
    expected.as_object_mut().unwrap().remove("items");
    let explained = s.call(&context("explain"), 0);
    assert_eq!(
        explained["capability_selection"]["project_memory"],
        expected
    );
    assert!(!explained.to_string().contains(share[9]));
    assert!(!explained.to_string().contains(path));
    let mut small = context("build").to_vec();
    small.extend(["--budget", "1"]);
    let limited = s.call(&small, 0);
    let memory = &limited["capability_selection"]["project_memory"];
    assert_eq!(memory["budget_deferred"], 1);
    assert_eq!(memory["bytes"], 0);
    assert_eq!(memory["items"], serde_json::json!([]));
    let ordinary = s.call(&["context", "build", "--goal", "UTC"], 0);
    assert_eq!(
        ordinary["capability_selection"]["project_memory"]["state"],
        "not_requested"
    );
    assert!(!ordinary.to_string().contains(path));
    assert_eq!(
        s.call(&["context", "build", "--goal", "UTC", "--path", path], 2)["code"],
        "invalid_path"
    );
    let page = s.call(&["context", "page", "--goal", "UTC", "--path", path], 0);
    assert_eq!(page["source_class"], "shared_candidate");
    assert_eq!(page["text"], team);
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        hits["items"][0],
        serde_json::json!({
            "path":path,"id":doc["id"],"title":share[5],"summary":share[9],
            "status":"candidate","revision":doc["revision"]
        })
    );
    assert_eq!(hits["skipped"], 0);
    assert_eq!(fs::read(&registry).unwrap(), initial_registry);
    assert_eq!(fs::read_to_string(s.project.join(path)).unwrap(), team);
    assert!(!s.dir.path().join("cache").exists());

    let other = s.dir.path().join("other");
    fs::create_dir(&other).unwrap();
    let external = s.dir.path().join("external");
    fs::create_dir(&external).unwrap();
    s.apply_at(&external, &["node", "attach", "--external"]);
    assert_eq!(s.at(&external, &query, 4)["code"], "not_granted");
    assert_eq!(
        s.at(&external, &context("build"), 0)["capability_selection"]["project_memory"]["reason"],
        "external_mount"
    );
    s.apply_at(&other, &["node", "init"]);
    fs::create_dir_all(other.join(path).parent().unwrap()).unwrap();
    fs::write(other.join(path), &team).unwrap();
    s.apply_at(&other, &["node", "attach", "--source", path]);
    let other_hits = s.at(&other, &query, 0);
    assert_eq!(other_hits["items"], serde_json::json!([]));
    assert_eq!(other_hits["skipped"], 1);
    let wrong_node = s.at(&other, &context("build"), 0);
    let memory = &wrong_node["capability_selection"]["project_memory"];
    assert_eq!(memory["skipped"], 1);
    assert_eq!(memory["items"], serde_json::json!([]));
    fs::copy(
        s.project.join(".acf/node.toml"),
        other.join(".acf/node.toml"),
    )
    .unwrap();
    assert_eq!(s.at(&other, &query, 3)["code"], "mount_conflict");
    assert_eq!(
        s.at(&other, &context("explain"), 3)["code"],
        "mount_conflict"
    );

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
    fs::create_dir_all(clone.join(path).parent().unwrap()).unwrap();
    fs::write(clone.join(path), &team).unwrap();
    assert_eq!(s.at(&clone, &query, 0)["items"], serde_json::json!([]));
    s.apply_at(&clone, &["node", "attach", "--source", path]);
    assert_eq!(s.at(&clone, &query, 0), hits);
    assert!(!clone.join(".acf/local").exists());
    let clone_status = s.at(&clone, &["status"], 0);
    let scope = &clone_status["mount"]["scope"];
    let node = scope["node_id"].as_str().unwrap();
    let mount = scope["mount_id"].as_str().unwrap();
    assert!(
        !s.dir
            .path()
            .join(format!("data/nodes/{node}/mounts/{mount}/state.sqlite"))
            .exists()
    );

    let route =
        format!("schema_version = 1\n[[route]]\ngoal_contains = 'UTC'\nsource = '{path}'\n");
    s.file(".acf/routes.toml", &route);
    s.apply(&[
        "node",
        "attach",
        "--source",
        path,
        "--source",
        ".acf/routes.toml",
    ]);
    let routed = s.call(&["context", "build", "--goal", "UTC"], 0);
    assert_eq!(routed["routes"], serde_json::json!({}));
    assert!(!routed.to_string().contains(path));
    s.file(".acf/routes.toml", &(route + "required = true\n"));
    assert_eq!(
        s.call(&["context", "explain", "--goal", "UTC"], 1)["code"],
        "invalid_routes"
    );
    s.apply(&["node", "attach"]);
    assert_eq!(s.call(&query, 0)["items"], serde_json::json!([]));
    assert_eq!(
        s.call(&["context", "page", "--goal", "UTC", "--path", path], 4)["code"],
        "not_granted"
    );
    let revoked = s.call(&context("build"), 0);
    readiness("no_exact_grants", Some(0));
    assert_eq!(
        revoked["capability_selection"]["project_memory"]["reason"],
        "no_exact_grants"
    );
    assert!(!revoked.to_string().contains(path));
    assert_eq!(s.at(&clone, &query, 0), hits);
    s.apply(&["node", "detach"]);
    assert_eq!(s.call(&query, 1)["code"], "not_attached");
    assert_eq!(fs::read_to_string(s.project.join(path)).unwrap(), team);
}

#[cfg(target_os = "linux")]
#[test]
fn project_search_skips_invalid_and_unsafe_notes_and_bounds_results() {
    let s = Sandbox::new();
    s.apply(&["node", "init"]);
    s.apply(&["node", "attach"]);
    let shared = s.apply(&[
        "memory",
        "share-new",
        "--kind",
        "fact",
        "--title",
        "Search fixture",
        "--keywords",
        "SearchFixture",
        "--body",
        "Searchable body.",
        "--language",
        "en",
    ]);
    let original = shared["path"].as_str().unwrap();
    let text = fs::read_to_string(s.project.join(original)).unwrap();
    let query = ["memory", "search", "searchable", "--scope", "project"];
    let folder = ".acf/knowledge/facts";
    let duplicate = format!("{folder}/duplicate.md");
    let unsafe_link = format!("{folder}/link.md");
    let hard_link = format!("{folder}/hard.md");
    let oversized = format!("{folder}/oversized.md");
    let invalid = format!("{folder}/invalid.md");
    let ignored = format!("{folder}/ungranted.md");
    s.file(&duplicate, &text.replace("Searchable", "Different"));
    s.file(&ignored, &text);
    s.file(
        &invalid,
        &text.replace("schema_version: 1", "schema_version: 2"),
    );
    let mut attach = vec!["node", "attach", "--source", original];
    for path in [&duplicate, &unsafe_link, &hard_link, &oversized, &invalid] {
        attach.extend(["--source", path]);
    }
    for path in [&unsafe_link, &hard_link, &oversized] {
        s.file(path, &text);
    }
    s.apply(&attach);
    s.file(&oversized, &"x".repeat(129 * 1024));
    let outside = s.dir.path().join("outside.md");
    fs::write(&outside, &text).unwrap();
    for path in [&unsafe_link, &hard_link] {
        fs::remove_file(s.project.join(path)).unwrap();
    }
    std::os::unix::fs::symlink(&outside, s.project.join(&unsafe_link)).unwrap();
    fs::hard_link(&outside, s.project.join(&hard_link)).unwrap();
    let result = s.call(&query, 0);
    assert_eq!(result["skipped"], 6);
    assert_eq!(result["items"], serde_json::json!([]));
    assert_eq!(result["truncated"], false);
    assert_eq!(fs::read_to_string(&outside).unwrap(), text);

    let original_id = shared["id"].as_str().unwrap();
    let paths: Vec<_> = (0..17).map(|i| format!("{folder}/result-{i}.md")).collect();
    let mut attach = vec!["node", "attach"];
    for (i, path) in paths.iter().enumerate() {
        s.file(
            path,
            &text.replace(
                original_id,
                &uuid::Uuid::from_u128(100 + i as u128).to_string(),
            ),
        );
        attach.extend(["--source", path]);
    }
    s.apply(&attach);
    let result = s.call(&query, 0);
    assert_eq!(result["items"].as_array().unwrap().len(), 16);
    assert_eq!(result["truncated"], true);
    assert_eq!(result["skipped"], 0);
    assert!(!s.dir.path().join("cache").exists());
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
fn two_reviewed_next_step_amendments_cannot_overwrite_each_other() {
    let s = Sandbox::new();
    s.file("README.md", "Build instructions");
    s.call(&["init", "--yes"], 0);
    let binding = s.call(&["overview", "--host-binding"], 0);
    let binding = binding["binding"].as_str().unwrap();
    let task = s.apply(&[
        "task",
        "start",
        "--expect-host-binding",
        binding,
        "--event",
        "01234567-89ab-4def-8123-0123456789ab",
        "--goal",
        "Check the build",
        "--source",
        "README.md",
    ]);
    let id = task["task_id"].as_str().unwrap();
    let plans = ["Review empty input", "Review limits"].map(|next| {
        let args = [
            "task",
            "amend-next",
            "--task",
            id,
            "--expected",
            "1",
            "--add-next",
            next,
            "--expect-host-binding",
            binding,
        ];
        let plan = s.call(&args, 0);
        assert_eq!(plan["applied"], false);
        (next, args, plan)
    });
    let children = plans.map(|(next, args, plan)| {
        let child = s
            .command_at(&s.project)
            .arg("--json")
            .args(args)
            .args(["--apply", plan["preview_token"].as_str().unwrap(), "--yes"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        (next, child)
    });
    let mut winner = None;
    let mut conflicts = 0;
    for (next, child) in children {
        let output = child.wait_with_output().unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        if output.status.success() {
            assert_eq!(reply["ok"], true);
            assert_eq!(reply["data"]["status"], "updated");
            assert_eq!(reply["data"]["revision"], 2);
            assert_eq!(reply["data"]["task_id"], id);
            assert!(winner.replace(next).is_none());
        } else {
            assert_eq!(output.status.code(), Some(3));
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["error"]["code"], "revision_conflict");
            conflicts += 1;
        }
    }
    assert_eq!(conflicts, 1);
    let record = s.call(&["task", "resume", id], 0);
    assert_eq!(record["record"]["revision"], 2);
    assert_eq!(
        record["record"]["next_actions"],
        serde_json::json!([winner.unwrap()])
    );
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
        "--language",
        "en",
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
        "--language",
        "en",
    ];
    assert_eq!(s.call(&args[..8], 2)["code"], "invalid_arguments");
    let mut undeclared_english = args;
    undeclared_english[9] = "zh";
    assert_eq!(s.call(&undeclared_english, 2)["code"], "invalid_arguments");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let preview = s.call(&args, 0);
    let details = &preview["details"];
    assert_eq!(details["language"], "en");
    assert_eq!(details["title"], "Quoted: \"UTC\"");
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

    // A compatible reader does not prevent review, but the commit needs an
    // exclusive write handle. Run the writer in a separate process via call().
    use std::io::Read;
    let mut reader = fs::File::open(&file).unwrap();
    assert_eq!(s.call(&args, 0)["details"], *details);
    let blocked = s.call(&apply, 1);
    assert_eq!(blocked["code"], "filesystem");
    // ERROR_SHARING_VIOLATION; don't depend on the localized Windows error text.
    assert!(
        blocked["message"]
            .as_str()
            .unwrap()
            .ends_with("(os error 32)"),
        "{blocked}"
    );
    let mut while_locked = String::new();
    reader.read_to_string(&mut while_locked).unwrap();
    assert_eq!(while_locked, original);
    drop(reader);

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
                "--language",
                "en",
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
fn windows_shared_update_preserves_legacy_crlf_candidate() {
    let s = Sandbox::new();
    s.apply(&["node", "init"]);
    s.apply(&["node", "attach"]);
    let created = s.apply(&[
        "memory",
        "share-new",
        "--kind",
        "decision",
        "--title",
        "Keep UTC",
        "--keywords",
        "KeepUtc",
        "--body",
        "Original candidate.",
        "--language",
        "en",
    ]);
    let path = created["path"].as_str().unwrap();
    let file = s.project.join(path);
    let generated = fs::read_to_string(&file).unwrap();
    // Legacy candidates omit summary. Write the old format with CRLF, as a
    // Windows editor would, before asking the production CLI to update it.
    let legacy = generated
        .replace("summary: \"Original candidate.\"\n", "")
        .replace('\n', "\r\n");
    assert!(!legacy.contains("summary: "));
    s.file(path, &legacy);
    let body = "Review complete.\r\n\r\nContinue using UTC.";
    let args = [
        "memory",
        "share-update",
        "--path",
        path,
        "--expected",
        "1",
        "--body",
        body,
        "--language",
        "en",
    ];
    let preview = s.call(&args, 0);
    assert_eq!(preview["details"]["before"], "Original candidate.");
    assert_eq!(preview["details"]["after"], body);
    assert_eq!(preview["details"]["title"], "Keep UTC");
    assert_eq!(fs::read_to_string(&file).unwrap(), legacy);
    let mut apply = args.to_vec();
    apply.extend([
        "--apply",
        preview["preview_token"].as_str().unwrap(),
        "--yes",
    ]);
    let updated = s.call(&apply, 0);
    assert_eq!(updated["id"], created["id"]);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["path"], path);
    let written = fs::read_to_string(&file).unwrap();
    let (header, written_body) = written.split_once("\r\n---\r\n\r\n").unwrap();
    let (legacy_header, _) = legacy.split_once("\r\n---\r\n\r\n").unwrap();
    assert_eq!(written_body, format!("{body}\r\n"));
    assert!(!written.replace("\r\n", "").contains(['\r', '\n']));
    assert_eq!(header.matches("summary: ").count(), 1);
    assert!(header.contains("\r\nsummary: \"Review complete. Continue using UTC.\"\r\n"));
    let unchanged = |header: &str| {
        header
            .split("\r\n")
            .filter(|line| {
                !["updated_at: ", "revision: ", "summary: "]
                    .iter()
                    .any(|key| line.starts_with(key))
            })
            .collect::<Vec<_>>()
            .join("\r\n")
    };
    assert_eq!(unchanged(header), unchanged(legacy_header));
    assert_eq!(s.call(&apply, 3)["code"], "revision_conflict");
    assert_eq!(fs::read_to_string(&file).unwrap(), written);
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
