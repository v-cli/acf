//! Explicit operations on a dedicated installation. No App, project config or ACF storage access.
use acf_core::{Result, err};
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
    /// Allow one read-only query to official GitHub Releases. No asset download.
    #[arg(long, conflicts_with_all=["from","rollback","yes","rehearsal","install_root","to","commit"])]
    check: bool,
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

pub(crate) fn execute(a: UpdateArgs) -> Result<Value> {
    if a.check {
        return super::update::check();
    }
    if !a.yes || (!a.rollback && a.from.is_none()) {
        return Err(err(
            "invalid_arguments",
            "Use acf update --check for discovery, or explicitly approve a signed --from or --rollback operation with --yes",
        ));
    }
    let exe = env::current_exe().map_err(|_| failure("Cannot locate the running executable"))?;
    let (root, action) = if let Some(p) = a.install_root {
        if !p.is_absolute() || p.symlink_metadata().is_ok() {
            return Err(failure("Initial install requires a NEW absolute root"));
        }
        (p, "install")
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
            if a.rollback { "rollback" } else { "upgrade" },
        )
    };
    let mut excluded = vec![
        env::current_dir()
            .and_then(|d| d.canonicalize())
            .map_err(|_| failure("Cannot resolve working directory"))?,
    ];
    let bundle = a
        .from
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
    cmd.args(["-I","-B","-c","import sys; ns={'__name__':'acf_managed'}; exec(sys.stdin.buffer.read(),ns); ns['managed_main'](ns['verify'])",action,"--root"]).arg(&root);
    if action != "install" {
        cmd.arg("--running").arg(exe);
    }
    if a.rehearsal {
        cmd.arg("--rehearsal");
    }
    if let Some(p) = bundle {
        let gh = trusted_tool(if cfg!(windows) { "gh.exe" } else { "gh" }, &excluded)?;
        cmd.arg("--bundle")
            .arg(p)
            .arg("--version")
            .arg(a.to.unwrap())
            .arg("--commit")
            .arg(a.commit.unwrap())
            .arg("--gh")
            .arg(gh);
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
        include_str!("managed.py")
    );
    let sent = child.stdin.take().unwrap().write_all(code.as_bytes());
    let out = child
        .wait_with_output()
        .map_err(|_| failure("Could not wait for installer"))?;
    if !out.status.success() || sent.is_err() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(failure(
            msg.lines()
                .last()
                .unwrap_or("Managed operation failed")
                .to_string(),
        ));
    }
    Ok(
        json!({"status":match action {"install"=>"installed","rollback"=>"rolledBack",_=>"upgraded"}}),
    )
}
