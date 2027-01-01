//! Explicit read-only search over exact grants for shared Markdown candidates.
use crate::{App, Mount, shared_update::Candidate, text};
use acf_core::{Result, err};
use serde_json::{Value, json};
use std::collections::HashMap;

const LIMIT: usize = 16;

pub(super) struct Matches {
    pub items: Vec<Value>,
    pub eligible: usize,
    pub skipped: usize,
    pub truncated: bool,
}

pub(super) fn is_knowledge_path(path: &str) -> bool {
    path.get(..".acf/knowledge/".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".acf/knowledge/"))
}

pub(super) fn candidate_folder(path: &str) -> Option<&str> {
    let mut parts = path.split('/');
    match (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (
            Some(".acf"),
            Some("knowledge"),
            Some(folder @ ("facts" | "decisions" | "experiences" | "procedures")),
            Some(name),
            None,
        ) if name.ends_with(".md") => Some(folder),
        _ => None,
    }
}

impl App {
    pub fn search_project(&self, term: &str) -> Result<Value> {
        text(term, 256)?;
        let (_registry, mount) = self.active(false)?;
        let hits = self.project_matches(&mount, term)?;
        Ok(json!({"scope":"project","items":hits.items,"limit":LIMIT,
            "includes_candidates":true,"skipped":hits.skipped,"truncated":hits.truncated}))
    }

    pub(super) fn project_matches(&self, mount: &Mount, term: &str) -> Result<Matches> {
        if mount.external {
            return Err(err(
                "not_granted",
                "Project search requires a declared local mount",
            ));
        }

        // No traversal or cache: grants already bound the inputs to at most 32
        // sources, and Project::source bounds reads and rejects unsafe files.
        let term = term.to_lowercase();
        let mut entries = Vec::new();
        let mut ids = HashMap::new();
        let mut skipped = 0;
        let mut eligible = 0;
        for grant in &mount.grants {
            let Some(folder) = candidate_folder(&grant.path) else {
                continue;
            };
            eligible += 1;
            let parsed = self.p.source(&grant.path).and_then(|(raw, _)| {
                let note = Candidate::parse(&raw, folder, mount.scope.node_id)?;
                let matched = note.title.to_lowercase().contains(&term)
                    || note
                        .summary
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&term))
                    || note.body.to_lowercase().contains(&term);
                Ok((note.id, matched.then(|| json!({
                    "path":grant.path,"id":note.id,"title":note.title,"summary":note.summary,
                    "status":"candidate","revision":note.revision
                }))))
            });
            match parsed {
                Ok((id, item)) => {
                    *ids.entry(id).or_insert(0) += 1;
                    entries.push((id, item));
                }
                Err(_) => skipped += 1,
            }
        }

        let mut items = Vec::new();
        let mut truncated = false;
        for (id, item) in entries {
            if ids[&id] != 1 {
                skipped += 1;
            } else if let Some(item) = item {
                if items.len() == LIMIT {
                    truncated = true;
                } else {
                    items.push(item);
                }
            }
        }
        Ok(Matches {
            items,
            eligible,
            skipped,
            truncated,
        })
    }
}
