use crate::{App, project, storage, text, time};
use acf_core::{Result, err};
use serde_json::{Value, json};
use uuid::Uuid;
impl App {
    /// Narrow, reproducible verification: the fact BODY is a literal quotation.
    /// The title and any interpretation of that quotation are not verified.
    pub fn verify_quote(&self, id: Uuid, expected: u64, path: &str) -> Result<Value> {
        let (_lock, m) = self.active(true)?;
        let c = self
            .paths
            .state(&m.scope, true, false)?
            .ok_or_else(|| err("not_found", "Memory does not exist"))?;
        let mut record = storage::get(&c, "memory", id)?;
        if self.checked(&m, record.clone())?.get("record").is_none() {
            return Err(err("not_granted", "Memory evidence is restricted"));
        }
        if record["revision"].as_u64() != Some(expected) {
            return Err(err("revision_conflict", "Read the latest memory revision"));
        }
        if record["kind"] != "fact" {
            return Err(err(
                "invalid_input",
                "Only fact quotations support literal verification",
            ));
        }
        if !project::is_granted(&m.grants, path) {
            return Err(err("not_granted", "Verification source is not granted"));
        }
        let (source, evidence) = self.p.source(path)?;
        let body = record["body"]
            .as_str()
            .ok_or_else(|| err("database", "Invalid memory body"))?;
        if !source.contains(body) {
            return Err(err(
                "not_verified",
                "Quotation not found in the current source",
            ));
        }
        let at = time();
        record["updated_at"] = json!(at);
        record["revision"] = json!(expected + 1);
        record["status"] = json!("verified");
        record["verification"] =
            json!({"method":"literal-body-match","checked_at":at,"checked_by":"acf"});
        let refs = record["sources"]
            .as_array_mut()
            .ok_or_else(|| err("database", "Invalid memory references"))?;
        refs.retain(|e| e["path"] != path);
        refs.push(json!(evidence));
        storage::save(&c, "memory", id, expected, &at, &record)?;
        Ok(record)
    }
    pub fn search(&self, term: &str, include_candidates: bool) -> Result<Value> {
        text(term, 256)?;
        let (_c, m) = self.active(false)?;
        let mut results = vec![];
        if let Some(c) = self.paths.state(&m.scope, false, false)? {
            let mut stmt=c.prepare("SELECT body FROM records WHERE kind='memory' AND (instr(lower(json_extract(body,'$.title')),lower(?1)) OR instr(lower(json_extract(body,'$.body')),lower(?1))) ORDER BY updated DESC,id").map_err(storage::db)?;
            let mut rows = stmt.query([term]).map_err(storage::db)?;
            while let Some(r) = rows.next().map_err(storage::db)? {
                let raw: String = r.get(0).map_err(storage::db)?;
                let v: Value =
                    serde_json::from_str(&raw).map_err(|_| err("database", "Invalid memory"))?;
                if v["status"] != "verified" && !include_candidates {
                    continue;
                }
                let reviewed = self.checked(&m, v)?;
                if reviewed.get("record").is_some() && reviewed["needs_review"] == false {
                    results.push(reviewed);
                    if results.len() == 100 {
                        break;
                    }
                }
            }
        }
        Ok(json!({"items":results,"limit":100,"includes_candidates":include_candidates}))
    }
}
