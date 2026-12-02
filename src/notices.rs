//! Optional interactive advisory. The foreground never waits for network or invokes Python/gh.
use crate::{VERSION, update};
use acf_core::{Result, err};
use acf_runtime::{NoticeRow, NoticeStore};
use semver::Version;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const WORKER: &str = "--acf-internal-release-notice-v1";
const DAY: i64 = 86_400;
const HOUR: i64 = 3600;
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn suppressed() -> bool {
    env::var_os("CI").is_some()
        || env::var_os("VCLI_NO_UPDATE_CHECK").is_some_and(|v| !v.is_empty() && v != "0")
        || env::var_os("ACF_DATA_HOME").is_some()
        || env::var_os("ACF_CACHE_HOME").is_some()
}

pub fn settings(mode: &str, yes: bool, project: &Path) -> Result<Value> {
    if mode == "on" && !yes {
        return Err(err(
            "approval_required",
            "Enabling recurring anonymous release checks requires --reminders on --yes",
        ));
    }
    let store = NoticeStore::locate()?;
    match mode {
        "on" => {
            if !store.outside(project) || !store.outside(Path::new(".")) {
                return Err(err(
                    "invalid_root",
                    "Enable notices from a working directory and project disjoint from the OS user notice store",
                ));
            }
            store.configure(true)?;
        }
        "off" => store.configure(false)?,
        "status" => (),
        _ => unreachable!(),
    }
    Ok(json!({"remindersEnabled":store.enabled()?,"scope":"user","installsUpdates":false}))
}

fn age(time: i64, stamp: i64) -> Option<i64> {
    (stamp > 0 && stamp <= time).then(|| time - stamp)
}
fn advisory(row: &NoticeRow, time: i64) -> (Option<Version>, bool) {
    let current = Version::parse(VERSION).expect("Cargo SemVer");
    let latest = row
        .latest
        .as_deref()
        .filter(|v| v.len() <= 128)
        .and_then(|s| Version::parse(s).ok())
        .filter(|v| {
            v.cmp_precedence(&current).is_gt() && (!current.pre.is_empty() || v.pre.is_empty())
        });
    let valid = row.latest.is_none() || latest.is_some();
    let since = age(time, row.checked);
    let due = !(valid && since.is_some_and(|t| t < DAY))
        && !age(time, row.attempt).is_some_and(|t| t < HOUR);
    (latest.filter(|_| since.is_some_and(|t| t < 7 * DAY)), due)
}

// For wording only; never an authorization check. Skip links/special and oversized files.
fn managed_hint() -> Option<bool> {
    let exe = env::current_exe().ok()?;
    let generation = exe.parent()?;
    let versions = generation.parent()?;
    if generation.file_name()? != VERSION || versions.file_name()? != "versions" {
        return None;
    }
    let p = versions.parent()?.join("receipt.json");
    let meta = p.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let mut raw = Vec::new();
    fs::File::open(p)
        .ok()?
        .take(4097)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > 4096 {
        return None;
    }
    let r: Value = serde_json::from_slice(&raw).ok()?;
    Some(r["product"] == "acf" && r["rehearsal"] == false)
}

pub fn startup(project: &Path) {
    if suppressed()
        || !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal())
    {
        return;
    }
    let _ = try_startup(project); // No advisory failures change business output or exit status.
}
fn try_startup(project: &Path) -> Result<()> {
    let store = NoticeStore::locate()?;
    if !store.outside(project) || !store.outside(Path::new(".")) {
        return Ok(());
    }
    let Some(row) = store.observe(VERSION)? else {
        return Ok(());
    };
    let time = now();
    let (latest, due) = advisory(&row, time);
    if let Some(v) = latest {
        let how = if managed_hint() == Some(true) {
            "run acf update --online --yes to install"
        } else {
            "use your original installer to update"
        };
        let _ = writeln!(
            io::stderr().lock(),
            "ACF {v} available (current {VERSION}); {how}."
        );
    }
    if due && let Some(ticket) = store.reserve(VERSION, &row, time)? {
        spawn(store.dir(), ticket).map_err(|e| err("notice_worker", e.to_string()))?;
    }
    Ok(())
}
fn isolated(cmd: &mut Command) {
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::UI::Shell::FOLDERID_Windows;
        if let Some(root) = dirs_sys::known_folder(FOLDERID_Windows) {
            cmd.env("SystemRoot", &root).env("WINDIR", root);
        }
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
}
fn spawn(dir: &Path, ticket: Uuid) -> io::Result<()> {
    let mut cmd = Command::new(env::current_exe()?);
    isolated(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        for k in ["HOME", "XDG_DATA_HOME"] {
            if let Some(p) = env::var_os(k) {
                cmd.env(k, p);
            }
        }
    }
    let mut child = cmd
        .current_dir(dir)
        .arg(WORKER)
        .arg(ticket.to_string())
        .spawn()?;
    thread::Builder::new()
        .name("acf-notice-reap".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}

// Never execute a binary or DLL from the project, the release, or its caller's PATH.
#[cfg(unix)]
fn tools() -> Option<(PathBuf, PathBuf)> {
    let find = |name: &str| {
        ["/usr/bin", "/usr/local/bin"]
            .iter()
            .map(|d| Path::new(d).join(name))
            .find(|p| p.is_file())
    };
    Some((find("python3")?, find("gh")?))
}
#[cfg(windows)]
fn tools() -> Option<(PathBuf, PathBuf)> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles};
    let programs = dirs_sys::known_folder(FOLDERID_ProgramFiles)?;
    let gh = programs.join("GitHub CLI/gh.exe");
    if !gh.is_file() {
        return None;
    }
    let local = dirs_sys::known_folder(FOLDERID_LocalAppData)?.join("Programs/Python");
    for base in [programs, local] {
        if let Ok(entries) = base.read_dir() {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.strip_prefix("Python"))
                    .is_some_and(|s| {
                        s.trim().starts_with('3')
                            && s.trim().chars().all(|c| c.is_ascii_digit() || c == '.')
                    })
                {
                    let py = entry.path().join("python.exe");
                    if py.is_file() {
                        return Some((py, gh));
                    }
                }
            }
        }
    }
    None
}
fn verify(dir: &Path, v: &Version) -> io::Result<()> {
    let (py, gh) = tools().ok_or_else(|| io::Error::other("no trusted notice verifier"))?;
    let tmp = tempfile::tempdir_in(dir)?;
    let mut cmd = Command::new(py);
    isolated(&mut cmd);
    for k in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "GH_CONFIG_DIR",
        "TMPDIR",
        "TEMP",
        "TMP",
    ] {
        cmd.env(k, tmp.path());
    }
    let code = concat!(
        "__name__='acf_notice'\n",
        include_str!("../scripts/verify_release.py"),
        "\n",
        include_str!("official.py"),
        "\nimport sys\nnotice_manifest(Path.cwd(),sys.argv[1],sys.argv[2],sys.argv[3],sys.argv[4],verified_manifest)\n"
    );
    let target = if cfg!(windows) {
        "x86_64-pc-windows-msvc"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let mut child = cmd
        .current_dir(tmp.path())
        .env("NO_PROXY", "*")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .args(["-I", "-B", "-c", code, &v.to_string(), VERSION, target])
        .arg(gh)
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other("no verified release"))
            };
        }
        if start.elapsed() >= Duration::from_secs(25) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("verification timed out"));
        }
        thread::sleep(Duration::from_millis(60));
    }
}
fn refresh(ticket: Uuid) -> Result<()> {
    if suppressed()
        || !cfg!(all(
            target_arch = "x86_64",
            any(
                all(windows, target_env = "msvc"),
                all(target_os = "linux", target_env = "gnu")
            )
        ))
    {
        return Ok(());
    }
    let store = NoticeStore::locate()?;
    if !store.claim(VERSION, ticket, now())? {
        return Ok(());
    }
    let check = update::check()?;
    let candidate = check.newer().map(ToString::to_string);
    if let Some(v) = check.newer() {
        if v.to_string().len() > 128 || !store.is_claimed(VERSION, ticket)? {
            return Ok(());
        }
        verify(store.dir(), v).map_err(|e| err("notice_verify", e.to_string()))?;
    }
    store.finish(VERSION, ticket, now(), candidate.as_deref())
}
pub fn worker_entry() -> bool {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(WORKER.as_ref()) {
        return false;
    }
    if let Some(ticket) = args.next().and_then(|v| v.to_str()?.parse().ok())
        && args.next().is_none()
    {
        let _ = refresh(ticket);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ttl_backoff_and_invalid_data() {
        let mut row = NoticeRow {
            checked: 100,
            attempt: 100,
            latest: Some("99.0.0".into()),
        };
        assert_eq!(
            advisory(&row, 101),
            (Some("99.0.0".parse().unwrap()), false)
        );
        assert_eq!(
            advisory(&row, 100 + DAY),
            (Some("99.0.0".parse().unwrap()), true)
        );
        assert_eq!(advisory(&row, 100 + 7 * DAY), (None, true));
        assert_eq!(advisory(&row, 99), (None, true));
        row.latest = Some("99.0.0\nBad notice".into());
        assert_eq!(advisory(&row, 101), (None, false));
        assert_eq!(advisory(&row, 100 + HOUR), (None, true));
        row.latest = None;
        assert_eq!(advisory(&row, 100 + DAY - 1), (None, false));
    }
}
