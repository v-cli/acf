//! Stable entry point for an explicitly managed installation only.
use std::{
    env,
    fs::File,
    io::{self, Read},
    process::{Command, ExitCode},
};

fn run() -> io::Result<i32> {
    let exe = env::current_exe()?;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid ACF managed installation",
        )
    };
    let root = exe.parent().and_then(|p| p.parent()).ok_or_else(invalid)?;
    let mut text = String::new();
    File::open(root.join("active"))?
        .take(513)
        .read_to_string(&mut text)?;
    let v = text.lines().next().ok_or_else(invalid)?;
    if text.len() > 512
        || v.len() > 128
        || !v.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || v.ends_with('.')
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        return Err(invalid());
    }
    let mut cmd = Command::new(
        root.join("versions")
            .join(v)
            .join(format!("acf{}", env::consts::EXE_SUFFIX)),
    );
    cmd.args(env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec())
    }
    #[cfg(windows)]
    {
        Ok(cmd.status()?.code().unwrap_or(1))
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("acf launcher: {e}");
            ExitCode::FAILURE
        }
    }
}
