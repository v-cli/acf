//! Pure contracts. File names, hashes and routing are independent of storage.
pub mod overview;
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn err(code: &'static str, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
    }
}
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub path: String,
    pub required: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Evidence {
    pub path: String,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scope {
    pub node_id: Uuid,
    pub mount_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskState {
    pub schema: String,
    pub schema_version: u32,
    pub task_id: Uuid,
    pub created_at: String,
    pub updated_at: String,
    pub revision: u64,
    pub visibility: String,
    pub goal: String,
    pub scope: Scope,
    pub hypotheses: Vec<String>,
    pub next_actions: Vec<String>,
    pub sources: Vec<Evidence>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub schema: String,
    pub schema_version: u32,
    pub run_id: Uuid,
    pub created_at: String,
    pub updated_at: String,
    pub revision: u64,
    pub task_id: Uuid,
    pub visibility: String,
    pub action: String,
    pub outcome: String,
    pub scope: Scope,
    pub sources: Vec<Evidence>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    pub schema: String,
    pub schema_version: u32,
    pub id: Uuid,
    pub created_at: String,
    pub updated_at: String,
    pub revision: u64,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub visibility: String,
    pub scope: Scope,
    pub sources: Vec<Evidence>,
    pub body: String,
}
pub fn memory_folder(kind: &str) -> Result<&'static str> {
    match kind {
        "fact" => Ok("facts"),
        "decision" => Ok("decisions"),
        "experience" => Ok("experiences"),
        "procedure" => Ok("procedures"),
        _ => Err(err("invalid_input", "Unknown memory kind")),
    }
}

pub fn filename(date: NaiveDate, keywords: &str, collision: Option<&str>) -> Result<String> {
    if !(1..=9999).contains(&date.year())
        || keywords.len() > 64
        || !keywords.starts_with(|c: char| c.is_ascii_uppercase())
        || !keywords.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(err(
            "invalid_name",
            "Expected UTC calendar date and ASCII PascalCase keywords (1–64 characters)",
        ));
    }
    if collision.is_some_and(|s| {
        s.is_empty()
            || s.len() > 16
            || !s
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    }) {
        return Err(err(
            "invalid_name",
            "Expected lowercase ASCII alphanumeric collision key (1–16 characters)",
        ));
    }
    let day = date.year() as u32 * 10000 + date.month() * 100 + date.day();
    Ok(format!(
        "{:08}-{keywords}{}-{day:08}.md",
        99_999_999 - day,
        collision.map(|s| format!("-{s}")).unwrap_or_default()
    ))
}
#[derive(Debug)]
pub struct Input {
    pub grant: Grant,
    pub text: String,
    pub evidence: Evidence,
}
#[derive(Debug, Serialize)]
pub struct Fragment {
    pub source: Evidence,
    pub required: bool,
    pub reason: &'static str,
    pub text: String,
}
#[derive(Debug, Serialize)]
pub struct BudgetDeferral {
    pub path: String,
    pub source_bytes: usize,
    pub remaining_bytes: usize,
    pub reason: &'static str,
    pub next_step: &'static str,
}
#[derive(Debug, Serialize)]
pub struct Bundle {
    pub fragments: Vec<Fragment>,
    pub deferred: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub budget_deferrals: Vec<BudgetDeferral>,
    pub bytes_used: usize,
    pub budget_bytes: usize,
}
fn words(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() > 1)
        .map(str::to_lowercase)
        .collect()
}
/// Byte budget is for UTF-8 bodies, not protocol framing or model tokens.
pub fn plan(inputs: Vec<Input>, goal: &str, focus: &[String], budget: usize) -> Result<Bundle> {
    let targets = words(goal);
    let mut ranked: Vec<_> = inputs
        .into_iter()
        .map(|i| {
            let explicit = focus.contains(&i.grant.path);
            let path_hits = targets.intersection(&words(&i.grant.path)).count();
            let text_hits = targets.intersection(&words(&i.text)).count();
            let rank = (i.grant.required, explicit, path_hits, text_hits);
            (rank, i)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.grant.path.cmp(&b.1.grant.path)));
    let mut out = Bundle {
        fragments: vec![],
        deferred: vec![],
        budget_deferrals: vec![],
        bytes_used: 0,
        budget_bytes: budget,
    };
    for ((required, explicit, path_hits, text_hits), i) in ranked {
        if required && i.text.len() > budget - out.bytes_used {
            return Err(err(
                "budget_blocked",
                format!("Required source does not fit: {}", i.grant.path),
            ));
        }
        if i.text.len() > budget - out.bytes_used
            || !(required || explicit || path_hits + text_hits > 0)
        {
            if explicit {
                out.budget_deferrals.push(BudgetDeferral {
                    path: i.grant.path.clone(),
                    reason: "budget_exceeded",
                    source_bytes: i.text.len(),
                    remaining_bytes: budget - out.bytes_used,
                    next_step: "Increase --budget or use acf context page with the same --goal and this --path for a separate source-only read.",
                });
            }
            out.deferred.push(i.grant.path);
            continue;
        }
        out.bytes_used += i.text.len();
        out.fragments.push(Fragment {
            source: i.evidence,
            required,
            reason: if required {
                "required rule"
            } else if explicit {
                "explicit target"
            } else if path_hits > 0 {
                "path match"
            } else {
                "content match"
            },
            text: i.text,
        });
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 14).unwrap();
        assert_eq!(
            filename(d, "NameRules", None).unwrap(),
            "79738885-NameRules-20261114.md"
        );
        assert!(filename(d, "../X", None).is_err());
        let feb = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        assert!(
            filename(feb, "A", None).unwrap()
                < filename(feb.pred_opt().unwrap(), "A", None).unwrap()
        );
    }
}
