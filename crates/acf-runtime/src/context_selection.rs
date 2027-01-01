//! Optional read-only context payloads share the budget left by existing sources.
use crate::{App, Mount};
use acf_core::Result;
use serde_json::{Value, json};
use uuid::Uuid;

pub struct ContextOptions<'a> {
    pub explain: bool,
    pub task: Option<Uuid>,
    pub memory: Option<Uuid>,
    pub project_memory: Option<&'a str>,
    pub skill: SkillSelection,
}

pub enum SkillSelection {
    Disabled,
    NoMatch,
    Matched {
        resource: &'static str,
        trigger: &'static str,
        content: &'static str,
    },
}

impl SkillSelection {
    fn report(self, remaining: usize, explain: bool) -> Value {
        match self {
            Self::Disabled => json!({"state":"disabled","reason":"no_auto_flag","bytes":0}),
            Self::NoMatch => json!({"state":"not_requested","reason":"no_goal_keyword","bytes":0}),
            Self::Matched {
                resource,
                trigger,
                content,
            } => {
                let fits = content.len() <= remaining;
                let mut report = json!({
                    "state":if fits {"automatic"} else {"budget_deferred"},
                    "reason":"goal_keyword","resource":resource,"matched_keyword":trigger,
                    "source_bytes":content.len(), "bytes":if fits {content.len()} else {0}
                });
                if fits && !explain {
                    report["content"] = json!(content);
                }
                report
            }
        }
    }
}

impl App {
    pub(super) fn context_selection(
        &self,
        mount: &Mount,
        remaining: usize,
        options: ContextOptions<'_>,
    ) -> Result<Value> {
        let (project, bytes) =
            self.context_project_memory(mount, remaining, options.project_memory, options.explain)?;
        let skill = options.skill.report(remaining - bytes, options.explain);
        Ok(json!({"project_memory":project,"builtin_skill":skill}))
    }

    fn context_project_memory(
        &self,
        mount: &Mount,
        remaining: usize,
        term: Option<&str>,
        explain: bool,
    ) -> Result<(Value, usize)> {
        let Some(term) = term else {
            return Ok((
                json!({"state":"not_requested","reason":"explicit_term_required","bytes":0}),
                0,
            ));
        };
        if mount.external {
            return Ok((
                json!({"state":"blocked","reason":"external_mount","bytes":0}),
                0,
            ));
        }
        let hits = self.project_matches(mount, term)?;
        if hits.eligible == 0 {
            return Ok((
                json!({"state":"blocked","reason":"no_exact_grants","bytes":0}),
                0,
            ));
        }
        let mut bytes = 0;
        let mut items = Vec::new();
        let matched = hits.items.len();
        for item in hits.items {
            let cost = item.to_string().len();
            if cost <= remaining - bytes {
                bytes += cost;
                items.push(item);
            }
        }
        let returned = items.len();
        let mut report = json!({
            "state":"explicit","reason":"project_memory_term","bytes":bytes,
            "matched":matched,"selected":returned,"budget_deferred":matched-returned,
            "skipped":hits.skipped,"truncated":hits.truncated
        });
        if !explain {
            report["items"] = json!(items);
        }
        Ok((report, bytes))
    }
}
