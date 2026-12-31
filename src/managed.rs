//! Explicit managed installation operations. Never open project state.
use acf_core::{Result, err};
use acf_runtime::{Migration, MigrationStatus, UserResources};
use clap::Args;
use serde_json::{Value, json};
use std::{
    env,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

#[derive(Args)]
pub(crate) struct UpdateArgs {
    /// Manage separate user consent for recurring signed-release notices (on requires --yes)
    #[arg(long,value_parser=["status","on","off"],conflicts_with_all=["check","online","from","rollback","rehearsal","install_root","to","commit"])]
    reminders: Option<String>,
    /// Allow one read-only query to official GitHub Releases. No asset download.
    #[arg(long, conflicts_with_all=["from","rollback","yes","rehearsal","install_root","to","commit"])]
    check: bool,
    /// Download and install a verified official release for this managed installation
    #[arg(long, requires="yes", conflicts_with_all=["check","from","rollback","rehearsal","install_root","to","commit"])]
    online: bool,
    /// Directory containing the local archive, release.json and its Sigstore bundle
    #[arg(long, requires_all=["to","commit","yes"], conflicts_with="rollback")]
    from: Option<PathBuf>,
    /// Expected Cargo version, obtained independently of the download
    #[arg(long, requires = "from")]
    to: Option<String>,
    /// Expected full tag commit (or explicit rehearsal run head SHA)
    #[arg(long, requires = "from")]
    commit: Option<String>,
    /// First installation only: an absolute NEW directory under a private local parent
    #[arg(long, requires = "from")]
    install_root: Option<PathBuf>,
    /// Also approve copying legacy default user data after a successful managed upgrade
    #[arg(long, requires="yes", conflicts_with_all=["check","rollback","reminders","rehearsal","install_root"])]
    migrate_data: bool,
    /// Restore the retained previous generation, offline
    #[arg(long, requires = "yes")]
    rollback: bool,
    /// Require main workflow provenance instead of a release tag (dedicated rehearsal roots only)
    #[arg(long)]
    rehearsal: bool,
    /// Explicitly approve changing the managed installation
    #[arg(long)]
    yes: bool,
}
fn failure(s: impl Into<String>) -> acf_core::Error {
    err("managed_update_failed", s)
}
fn trusted_tool(name: &str, excluded: &[PathBuf]) -> Result<PathBuf> {
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute()).filter_map(|p|p.join(name).canonicalize().ok())
        .find(|p| p.is_file() && !excluded.iter().any(|d|p.starts_with(d)))
        .ok_or_else(|| failure(format!("Trusted {name} required on an absolute PATH outside the working directory and bundle")))
}

pub(crate) fn execute(a: UpdateArgs, project: &std::path::Path) -> Result<Value> {
    if let Some(mode) = a.reminders.as_deref() {
        return crate::notices::settings(mode, a.yes, project);
    }
    if a.check {
        return Ok(super::update::check()?.report(false));
    }
    if !a.yes || (!a.online && !a.rollback && a.from.is_none()) {
        return Err(err(
            "invalid_arguments",
            "Use acf update --check for discovery, or explicitly approve --online, --from, or --rollback with --yes",
        ));
    }
    let exe = env::current_exe().map_err(|_| failure("Cannot locate the running executable"))?;
    let (root, action) = if let Some(p) = &a.install_root {
        if !p.is_absolute() || p.symlink_metadata().is_ok() {
            return Err(failure("Initial install requires a NEW absolute root"));
        }
        (p.clone(), "install")
    } else {
        let error = || {
            err(
                "unmanaged_install",
                "Not a managed ACF installation; use the original installer (no files changed)",
            )
        };
        let generation = exe.parent().ok_or_else(error)?;
        let versions = generation.parent().ok_or_else(error)?;
        let root = versions.parent().ok_or_else(error)?;
        if versions.file_name() != Some("versions".as_ref())
            || generation.file_name() != Some(super::VERSION.as_ref())
            || !root.join("receipt.json").is_file()
        {
            return Err(error());
        }
        (
            root.to_owned(),
            if a.online {
                "online"
            } else if a.rollback {
                "rollback"
            } else {
                "upgrade"
            },
        )
    };
    let location = Location { root, exe };
    if a.online {
        // Authenticate the running generation and release-mode receipt BEFORE discovery.
        // Check again under the mutation lock after discovery to reject stale invocations.
        location.run(&a, "preflight", None)?;
        let check = super::update::check()?;
        let Some(next) = check.newer() else {
            let mut report = check.report(false);
            if a.migrate_data {
                report["data_migration"] = json!({"status":"no_upgrade"});
            }
            return Ok(report);
        };
        let review = a.migrate_data.then(Migration::preview);
        location.run(&a, "online", Some(&next.to_string()))?;
        return Ok(after_update(check.report(true), review));
    }
    let review = a.migrate_data.then(Migration::preview);
    location.run(&a, action, a.to.as_deref())?;
    let mut report = json!({"status":match action {"install"=>"installed","rollback"=>"rolledBack",_=>"upgraded"}});
    if action == "install" && !a.rehearsal {
        report["user_resources"] =
            if env::var_os("ACF_DATA_HOME").is_some() || env::var_os("ACF_CACHE_HOME").is_some() {
                json!({"status":"custom_paths"})
            } else {
                match UserResources::locate()
                    .ok_or_else(|| err("invalid_root", "Platform home unavailable"))
                    .and_then(|paths| {
                        paths.init()?;
                        Ok(paths)
                    }) {
                    Ok(paths) => json!({"status":"ready", "user":paths}),
                    Err(e) => json!({"status":"blocked", "code":e.code, "message":e.message}),
                }
            };
    }
    Ok(after_update(report, review))
}

fn after_update(mut report: Value, review: Option<Result<MigrationStatus>>) -> Value {
    if let Some(review) = review {
        let result = match review {
            Ok(MigrationStatus::Ready { preview_token, .. }) => Migration::apply(&preview_token),
            other => other,
        };
        report["data_migration"] = match result {
            Ok(result) => json!(result),
            Err(e) => json!({"status":"blocked", "code":e.code, "message":e.message}),
        };
    }
    report
}

struct Location {
    root: PathBuf,
    exe: PathBuf,
}
impl Location {
    fn run(&self, a: &UpdateArgs, action: &str, version: Option<&str>) -> Result<()> {
        let mut excluded = vec![
            env::current_dir()
                .and_then(|d| d.canonicalize())
                .map_err(|_| failure("Cannot resolve working directory"))?,
        ];
        let bundle = a
            .from
            .as_ref()
            .map(|p| {
                p.canonicalize()
                    .map_err(|_| failure("Cannot locate local bundle"))
            })
            .transpose()?;
        if let Some(p) = &bundle {
            excluded.push(p.clone());
        }
        let py = trusted_tool(
            if cfg!(windows) {
                "python.exe"
            } else {
                "python3"
            },
            &excluded,
        )?;
        let mut cmd = Command::new(&py);
        cmd.current_dir(
            py.parent()
                .ok_or_else(|| failure("Invalid trusted Python path"))?,
        );
        // Load only code compiled into this trusted executable. -I excludes user and cwd modules;
        // stdin avoids Windows command-line length limits. Do not run installers from the download.
        cmd.args(["-I","-B","-c","import sys; ns={'__name__':'acf_managed'}; exec(sys.stdin.buffer.read(),ns); ns['managed_main'](ns['verify'],ns['official_snapshot'],ns['OfficialUnavailable'])",action,"--root"]).arg(&self.root);
        if action != "install" {
            cmd.arg("--running").arg(&self.exe);
        }
        if a.rehearsal {
            cmd.arg("--rehearsal");
        }
        if let Some(p) = bundle {
            cmd.arg("--bundle")
                .arg(p)
                .arg("--commit")
                .arg(a.commit.as_ref().unwrap());
        }
        if let Some(v) = version {
            let gh = trusted_tool(if cfg!(windows) { "gh.exe" } else { "gh" }, &excluded)?;
            cmd.arg("--version").arg(v).arg("--gh").arg(gh);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| failure("Could not start trusted Python"))?;
        let code = concat!(
            include_str!("../scripts/verify_release.py"),
            "\n",
            include_str!("managed.py"),
            "\n",
            include_str!("official.py")
        );
        let sent = child.stdin.take().unwrap().write_all(code.as_bytes());
        let out = child
            .wait_with_output()
            .map_err(|_| failure("Could not wait for installer"))?;
        if !out.status.success() || sent.is_err() {
            let msg = String::from_utf8_lossy(&out.stderr);
            let message = msg
                .lines()
                .last()
                .unwrap_or("Managed operation failed")
                .to_owned();
            return Err(if action == "online" && out.status.code() == Some(75) {
                err("update_unavailable", message)
            } else {
                failure(message)
            });
        }
        Ok(())
    }
}
