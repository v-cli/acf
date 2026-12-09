//! Project-provided routing is data, never an authority to open more files.
use crate::project;
use acf_core::{Grant, Result, err};
use serde::Deserialize;
use std::collections::BTreeMap;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Routes {
    schema_version: u32,
    route: Vec<Route>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    goal_contains: String,
    source: String,
    #[serde(default)]
    required: bool,
}
pub const PATH: &str = ".acf/routes.toml";
pub fn select(raw: &str, goal: &str, grants: &[Grant]) -> Result<BTreeMap<String, bool>> {
    let routes: Routes = toml::from_str(raw)
        .map_err(|_| err("invalid_routes", "Cannot parse approved .acf/routes.toml"))?;
    if routes.schema_version != 1 || routes.route.len() > 64 {
        return Err(err(
            "invalid_routes",
            "Expected route schema 1, at most 64 entries",
        ));
    }
    let mut out = BTreeMap::new();
    let goal = goal.to_lowercase();
    for r in routes.route {
        if r.goal_contains.trim().is_empty() || r.goal_contains.len() > 256 || r.source == PATH {
            return Err(err(
                "invalid_routes",
                "Invalid route trigger or recursive routing source",
            ));
        }
        if !goal.contains(&r.goal_contains.to_lowercase()) {
            continue;
        }
        if !project::is_granted(grants, &r.source) {
            if r.required {
                return Err(err("not_granted", "A required route has no source grant"));
            }
            continue;
        }
        out.entry(r.source)
            .and_modify(|required: &mut bool| *required |= r.required)
            .or_insert(r.required);
    }
    Ok(out)
}
