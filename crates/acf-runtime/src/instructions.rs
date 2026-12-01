//! Optional host entry point. Ownership is limited to an exact, versioned block;
//! neither project attachment nor a database is required.
use crate::{App, project::LIMIT};
use acf_core::{Result, err, hash};
use serde_json::{Value, json};

const TAG: &str = "acf:instructions";
const END: &str = "<!-- /acf:instructions -->";
const POLICIES: [(&str, &str); 3] = [
    (
        "read-only",
        "Do not persist checkpoints, private memory or shared notes without separate authorization.",
    ),
    (
        "private",
        "Save substantive progress as private checkpoints and deduplicated private candidates. Shared notes require separate authorization.",
    ),
    (
        "shared",
        "Save substantive progress as private checkpoints and deduplicated private candidates. After checking existing topics and reviewing the CLI preview, you may create or update evidence-backed shared candidate notes suitable for all project readers. Do not change adoption status or disclose private information.",
    ),
];

// Keep released templates intact so old blocks can still be verified and removed.
const CURRENT: (&str, &str) = ("v3", include_str!("instructions-v3.md"));
const VERSIONS: [(&str, &str); 3] = [
    ("v1", include_str!("instructions-v1.md")),
    ("v2", include_str!("instructions-v2.md")),
    CURRENT,
];

fn block((version, template): (&str, &str), policy: &str, created: bool, nl: &str) -> String {
    let origin = if created { "created" } else { "existing" };
    let scope = POLICIES.iter().find(|(p, _)| *p == policy).unwrap().1;
    let body = template.replace("\r\n", "\n").replace("{{scope}}", scope);
    let digest = hash(format!("{version}:{origin}:{policy}\n{body}").as_bytes());
    format!("<!-- {TAG} {version} {origin} {policy} {digest} -->\n{body}{END}\n").replace('\n', nl)
}

// Return a byte boundary without normalizing the original file.
fn body_offset(text: &str) -> Result<usize> {
    let bom = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut pos = text.len() - bom.len();
    let mut lines = bom.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return Ok(pos);
    };
    if first.trim_end() == "---" {
        pos += first.len();
        for line in lines {
            pos += line.len();
            if matches!(line.trim_end(), "---" | "...") && line.ends_with('\n') {
                return Ok(pos);
            }
        }
        return Err(err(
            "instructions_conflict",
            "Expected closed YAML front matter followed by a newline",
        ));
    }
    Ok(pos)
}

struct Managed {
    start: usize,
    end: usize,
    policy: &'static str,
    version: (&'static str, &'static str),
    created: bool,
    nl: &'static str,
}

impl Managed {
    fn expected(&self) -> String {
        block(self.version, self.policy, self.created, self.nl)
    }

    // Parsing locates boundaries for review. Only exact template comparison
    // at the body offset below establishes ownership for editing.
    fn locate(text: &str) -> Option<Self> {
        const PREFIX: &str = "<!-- acf:instructions ";
        if text.matches(TAG).count() != 2 {
            return None;
        }
        let (prefix, rest) = text.split_once(PREFIX)?;
        let (header, _) = rest.split_once('\n')?;
        let nl = if header.ends_with('\r') { "\r\n" } else { "\n" };
        let mut fields = header.trim_end().strip_suffix(" -->")?.split(' ');
        let version = fields.next()?;
        let version = VERSIONS.iter().copied().find(|(v, _)| *v == version)?;
        let created = match fields.next()? {
            "created" => true,
            "existing" => false,
            _ => return None,
        };
        let name = fields.next()?;
        let (policy, _) = POLICIES.iter().find(|(p, _)| *p == name)?;
        let (body, suffix) = rest.split_once(END)?;
        if !body.ends_with('\n') {
            return None;
        }
        let start = prefix.len();
        let end = text.len() - suffix.len()
            + if suffix.starts_with("\r\n") {
                2
            } else if suffix.starts_with('\n') {
                1
            } else if suffix.is_empty() {
                0
            } else {
                return None;
            };
        Some(Self {
            start,
            end,
            policy,
            version,
            created,
            nl,
        })
    }
}

fn inspect(text: &str) -> Result<Option<Managed>> {
    if !text.contains(TAG) {
        return Ok(None);
    }
    let pos = body_offset(text)?;
    if let Some(b) = Managed::locate(text)
        && b.start == pos
        && text[b.start..b.end] == b.expected()
    {
        return Ok(Some(b));
    }
    Err(err(
        "instructions_conflict",
        "Managed instructions were edited, moved, duplicated or have unknown markers. Use instructions status to review and reconcile the block manually; no changes made.",
    ))
}

impl App {
    fn host_file(&self) -> Result<(String, Option<String>)> {
        if let Some(path) = self.p.instruction_name()? {
            let text = self.p.read_raw(&path, false)?;
            Ok((path, Some(text)))
        } else {
            Ok(("AGENTS.md".into(), None))
        }
    }

    pub fn instructions_status(&self) -> Result<Value> {
        let (path, text) = self.host_file()?;
        let mut data =
            json!({"path":path,"exists":text.is_some(),"state":"absent","host_load":"unknown"});
        let text = text.as_deref().unwrap_or_default();
        match inspect(text) {
            Ok(Some(b)) => {
                data["state"] = json!("installed");
                data["policy"] = json!(b.policy);
                data["block_version"] = json!(b.version.0);
            }
            Ok(None) => (),
            Err(e) => {
                data["state"] = json!("modified");
                data["reason"] = json!(e.message);
                if let Some(b) = Managed::locate(text) {
                    data["review"] =
                        json!({"expected": b.expected(), "current": &text[b.start..b.end]});
                }
            }
        }
        Ok(data)
    }

    pub fn instructions_change(
        &self,
        install: bool,
        policy: Option<&str>,
        apply: Option<&str>,
    ) -> Result<Value> {
        if policy.is_some_and(|p| !install || !POLICIES.iter().any(|(name, _)| *name == p)) {
            return Err(err("invalid_input", "Unknown instruction policy"));
        }
        let (path, original) = self.host_file()?;
        let text = original.as_deref().unwrap_or_default();
        let managed = inspect(text)?;
        let old = managed.as_ref();
        let (start, end) = match old {
            Some(b) => (b.start, b.end),
            None if install => {
                let pos = body_offset(text)?;
                (pos, pos)
            }
            None => (0, 0),
        };
        let selected = policy
            .or_else(|| old.map(|b| b.policy))
            .unwrap_or("read-only");
        let nl = old.map(|b| b.nl).unwrap_or_else(|| {
            if text
                .split_once('\n')
                .is_some_and(|(s, _)| s.ends_with('\r'))
            {
                "\r\n"
            } else {
                "\n"
            }
        });
        let created = old.map_or(original.is_none(), |b| b.created);
        let replacement = if install {
            block(CURRENT, selected, created, nl)
        } else {
            String::new()
        };
        let mut after = text.to_owned();
        after.replace_range(start..end, &replacement);
        if after.len() > LIMIT {
            return Err(err(
                "limit",
                "Result exceeds the instruction file size limit",
            ));
        }
        let after = if !install && after.is_empty() && created {
            None
        } else {
            Some(after.as_str())
        };
        let change = match (original.as_deref(), after) {
            (a, b) if a == b => "unchanged",
            (None, _) => "create",
            (_, None) => "delete",
            _ => "edit",
        };
        let action = if install {
            "instructions.install"
        } else {
            "instructions.remove"
        };
        let details = json!({"path":path,"change":change,"original_sha256":original.as_ref().map(|s| hash(s.as_bytes())),"offset_bytes":start,"before":&text[start..end],"after":replacement,"policy":install.then_some(selected),"host_filename_notice":(path!="AGENTS.md").then_some("Some hosts require AGENTS.md with that exact spelling.")});
        if let Some(pre) = self.guard(action, &details, apply)? {
            return Ok(pre);
        }
        if change != "unchanged" {
            self.p
                .write_instructions(&path, original.as_deref(), after)?;
        }
        Ok(
            json!({"operation":action,"path":path,"change":change,"applied":true,"state":if install {"installed"} else {"absent"},"policy":install.then_some(selected)}),
        )
    }
}
