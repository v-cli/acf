//! Optional, editable host instructions. Only intact templates are replaced or
//! removed automatically. No project attachment or database is required.
use crate::{App, markdown, project::LIMIT};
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
macro_rules! v5_body {
    () => {
        concat!(
            include_str!("instructions-v3.md"),
            "- Start each new document with YAML front matter. Pass `--title` and `--summary` to `acf doc name` and copy `data.frontmatter` to the very top, before the heading. Use a short summary of the purpose and key findings, without secrets or unapproved information. Preserve existing metadata on edits.\n",
        )
    };
}

const V8: (&str, &str) = (
    "v8",
    concat!(
        v5_body!(),
        include_str!("instructions-document-metadata.md"),
        include_str!("instructions-document-structure.md"),
        include_str!("instructions-endnotes.md"),
    ),
);
const V9: (&str, &str) = (
    "v9",
    concat!(
        include_str!("instructions-task-documents.md"),
        include_str!("instructions-document-metadata.md"),
        include_str!("instructions-document-structure.md"),
        include_str!("instructions-endnotes.md"),
    ),
);
const CURRENT: (&str, &str) = (
    "v10",
    concat!(
        include_str!("instructions-task-documents.md"),
        include_str!("instructions-document-metadata-v10.md"),
        include_str!("instructions-document-structure.md"),
        include_str!("instructions-endnotes.md"),
    ),
);
const VERSIONS: [(&str, &str); 10] = [
    ("v1", include_str!("instructions-v1.md")),
    ("v2", include_str!("instructions-v2.md")),
    ("v3", include_str!("instructions-v3.md")),
    ("v4", include_str!("instructions-v3.md")),
    ("v5", v5_body!()),
    (
        "v6",
        concat!(v5_body!(), include_str!("instructions-endnotes.md")),
    ),
    (
        "v7",
        concat!(
            v5_body!(),
            include_str!("instructions-document-metadata.md"),
            include_str!("instructions-endnotes.md"),
        ),
    ),
    V8,
    V9,
    CURRENT,
];

fn editable(version: &str) -> bool {
    matches!(version, "v4" | "v5" | "v6" | "v7" | "v8" | "v9" | "v10")
}

fn file_metadata() -> String {
    markdown::frontmatter(
        "title: \"ACF project instructions\"\nkind: instructions\nsummary: \"Project workflow, approval boundaries, and Markdown conventions for agents.\"",
    )
}

fn block((version, template): (&str, &str), policy: &str, created: bool, nl: &str) -> String {
    let origin = if created { "created" } else { "existing" };
    let scope = POLICIES.iter().find(|(p, _)| *p == policy).unwrap().1;
    let body = template.replace("\r\n", "\n").replace("{{scope}}", scope);
    let metadata = if editable(version) {
        if policy == "read-only" {
            String::new()
        } else {
            format!(" {policy}")
        }
    } else {
        let digest = hash(format!("{version}:{origin}:{policy}\n{body}").as_bytes());
        format!(" {policy} {digest}")
    };
    format!("<!-- {TAG} {version} {origin}{metadata} -->\n{body}{END}\n").replace('\n', nl)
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
        let name = if editable(version.0) {
            match (fields.next(), fields.next()) {
                (None, None) => "read-only",
                (Some(name @ ("private" | "shared")), None) => name,
                _ => return None,
            }
        } else {
            fields.next()?
        };
        let (policy, _) = POLICIES.iter().find(|(p, _)| *p == name)?;
        let (body, suffix) = rest.split_once(END)?;
        if !body.ends_with('\n') || body.len() < header.len() + 1 {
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
        && (editable(b.version.0) || text[b.start..b.end] == b.expected())
    {
        return Ok(Some(b));
    }
    Err(err(
        "instructions_conflict",
        "Managed instructions were edited, moved, duplicated or have unknown markers. Use instructions status to review and reconcile the block manually; no changes made.",
    ))
}

pub(crate) struct InstructionPlan {
    action: &'static str,
    path: String,
    original: Option<String>,
    after: String,
    pub(crate) details: Value,
    result: Value,
}

impl InstructionPlan {
    pub(crate) fn apply(self, app: &App) -> Result<Value> {
        if self.details["change"] != "unchanged" {
            app.p
                .write_instructions(&self.path, self.original.as_deref(), &self.after)?;
        }
        Ok(self.result)
    }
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
        self.instructions_report(true)
    }

    pub(crate) fn instructions_report(&self, include_review: bool) -> Result<Value> {
        let (path, text) = self.host_file()?;
        let mut data =
            json!({"path":path,"exists":text.is_some(),"state":"absent","host_load":"unknown"});
        let text = text.as_deref().unwrap_or_default();
        match inspect(text) {
            Ok(Some(b)) => {
                data["block_version"] = json!(b.version.0);
                if text[b.start..b.end] == b.expected() {
                    data["state"] = json!("installed");
                    data["policy"] = json!(b.policy);
                } else {
                    data["state"] = json!("customized");
                    if include_review {
                        data["review"] =
                            json!({"expected":b.expected(), "current":&text[b.start..b.end]});
                    }
                }
            }
            Ok(None) => (),
            Err(e) => {
                data["state"] = json!("modified");
                data["reason"] = json!(e.message);
                if include_review && let Some(b) = Managed::locate(text) {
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
        let plan = self.plan_instructions(install, policy)?;
        if let Some(pre) = self.guard(plan.action, &plan.details, apply)? {
            return Ok(pre);
        }
        plan.apply(self)
    }

    pub(crate) fn plan_instructions(
        &self,
        install: bool,
        policy: Option<&str>,
    ) -> Result<InstructionPlan> {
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
        let customized = old.is_some_and(|b| text[start..end] != b.expected());
        let mut replacement = if customized {
            if !install || policy.is_some_and(|p| Some(p) != old.map(|b| b.policy)) {
                return Err(err(
                    "instructions_conflict",
                    "Custom instructions were preserved. Edit or remove the block directly in the instruction file.",
                ));
            }
            text[start..end].to_owned()
        } else if install {
            block(CURRENT, selected, created, nl)
        } else {
            String::new()
        };
        let effective_policy = (install && !customized).then_some(selected);
        let metadata = file_metadata().replace('\n', nl);
        let start = if install
            && created
            && start == 0
            && !customized
            && (original.is_none() || old.is_some_and(|b| b.version.0 != CURRENT.0))
        {
            replacement.insert_str(0, &metadata);
            start
        } else if !install && created && text[..start] == metadata {
            // Remove only our unchanged metadata. Keep any edited or user-owned prefix.
            0
        } else {
            start
        };
        let mut after = text.to_owned();
        after.replace_range(start..end, &replacement);
        if after.len() > LIMIT {
            return Err(err(
                "limit",
                "Result exceeds the instruction file size limit",
            ));
        }
        // Removal never deletes the host file, even if no bytes remain.
        let change = match original.as_deref() {
            None if install => "create",
            None => "unchanged",
            Some(before) if before == after => "unchanged",
            Some(_) => "edit",
        };
        let action = if install {
            "instructions.install"
        } else {
            "instructions.remove"
        };
        let details = json!({"path":path,"change":change,"original_sha256":original.as_ref().map(|s| hash(s.as_bytes())),"offset_bytes":start,"before":&text[start..end],"after":replacement,"policy":effective_policy,"customized":customized,"host_filename_notice":(path!="AGENTS.md").then_some("Some hosts require AGENTS.md with that exact spelling.")});
        let result = json!({"operation":action,"path":path,"change":change,"applied":true,"state":if customized {"customized"} else if install {"installed"} else {"absent"},"policy":effective_policy});
        Ok(InstructionPlan {
            action,
            path,
            original,
            after,
            details,
            result,
        })
    }
}
