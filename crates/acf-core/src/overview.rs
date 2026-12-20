//! Versioned, content-free summaries of the current mount's private records.
use serde::Serialize;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverviewState {
    #[default]
    Empty,
    Available,
    Restricted,
    Incomplete,
}

#[derive(Debug, Serialize)]
pub struct LatestRevision {
    pub revision: u64,
    pub updated_at: String,
}

#[derive(Debug, Default, Serialize)]
pub struct RecordOverview {
    pub state: OverviewState,
    pub complete: bool,
    /// Counts are for visible records only, and are lower bounds if incomplete.
    pub visible: usize,
    pub needs_review: usize,
    pub review_unchecked: usize,
    pub latest: Option<LatestRevision>,
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub schema: &'static str,
    pub schema_version: u32,
    pub record_limit_per_kind: usize,
    pub source_check_limit: usize,
    pub tasks: RecordOverview,
    pub memories: RecordOverview,
    pub runs: RecordOverview,
}
