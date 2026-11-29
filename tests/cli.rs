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
    fn at(&self, p: &Path, args: &[&str], code: i32) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_acf"))
            .current_dir(p)
            .env("ACF_DATA_HOME", self.dir.path().join("data"))
            .env("ACF_CACHE_HOME", self.dir.path().join("cache"))
            .args(["--json"])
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
        (&["node"][..], "Create a project declaration"),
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
    let report = s.apply(&[
        "run",
        "export",
        r["run_id"].as_str().unwrap(),
        "--keywords",
        "ReviewResult",
        "--summary",
        "Approved summary only",
    ]);
    let exported = fs::read_to_string(s.project.join(report["path"].as_str().unwrap())).unwrap();
    assert!(exported.contains("source_revision: 1"));
    assert!(exported.contains("Approved summary only"));
    assert!(!exported.contains("checked colour"));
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
    assert!(team.contains("status: candidate"));
    assert!(team.contains("Team uses UTC."));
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
    use std::os::unix::fs::symlink;
    let s = Sandbox::new();
    s.file("README.md", "inputs");
    symlink(s.project.join("README.md"), s.project.join("linked.md")).unwrap();
    s.call(
        &["node", "attach", "--external", "--source", "linked.md"],
        1,
    );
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
