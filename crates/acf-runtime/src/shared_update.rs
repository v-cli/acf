//! Shared candidate format emitted by share-new and its body-only updates.
#[cfg(any(windows, test))]
use crate::markdown;
use crate::text;
#[cfg(windows)]
use crate::{App, project, time};
use acf_core::{Result, err};
use chrono::DateTime;
#[cfg(windows)]
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) struct Candidate<'a> {
    pub(crate) id: Uuid,
    pub(crate) revision: u64,
    pub(crate) title: String,
    pub(crate) summary: Option<String>,
    #[cfg(any(windows, test))]
    header: &'a str,
    #[cfg(any(windows, test))]
    eol: &'static str,
    pub(crate) body: &'a str,
}

impl<'a> Candidate<'a> {
    pub(crate) fn parse(raw: &'a str, folder: &str, node: Uuid) -> Result<Self> {
        let unsupported = || {
            err(
                "unsupported_note",
                "Expected a supported ACF shared candidate",
            )
        };
        let (eol, rest, delimiter) = if let Some(rest) = raw.strip_prefix("---\r\n") {
            ("\r\n", rest, "\r\n---\r\n")
        } else {
            (
                "\n",
                raw.strip_prefix("---\n").ok_or_else(unsupported)?,
                "\n---\n",
            )
        };
        let (header, body) = rest.split_once(delimiter).ok_or_else(unsupported)?;
        let body = body.strip_prefix(eol).ok_or_else(unsupported)?;
        let body = body.strip_suffix(eol).unwrap_or(body);

        // Deliberately accept only the emitted front matter, not arbitrary YAML.
        // Preserve the original header lines so no supported metadata is lost.
        let mut fields: Vec<_> = header.split(eol).collect();
        if fields.iter().any(|line| line.contains(['\r', '\n'])) {
            return Err(unsupported());
        }
        // Older notes did not carry a summary. Both shapes are supported.
        let summary = if let Some(line) = fields.get(8).filter(|line| line.starts_with("summary: "))
        {
            let summary = quoted(line, "summary: ")
                .filter(|s| !s.contains(['\r', '\n']) && text(s, 804).is_ok())
                .ok_or_else(unsupported)?;
            fields.remove(8);
            Some(summary)
        } else {
            None
        };
        let [
            "schema: acf.memory",
            "schema_version: 1",
            id,
            created,
            updated,
            revision,
            kind,
            title,
            "status: candidate",
            "visibility: project",
            "scope:",
            node_id,
            "sources: []",
            "verification:",
            "  method: null",
            "  checked_at: null",
            "  checked_by: null",
        ] = fields.as_slice()
        else {
            return Err(unsupported());
        };
        let id = quoted(id, "id: ")
            .and_then(|s| Uuid::parse_str(&s).ok())
            .ok_or_else(unsupported)?;
        let note_node = quoted(node_id, "  node_id: ")
            .and_then(|s| Uuid::parse_str(&s).ok())
            .ok_or_else(unsupported)?;
        for (line, prefix) in [(created, "created_at: "), (updated, "updated_at: ")] {
            quoted(line, prefix)
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .ok_or_else(unsupported)?;
        }
        let revision = revision
            .strip_prefix("revision: ")
            .filter(|s| {
                matches!(s.as_bytes().first(), Some(b'1'..=b'9'))
                    && s.bytes().all(|b| b.is_ascii_digit())
            })
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(unsupported)?;
        let note_folder = kind
            .strip_prefix("kind: ")
            .and_then(|s| acf_core::memory_folder(s).ok());
        let title = quoted(title, "title: ").ok_or_else(unsupported)?;
        if note_folder != Some(folder) || title.contains(['\r', '\n']) || text(&title, 256).is_err()
        {
            return Err(unsupported());
        }
        if note_node != node {
            return Err(err("not_granted", "Shared note belongs to another node"));
        }
        Ok(Self {
            id,
            revision,
            title,
            summary,
            #[cfg(any(windows, test))]
            header,
            #[cfg(any(windows, test))]
            eol,
            body,
        })
    }

    #[cfg(any(windows, test))]
    fn next_revision(&self, expected: u64) -> Result<u64> {
        if self.revision != expected {
            return Err(err(
                "revision_conflict",
                "Read the latest shared note revision",
            ));
        }
        expected
            .checked_add(1)
            .ok_or_else(|| err("invalid_input", "Revision overflow"))
    }

    #[cfg(any(windows, test))]
    fn render(&self, revision: u64, at: &str, body: &str) -> String {
        let eol = self.eol;
        let updated = format!("updated_at: {}", serde_json::json!(at));
        let rev = format!("revision: {revision}");
        let mut note = format!("---{eol}");
        for line in self.header.split(eol) {
            if line.starts_with("summary: ") {
                continue;
            }
            note.push_str(if line.starts_with("updated_at: ") {
                &updated
            } else if line.starts_with("revision: ") {
                &rev
            } else {
                line
            });
            note.push_str(eol);
            if line.starts_with("title: ") {
                note.push_str(&format!(
                    "summary: {}{eol}",
                    markdown::scalar(&markdown::summary(body))
                ));
            }
        }
        note.push_str(&format!("---{eol}{eol}{body}{eol}"));
        note
    }
}

fn quoted(line: &str, key: &str) -> Option<String> {
    serde_json::from_str(line.strip_prefix(key)?).ok()
}

#[cfg(windows)]
impl App {
    /// Preview or replace the entire body of an existing shared candidate note.
    pub fn share_update(
        &self,
        path: &str,
        expected: u64,
        body: &str,
        language: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        markdown::publication_language(language)?;
        let (_lock, m) = self.active(apply.is_some())?;
        if m.external {
            return Err(err(
                "not_granted",
                "External mount may not write project files",
            ));
        }
        project::validate_path(path)?;
        let parts: Vec<_> = path.split('/').collect();
        let [
            ".acf",
            "knowledge",
            folder @ ("facts" | "decisions" | "experiences" | "procedures"),
            name,
        ] = parts.as_slice()
        else {
            return Err(err(
                "invalid_path",
                "Expected a shared note path under .acf/knowledge",
            ));
        };
        if !name.ends_with(".md") {
            return Err(err("invalid_path", "Expected an .md shared note"));
        }
        text(body, 8192)?;
        if body.contains("{{") {
            return Err(err("invalid_input", "Expected completed content"));
        }
        let (raw, evidence) = self.p.source(path)?;
        let note = Candidate::parse(&raw, folder, m.scope.node_id)?;
        let revision = note.next_revision(expected)?;
        let replacement = note.render(revision, &time(), body);
        if replacement.len() > project::LIMIT {
            return Err(err(
                "invalid_input",
                "Updated shared note exceeds the file size limit",
            ));
        }
        let details = json!({"mount":m.scope,"update":path,"expected":expected,"revision":revision,
            "id":note.id,"sha256":evidence.sha256,"before":note.body,"after":body,"summary":markdown::summary(body),
            "title":note.title,"language":language});
        if let Some(preview) = self.guard("memory.share-update", &details, apply)? {
            return Ok(preview);
        }
        self.p
            .replace_shared_note(folder, name, m.scope.node_id, &raw, &replacement)?;
        Ok(json!({"applied":true,"id":note.id,"path":path,"revision":revision}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: Uuid = Uuid::from_u128(1);
    const AT: &str = "2026-07-01T12:34:56.000Z";
    const RAW: &str = concat!(
        "---\nschema: acf.memory\nschema_version: 1\nid: \"00000000-0000-0000-0000-000000000002\"\n",
        "created_at: \"2026-06-01T12:34:56.000Z\"\nupdated_at: \"2026-06-01T12:34:56.000Z\"\n",
        "revision: 1\nkind: fact\ntitle: \"Quoted: \\\"UTC\\\"\"\nstatus: candidate\nvisibility: project\n",
        "scope:\n  node_id: \"00000000-0000-0000-0000-000000000001\"\nsources: []\n",
        "verification:\n  method: null\n  checked_at: null\n  checked_by: null\n---\n\nOld body\n"
    );

    #[test]
    fn replaces_only_supported_fields_and_the_full_body() {
        for eol in ["\n", "\r\n"] {
            let raw = RAW.replace('\n', eol);
            let note = Candidate::parse(&raw, "facts", NODE).unwrap();
            assert_eq!(note.id, Uuid::from_u128(2));
            assert_eq!(note.title, "Quoted: \"UTC\"");
            assert_eq!(note.body, "Old body");
            let body = "\nReplacement\n\n---\n\nFull text\n";
            let updated = note.render(note.next_revision(1).unwrap(), AT, body);
            assert_eq!(
                updated,
                raw.replace("revision: 1", "revision: 2")
                    .replace(
                        "updated_at: \"2026-06-01T12:34:56.000Z\"",
                        &format!("updated_at: \"{AT}\"")
                    )
                    .replace("Old body", body)
                    .replace(
                        &format!("{eol}status:"),
                        &format!("{eol}summary: \"Replacement --- Full text\"{eol}status:")
                    )
            );
            let reparsed = Candidate::parse(&updated, "facts", NODE).unwrap();
            assert_eq!(reparsed.body, body);
            let refreshed = reparsed.render(3, AT, "New focus");
            assert_eq!(refreshed.matches("summary: ").count(), 1);
            assert!(refreshed.contains("summary: \"New focus\""));
            assert_eq!(
                reparsed.next_revision(1).unwrap_err().code,
                "revision_conflict"
            );
        }
        let raw = RAW.replace("revision: 1", &format!("revision: {}", u64::MAX));
        let note = Candidate::parse(&raw, "facts", NODE).unwrap();
        assert_eq!(
            note.next_revision(u64::MAX).unwrap_err().code,
            "invalid_input"
        );
    }

    #[test]
    fn rejects_unknown_metadata_and_other_node_or_kind() {
        for (from, to) in [
            ("revision: 1", "revision: 1\nrevision: 2"),
            ("revision: 1", "revision: +1"),
            ("sources: []", "custom: keep me\nsources: []"),
            ("status: candidate", "status: verified"),
            ("visibility: project", "visibility: private"),
            ("  method: null", "  method: literal-body-match"),
        ] {
            assert!(
                Candidate::parse(&RAW.replace(from, to), "facts", NODE).is_err(),
                "{to}"
            );
        }
        assert!(Candidate::parse(RAW, "decisions", NODE).is_err());
        assert!(Candidate::parse(RAW, "facts", Uuid::from_u128(9)).is_err());
    }
}
