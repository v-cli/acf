use crate::{App, Mount, project, storage};
use acf_core::{Evidence, Result, Scope, err, hash, overview::*};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use std::collections::HashMap;

const RECORD_LIMIT: usize = 100;
const RECORD_BYTES: usize = 1024 * 1024;
const SOURCE_LIMIT: usize = 256;

#[derive(Deserialize)]
struct RecordMetadata {
    scope: Scope,
    sources: Vec<Evidence>,
}

impl App {
    pub fn overview(&self) -> Result<Overview> {
        let (_registry, mount) = self.active(false)?;
        self.overview_for_mount(&mount)
    }

    /// A read-only binding to the current host workspace and mount snapshot.
    pub fn overview_host_binding(&self) -> Result<String> {
        let (_registry, mount) = self.active(false)?;
        Ok(self.host_binding(&mount))
    }

    pub fn overview_for_host(&self, expected: &str) -> Result<Overview> {
        let (_registry, mount) = self.active(false)?;
        if self.host_binding(&mount) != expected {
            return Err(err(
                "host_scope_changed",
                "Host binding no longer matches the active mount",
            ));
        }
        self.overview_for_mount(&mount)
    }

    pub(crate) fn host_binding(&self, mount: &Mount) -> String {
        hash(
            serde_json::json!([
                "acf.overview-host.v1",
                self.p.root,
                self.p.identity,
                self.paths.data,
                mount
            ])
            .to_string()
            .as_bytes(),
        )
    }

    pub(crate) fn empty_overview() -> Overview {
        Overview {
            schema: "acf.overview",
            schema_version: 1,
            record_limit_per_kind: RECORD_LIMIT,
            source_check_limit: SOURCE_LIMIT,
            tasks: empty(),
            memories: empty(),
            runs: empty(),
        }
    }

    pub(crate) fn overview_for_mount(&self, mount: &Mount) -> Result<Overview> {
        let mut result = Self::empty_overview();
        let Some(db) = self.paths.state(&mount.scope, false, false)? else {
            return Ok(result);
        };
        // One consistent snapshot across categories; keep the sort in memory.
        db.execute_batch("PRAGMA temp_store=MEMORY; BEGIN;")
            .map_err(storage::db)?;
        let mut query = db
            .prepare(
                "SELECT revision, updated,
                        CASE WHEN length(CAST(body AS BLOB)) <= ?1 THEN body END
                 FROM records WHERE kind = ?2 ORDER BY updated DESC, id LIMIT ?3",
            )
            .map_err(storage::db)?;
        let mut checked = HashMap::<String, Option<String>>::new();
        for (kind, output) in [
            ("task", &mut result.tasks),
            ("memory", &mut result.memories),
            ("run", &mut result.runs),
        ] {
            let mut rows = query
                .query(rusqlite::params![RECORD_BYTES, kind, RECORD_LIMIT + 1])
                .map_err(storage::db)?;
            let mut examined = 0;
            let mut restricted = false;
            let mut latest = None;
            while let Some(row) = rows.next().map_err(storage::db)? {
                if examined == RECORD_LIMIT {
                    output.complete = false;
                    break;
                }
                examined += 1;
                let body: Option<String> = row.get(2).map_err(storage::db)?;
                let record: RecordMetadata = body
                    .and_then(|body| serde_json::from_str(&body).ok())
                    .ok_or_else(invalid_record)?;
                if record.scope.mount_id != mount.scope.mount_id
                    || record.scope.node_id != mount.scope.node_id
                {
                    return Err(invalid_record());
                }
                // Check every grant before opening any source. Withheld records
                // contribute neither counts nor latest timestamps or revisions.
                if record
                    .sources
                    .iter()
                    .any(|e| !project::is_granted(&mount.grants, &e.path))
                {
                    restricted = true;
                    continue;
                }
                let revision: u64 = row.get(0).map_err(storage::db)?;
                let updated: String = row.get(1).map_err(storage::db)?;
                let updated_at = DateTime::parse_from_rfc3339(&updated)
                    .map_err(|_| invalid_record())?
                    .with_timezone(&Utc);
                if revision == 0 {
                    return Err(invalid_record());
                }
                output.visible += 1;
                if latest.is_none_or(|at| at < updated_at) {
                    latest = Some(updated_at);
                    output.latest = Some(LatestRevision {
                        revision,
                        updated_at: updated_at.to_rfc3339_opts(SecondsFormat::AutoSi, true),
                    });
                }
                let mut pending = false;
                let needs_review = record.sources.into_iter().any(|e| {
                    if let Some(current) = checked.get(&e.path) {
                        return current.as_ref() != Some(&e.sha256);
                    }
                    if checked.len() == SOURCE_LIMIT {
                        pending = true;
                        return false;
                    }
                    let current = self.p.source(&e.path).ok().map(|(_, now)| now.sha256);
                    let mismatch = current.as_ref() != Some(&e.sha256);
                    checked.insert(e.path, current);
                    mismatch
                });
                if needs_review {
                    output.needs_review += 1;
                } else if pending {
                    output.review_unchecked += 1;
                }
            }
            output.state = if output.visible > 0 {
                OverviewState::Available
            } else if !output.complete {
                OverviewState::Incomplete
            } else if restricted {
                OverviewState::Restricted
            } else {
                OverviewState::Empty
            };
        }
        Ok(result)
    }
}

fn empty() -> RecordOverview {
    RecordOverview {
        complete: true,
        ..RecordOverview::default()
    }
}

fn invalid_record() -> acf_core::Error {
    err("database", "Invalid or oversized overview record")
}
