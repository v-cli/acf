//! A separate, bounded read of one explicit source. Never truncate required rules.
use crate::{App, routes, shared_search, shared_update::Candidate};
use acf_core::{Evidence, Input, Result, err, hash, plan};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) struct Inputs {
    pub ins: Vec<Input>,
    pub missing: Vec<String>,
    pub cargo_name: Option<String>,
    pub routed: BTreeMap<String, bool>,
    pub route_source: Option<Evidence>,
}

impl App {
    pub fn context_page(
        &self,
        goal: &str,
        path: String,
        budget: usize,
        cursor: Option<&str>,
    ) -> Result<Value> {
        let (_registry, mount) = self.active(false)?;
        let mut inputs =
            self.context_inputs(&mount, goal, std::slice::from_ref(&path), budget, true)?;
        if path == routes::PATH {
            return Err(err(
                "invalid_path",
                "The routing manifest is not a context body",
            ));
        }
        let index = inputs
            .ins
            .iter()
            .position(|i| i.grant.path == path)
            .ok_or_else(|| err("source_unavailable", "Requested source unavailable"))?;
        let target = inputs.ins.remove(index);
        let shared_candidate = shared_search::is_knowledge_path(&path);
        if shared_candidate {
            let folder = shared_search::candidate_folder(&path)
                .ok_or_else(|| err("invalid_path", "Expected a shared candidate path"))?;
            Candidate::parse(&target.text, folder, mount.scope.node_id)?;
        }
        let rules = plan(inputs.ins, goal, &[], budget)?;
        let available = budget - rules.bytes_used;
        let source = &target.text;
        if target.grant.required && source.len() > available {
            return Err(err(
                "budget_blocked",
                "Required source cannot be split; increase --budget",
            ));
        }
        // A cursor detects changes, not permission. Every call reopens the mount and sources.
        let binding = hash(
            json!([
                "acf.context-page.v1",
                self.host_binding(&mount),
                goal,
                inputs.route_source,
                target.evidence,
                rules
                    .fragments
                    .iter()
                    .map(|f| &f.source)
                    .collect::<Vec<_>>()
            ])
            .to_string()
            .as_bytes(),
        );
        let at = |offset: usize| {
            format!(
                "{offset}.{}",
                hash(format!("{binding}:{offset}").as_bytes())
            )
        };
        let start = match cursor {
            None => 0,
            Some(raw) => raw
                .split_once('.')
                .and_then(|(n, _)| n.parse::<usize>().ok())
                .filter(|&n| {
                    !target.grant.required
                        && n > 0
                        && n < source.len()
                        && source.is_char_boundary(n)
                        && raw == at(n)
                })
                .ok_or_else(|| {
                    err(
                        "stale_cursor",
                        "Source, rules, goal, mount or cursor changed; restart the read",
                    )
                })?,
        };
        let limit = source.floor_char_boundary((start + available).min(source.len()));
        if limit == start && start < source.len() {
            return Err(err(
                "budget_blocked",
                "Increase --budget to fit a UTF-8 character after required rules",
            ));
        }
        // Prefer a Markdown heading or line break without producing tiny pages.
        let mut end = limit;
        if limit < source.len() {
            let chunk = &source[start..limit];
            let useful = |i: &usize| *i >= chunk.len() / 2;
            if let Some(i) = chunk
                .rfind("\n#")
                .filter(useful)
                .or_else(|| chunk.rfind('\n').filter(useful))
            {
                end = start + i + 1;
            }
        }
        let mut page = json!({
            "schema":"acf.context-page", "schema_version":1, "scope":mount.scope,
            "source":target.evidence, "source_bytes":source.len(), "required":target.grant.required,
            "rules":rules.fragments, "route_source":inputs.route_source,
            "start_byte":start, "end_byte":end, "text":&source[start..end],
            "partial":start != 0 || end != source.len(), "next_cursor":(end < source.len()).then(|| at(end)),
            "bytes_used":rules.bytes_used + end - start, "budget_bytes":budget, "host_injection":"unknown"
        });
        if shared_candidate {
            page["source_class"] = json!("shared_candidate");
        }
        Ok(page)
    }
}
