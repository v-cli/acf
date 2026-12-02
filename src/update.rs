//! Explicit, read-only release discovery. Never consume a URL from a release or the environment.
use acf_core::{Result, err};
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use ureq::Agent;

const RELEASES: &str = "https://api.github.com/repos/v-cli/acf/releases";
const PAGE_SIZE: usize = 30;
const MAX_PAGES: usize = 10;
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const BUDGET: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn consider(best: &mut Option<Version>, current: &Version, r: Release) {
    if r.draft || (current.pre.is_empty() && r.prerelease) {
        return;
    }
    let Some(v) = r
        .tag_name
        .strip_prefix('v')
        .and_then(|s| Version::parse(s).ok())
    else {
        return;
    };
    if current.pre.is_empty() && !v.pre.is_empty() {
        return;
    }
    if best
        .as_ref()
        .is_none_or(|old| v.cmp_precedence(old).is_gt())
    {
        *best = Some(v);
    }
}

fn transport_error(e: ureq::Error) -> acf_core::Error {
    match e {
        ureq::Error::Timeout(_) => err("update_unavailable", "Official release check timed out"),
        ureq::Error::BodyExceedsLimit(_) => err(
            "update_check_failed",
            "Release metadata exceeded size limit",
        ),
        _ => err(
            "update_unavailable",
            "Could not read official release metadata",
        ),
    }
}

// Only the unit tests pass a different endpoint; the installed CLI has no source override.
fn discover(current: &Version, endpoint: &str) -> Result<Option<Version>> {
    let deadline = Instant::now() + BUDGET;
    let agent: Agent = Agent::config_builder()
        .user_agent(concat!("acf/", env!("CARGO_PKG_VERSION")))
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(3)))
        .build()
        .into();
    let mut best = None;
    for page in 1..=MAX_PAGES {
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| err("update_unavailable", "Official release check timed out"))?;
        let mut response = agent
            .get(format!("{endpoint}?per_page={PAGE_SIZE}&page={page}"))
            .header("Accept", "application/vnd.github+json")
            .config()
            .timeout_global(Some(left))
            .build()
            .call()
            .map_err(transport_error)?;
        let status = response.status().as_u16();
        if status != 200 {
            let code = if matches!(status, 403 | 408 | 429 | 500..=599) {
                "update_unavailable"
            } else {
                "update_check_failed"
            };
            return Err(err(
                code,
                format!("Official release service returned HTTP {status}"),
            ));
        }
        let data = response
            .body_mut()
            .with_config()
            .limit(MAX_BYTES)
            .read_to_vec()
            .map_err(transport_error)?;
        let releases: Vec<Release> = serde_json::from_slice(&data)
            .map_err(|_| err("update_check_failed", "Invalid release metadata"))?;
        if releases.len() > PAGE_SIZE {
            return Err(err("update_check_failed", "Invalid release page length"));
        }
        let done = releases.len() < PAGE_SIZE;
        for r in releases {
            consider(&mut best, current, r);
        }
        if done {
            return Ok(best);
        }
    }
    Err(err(
        "update_check_failed",
        "Release listing exceeds scan limit; latest version unknown",
    ))
}

pub(super) struct Check {
    current: Version,
    latest: Option<Version>,
}

impl Check {
    pub(super) fn newer(&self) -> Option<&Version> {
        self.latest
            .as_ref()
            .filter(|v| v.cmp_precedence(&self.current).is_gt())
    }
    pub(super) fn report(&self, installed: bool) -> Value {
        let status = if installed {
            "upgraded"
        } else if self.newer().is_some() {
            "updateAvailable"
        } else if self.latest.is_none() {
            "noEligibleRelease"
        } else {
            "upToDate"
        };
        json!({"current":self.current.to_string(),"latest":self.latest.as_ref().map(ToString::to_string),
            "channel":if self.current.pre.is_empty(){"stable"}else{"preview"},"source":"github","status":status,"installed":installed})
    }
}

pub(super) fn check() -> Result<Check> {
    let current = Version::parse(super::VERSION).expect("Cargo package SemVer");
    let latest = discover(&current, RELEASES)?;
    Ok(Check { current, latest })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    // Exercise the real HTTP client using loopback, not a public release or process-wide overrides.
    fn fixture(version: &str, replies: Vec<(u16, String)>) -> Result<Value> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/releases", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            // A regression that stops scanning early should fail, not hang CI in accept().
            let deadline = Instant::now() + BUDGET + Duration::from_secs(2);
            listener.set_nonblocking(true).unwrap();
            for (i, (status, body)) in replies.into_iter().enumerate() {
                let mut s = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(e) => panic!("missing fixture request: {e}"),
                    }
                };
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(BUDGET)).unwrap();
                let mut reader = BufReader::new(&s);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(
                    line.trim(),
                    format!("GET /releases?per_page=30&page={} HTTP/1.1", i + 1)
                );
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                // Even a redirect with Location must not initiate another request.
                write!(s,"HTTP/1.1 {status} Fixture\r\nLocation: http://127.0.0.1:1/forbidden\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
                let _ = s.write_all(body.as_bytes());
            }
        });
        let current = Version::parse(version).unwrap();
        let result = discover(&current, &endpoint);
        server.join().unwrap();
        result.map(|latest| Check { current, latest }.report(false))
    }
    fn release(tag: &str, draft: bool, prerelease: bool) -> Value {
        json!({"tag_name":tag,"draft":draft,"prerelease":prerelease,"assets":[{"browser_download_url":"http://127.0.0.1:1/forbidden"}]})
    }
    #[test]
    fn channels_and_pagination() {
        let first = vec![release("v30.0.0", true, false); PAGE_SIZE];
        let last = [
            release("2.0.1", false, false),
            release("v1.0.0+build.2", false, false),
            release("v2.0.0-alpha.2", false, false),
            release("v2.0.0-alpha.10", false, true),
            release("v3.0.0", false, true),
        ];
        let list = || {
            vec![
                (200, json!(first).to_string()),
                (200, json!(last).to_string()),
            ]
        };
        let stable = fixture("1.0.0+build.1", list()).unwrap();
        assert_eq!(stable["status"], "upToDate");
        assert_eq!(stable["latest"], "1.0.0+build.2");
        let preview = fixture("2.0.0-alpha.2", vec![(200, json!(last[..4]).to_string())]).unwrap();
        assert_eq!(preview["status"], "updateAvailable");
        assert_eq!(preview["latest"], "2.0.0-alpha.10");
        assert_eq!(preview["installed"], false);
    }
    #[test]
    fn empty_errors_and_limits() {
        let empty = fixture("1.0.0", vec![(200, "[]".into())]).unwrap();
        assert!(empty["latest"].is_null());
        assert_eq!(empty["status"], "noEligibleRelease");
        for (status, body, code) in [
            (403, "private response".into(), "update_unavailable"),
            (302, String::new(), "update_check_failed"),
            (200, "[{}]".into(), "update_check_failed"),
            (
                200,
                " ".repeat(MAX_BYTES as usize + 1),
                "update_check_failed",
            ),
        ] {
            let e = fixture("1.0.0", vec![(status, body)]).unwrap_err();
            assert_eq!(e.code, code);
            assert!(!e.message.contains("private response"));
        }
        let full = json!(vec![release("v1.0.1", false, false); PAGE_SIZE]).to_string();
        assert!(fixture("1.0.0", vec![(200, full); MAX_PAGES]).is_err());
    }
}
