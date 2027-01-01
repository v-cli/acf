//! Single-node use cases. No host or repository code execution.
#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("ACF supports Linux and Windows");
mod backup;
mod candidate;
mod context_page;
mod context_selection;
pub use context_selection::{ContextOptions, SkillSelection};
mod export;
#[cfg(target_os = "linux")]
mod grant_epoch;
mod index;
mod instructions;
mod markdown;
mod memory;
mod observed_run;
mod overview;
mod progress;
#[cfg(target_os = "linux")]
mod projection;
#[cfg(target_os = "linux")]
mod versioned_view;
pub use progress::SuccessReport;
#[cfg(target_os = "linux")]
mod overview_view;
mod project;
mod recovery;
mod routes;
mod shared_search;
mod shared_update;
#[cfg(target_os = "linux")]
mod snapshot_review;
mod status;
mod status_summary;
mod storage;
mod task_amend;
mod task_start;
pub use task_start::TaskStart;
#[cfg(windows)]
mod winfs;
use acf_core::{
    Evidence, Grant, Input, Memory, Result, RunRecord, Scope, TaskState, err, hash, plan,
};
use chrono::{SecondsFormat, Utc};
pub use markdown::document_frontmatter;
pub use observed_run::ObservedRun;
use project::Project;
use serde_json::{Value, json};
use std::path::Path;
use storage::{Connection, Mount};
pub use storage::{Migration, MigrationStatus, NoticeRow, NoticeStore, Roots, UserResources};
use uuid::Uuid;
fn time() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn val<T: serde::Serialize>(t: T) -> Result<Value> {
    serde_json::to_value(t).map_err(|_| err("internal", "Serialization failed"))
}
fn text(s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty() || s.len() > max || s.contains('\0') {
        Err(err("invalid_input", "Expected nonempty bounded text"))
    } else {
        Ok(())
    }
}
fn texts(v: &[String]) -> Result<()> {
    if v.len() > 32 {
        return Err(err("limit", "At most 32 entries"));
    }
    for s in v {
        text(s, 2048)?;
    }
    Ok(())
}
pub struct App {
    p: Project,
    paths: Roots,
}

#[derive(Default)]
pub struct InitOptions {
    pub install_instructions: bool,
    pub with_overview: bool,
    pub prepare_versions: bool,
}

#[derive(Default)]
struct InitExtras {
    #[cfg(target_os = "linux")]
    overview: Option<overview_view::InitialOverview>,
    #[cfg(target_os = "linux")]
    tracking_installed: Option<bool>,
}
impl App {
    pub fn open(path: &Path) -> Result<Self> {
        let p = Project::open(path)?;
        let paths = Roots::resolve()?;
        paths.check_project(&p)?;
        Ok(Self { p, paths })
    }
    fn preview_time(apply: Option<&str>) -> Result<i64> {
        let now = Utc::now().timestamp();
        match apply {
            Some(t) => t
                .split_once('.')
                .and_then(|(s, _)| s.parse::<i64>().ok())
                .filter(|n| *n <= now && *n >= now - 600)
                .ok_or_else(|| err("stale_preview", "Invalid or expired preview; preview again")),
            None => Ok(now),
        }
    }
    fn guard(&self, action: &str, details: &Value, apply: Option<&str>) -> Result<Option<Value>> {
        self.guard_at(action, details, apply, Self::preview_time(apply)?)
    }
    fn guard_at(
        &self,
        action: &str,
        details: &Value,
        apply: Option<&str>,
        issued: i64,
    ) -> Result<Option<Value>> {
        #[cfg(target_os = "linux")]
        let guard_identity = (&self.p.identity, &self.p.persistent_identity);
        #[cfg(windows)]
        let guard_identity = &self.p.identity;
        let digest = hash(
            json!([
                "acf.plan.v1",
                issued,
                action,
                self.p.root,
                guard_identity,
                self.paths.data,
                details
            ])
            .to_string()
            .as_bytes(),
        );
        let token = format!("{issued}.{digest}");
        match apply {
            None => Ok(Some(
                json!({"operation":action,"project":self.p.root,"details":details,"preview_token":token,"applied":false}),
            )),
            Some(s) if s == token => Ok(None),
            _ => Err(err(
                "stale_preview",
                "Preview is stale or belongs to another operation",
            )),
        }
    }
    fn registry(&self, lock: bool) -> Result<Option<Connection>> {
        self.registry_with_timeout(lock, None)
    }
    fn registry_with_timeout(
        &self,
        lock: bool,
        wait: Option<std::time::Duration>,
    ) -> Result<Option<Connection>> {
        let c = self.paths.registry(lock, false)?;
        if let Some(db) = &c {
            if let Some(wait) = wait {
                db.busy_timeout(wait).map_err(storage::db)?;
            }
            // Hold the grant snapshot through result construction. A revocation cannot
            // commit mid-read. Private writes serialize with grant changes.
            db.execute_batch(if lock { "BEGIN IMMEDIATE" } else { "BEGIN" })
                .map_err(storage::db)?
        }
        Ok(c)
    }
    fn lookup(&self, c: Option<&rusqlite::Connection>) -> Result<Option<Mount>> {
        match c {
            Some(db) => storage::mount(db, &self.p),
            None => Ok(None),
        }
    }
    fn active(&self, lock: bool) -> Result<(Connection, Mount)> {
        self.active_with_timeout(lock, None)
    }
    fn active_with_timeout(
        &self,
        lock: bool,
        wait: Option<std::time::Duration>,
    ) -> Result<(Connection, Mount)> {
        let c = self
            .registry_with_timeout(lock, wait)?
            .ok_or_else(|| err("not_attached", "Attach this project first"))?;
        let m = self
            .lookup(Some(&c))?
            .filter(|m| m.active)
            .ok_or_else(|| err("not_attached", "Project not attached"))?;
        let n = self.p.node()?;
        if self.mount_mismatch(&m, n.as_ref()).is_some() {
            return Err(err(
                "mount_conflict",
                "Project identity changed; no state accessed",
            ));
        }
        Ok((c, m))
    }
    fn private_commit_receipt(
        &self,
        registry: Connection,
        mount: &Mount,
        kind: &str,
        receipt: Value,
    ) -> Value {
        #[cfg(target_os = "linux")]
        {
            self.project_after_commit(registry, mount, kind, receipt)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (registry, mount, kind);
            receipt
        }
    }
    /// Recognize conventional entry points without reading their bodies or granting access.
    pub fn inspect(&self) -> Result<Value> {
        let mut suggestions = vec![];
        for (path, role) in [
            ("README.md", "overview"),
            ("AGENTS.md", "existing host instructions"),
            ("Cargo.toml", "Rust manifest"),
            ("pyproject.toml", "Python manifest"),
            ("package.json", "Node manifest"),
            ("go.mod", "Go manifest"),
        ] {
            if self.p.regular_entry(path)? {
                suggestions.push(json!({"path":path,"role":role,"authorized":false}));
            }
        }
        Ok(
            json!({"project":self.p.root,"source_candidates":suggestions,"discovery_only":true,"declaration":self.p.node()?}),
        )
    }
    pub fn status(&self) -> Result<Value> {
        let n = self.p.node()?;
        let r = self.registry(false)?;
        let m = self.lookup(r.as_deref())?;
        if m.as_ref().is_some_and(|m| m.active) {
            self.active(false)?;
        }
        Ok(json!({"project":self.p.root,"declaration":n,"mount":m}))
    }
    pub fn init(&self, apply: Option<&str>) -> Result<Value> {
        if self.p.has_acf()? {
            return Err(err("node_conflict", "Existing .acf is never overwritten"));
        }
        let reg = self.registry(apply.is_some())?;
        if self.lookup(reg.as_deref())?.is_some() {
            return Err(err(
                "mount_conflict",
                "Registered path already has a local identity",
            ));
        }
        if let Some(pre) = self.guard("node.init", &json!({"create":".acf/node.toml"}), apply)? {
            return Ok(pre);
        }
        Ok(json!({"applied":true,"node":self.p.init()?}))
    }
    /// Initialize an unregistered project, attach default read grants, and optionally
    /// install the managed instructions. A declaration left by an interrupted init can be reused.
    pub fn init_project(&self, options: &InitOptions, apply: Option<&str>) -> Result<Value> {
        #[cfg(not(target_os = "linux"))]
        if options.with_overview || options.prepare_versions {
            return Err(err(
                "unsupported",
                "Initialization with local views is only supported on Linux",
            ));
        }
        let issued = Self::preview_time(apply)?;
        let grants = project::grants(&project::DEFAULT_SOURCES.map(String::from), &[])?;
        let prepare = |db: Option<&rusqlite::Connection>| -> Result<_> {
            if self.lookup(db)?.is_some() {
                return Err(err(
                    "mount_conflict",
                    "Project is already registered. Use acf status and acf node attach --help to review or change grants.",
                ));
            }
            let node = self.p.node()?;
            let instructions = options
                .install_instructions
                .then(|| self.plan_instructions(true, None))
                .transpose()?;
            let details = json!({
                "declaration_path": ".acf/node.toml",
                "create_declaration": node.is_none(),
                "existing_declaration": node,
                "grants": grants,
                "instructions": instructions.as_ref().map(|plan| &plan.details),
            });
            let extras = InitExtras::default();
            #[cfg(target_os = "linux")]
            let (extras, details) = {
                let (mut extras, mut details) = (extras, details);
                if options.with_overview {
                    let view =
                        self.plan_initial_overview(node.as_ref().map(|n| n.node_id), issued)?;
                    details["local_overview"] = view.details();
                    extras.overview = Some(view);
                }
                if options.prepare_versions {
                    let ready = grant_epoch::tracking_installed(db)?;
                    details["version_tracking"] = json!({
                        "change": if ready {"unchanged"} else {"install_tracking"},
                        "scope": "local registry", "publication_authorized": false,
                        "notice": "Prepare grant generation tracking in the local registry. This does not authorize publication or private saves."
                    });
                    extras.tracking_installed = Some(ready);
                }
                (extras, details)
            };
            Ok((node, instructions, details, extras))
        };
        let r = self.registry(false)?;
        let (_, _, details, _) = prepare(r.as_deref())?;
        if let Some(pre) = self.guard_at("init", &details, apply, issued)? {
            return Ok(pre);
        }
        drop(r);
        let mut c = self.paths.registry(true, true)?.unwrap();
        let tx = c
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage::db)?;
        let (node, instructions, details, _extras) = prepare(Some(&tx))?;
        self.guard_at("init", &details, apply, issued)?;
        #[cfg(target_os = "linux")]
        if _extras.tracking_installed == Some(false) {
            grant_epoch::install_tracking(&tx)?;
        }
        let node = match node {
            Some(node) => node,
            None => self.p.init()?,
        };
        if self.p.node()?.map(|n| n.node_id) != Some(node.node_id) {
            return Err(err("stale_preview", "Node declaration changed"));
        }
        let m = Mount {
            scope: Scope {
                node_id: node.node_id,
                mount_id: Uuid::new_v4(),
            },
            external: false,
            identity: self.p.identity.clone(),
            active: true,
            grants,
        };
        storage::register(&tx, &self.p, &m)?;
        #[cfg(target_os = "linux")]
        if _extras.tracking_installed.is_some() {
            self.view_epoch(&tx, &m)?;
        }
        // Do not commit a mount if the reviewed instruction change cannot be applied.
        let instructions = instructions.map(|plan| plan.apply(self)).transpose()?;
        tx.commit().map_err(storage::db)?;
        let result = json!({"operation":"init","applied":true,"node":node,"mount":m,"instructions":instructions});
        #[cfg(target_os = "linux")]
        let result = {
            let mut result = result;
            drop(c);
            if let Some(ready) = _extras.tracking_installed {
                result["version_tracking"] = json!({"state":"ready","change":if ready {"unchanged"} else {"installed"},"publication_authorized":false});
            }
            if let Some(plan) = _extras.overview {
                result["local_overview"] = self.create_initial_overview(&m, plan).unwrap_or_else(|e| {
                    let state = if e.code == "view_durability_unknown" { "unknown" } else { "failed" };
                    json!({"state":state,"path":project::VIEW_PATH,"code":e.code,
                        "next_step":"Initialization succeeded; inspect the target with acf snapshot review overview before previewing acf overview --write-view."})
                });
            }
            result
        };
        Ok(result)
    }
    pub fn attach(
        &self,
        external: bool,
        sources: &[String],
        rules: &[String],
        apply: Option<&str>,
    ) -> Result<Value> {
        let grants = project::grants(sources, rules)?;
        let node = self.p.node()?;
        if external == node.is_some() {
            return Err(err(
                "invalid_target",
                "Use node init before attach, or --external only for an undeclared project",
            ));
        }
        // Initial preview never creates the registry. Recompute under the write lock before commit.
        let prepare = |old: &Option<Mount>| -> Result<Value> {
            if old.as_ref().is_some_and(|m| {
                m.identity != self.p.identity
                    || m.external != external
                    || node.as_ref().is_some_and(|n| n.node_id != m.scope.node_id)
            }) {
                return Err(err(
                    "mount_conflict",
                    "Path already belongs to another project identity",
                ));
            }
            let mut refs = vec![];
            let mut unavailable = vec![];
            for g in &grants {
                if project::directory_grant(&g.path) {
                    continue;
                }
                match self.p.source(&g.path) {
                    Ok((_, evidence)) => refs.push(evidence),
                    // Init grants README.md even before it exists. Retaining this
                    // optional grant does not increase the current permissions.
                    Err(_)
                        if g.path == "README.md"
                            && !g.required
                            && old.as_ref().is_some_and(|m| m.grants.contains(g)) =>
                    {
                        unavailable.push(&g.path);
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(
                json!({"external":external,"node":node,"previous":old,"replacement_grants":grants,"reviewed_sources":refs,"unavailable_sources":unavailable}),
            )
        };
        let r = self.registry(false)?;
        let prior = self.lookup(r.as_deref())?;
        let details = prepare(&prior)?;
        if let Some(pre) = self.guard("node.attach", &details, apply)? {
            return Ok(pre);
        }
        drop(r);
        let mut c = self.paths.registry(true, true)?.unwrap();
        let tx = c
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage::db)?;
        let old = self.lookup(Some(&tx))?;
        self.guard("node.attach", &prepare(&old)?, apply)?;
        if self.p.node()?.as_ref().map(|n| n.node_id) != node.as_ref().map(|n| n.node_id) {
            return Err(err("stale_preview", "Node declaration changed"));
        }
        let scope = old.map(|m| m.scope).unwrap_or_else(|| Scope {
            node_id: node.map(|n| n.node_id).unwrap_or_else(Uuid::new_v4),
            mount_id: Uuid::new_v4(),
        });
        let m = Mount {
            scope,
            external,
            identity: self.p.identity.clone(),
            active: true,
            grants,
        };
        storage::register(&tx, &self.p, &m)?;
        tx.commit().map_err(storage::db)?;
        Ok(json!({"applied":true,"mount":m}))
    }
    pub fn detach(&self, apply: Option<&str>) -> Result<Value> {
        let c = self
            .registry(apply.is_some())?
            .ok_or_else(|| err("not_attached", "Project not attached"))?;
        let m = self
            .lookup(Some(&c))?
            .filter(|m| m.active && m.identity == self.p.identity)
            .ok_or_else(|| err("not_attached", "No matching active mount"))?;
        if let Some(pre) = self.guard(
            "node.detach",
            &json!({"mount":m,"preserve":["project files","private records"]}),
            apply,
        )? {
            return Ok(pre);
        }
        c.execute(
            "UPDATE mounts SET active=0 WHERE mount=?",
            [m.scope.mount_id.to_string()],
        )
        .map_err(storage::db)?;
        c.execute_batch("COMMIT").map_err(storage::db)?;
        Ok(json!({"applied":true,"detached":m.scope.mount_id}))
    }
    fn evidence(&self, m: &Mount, paths: &[String]) -> Result<Vec<Evidence>> {
        if paths.len() > 32 {
            return Err(err("limit", "At most 32 evidence references"));
        }
        let mut refs = Vec::new();
        for p in paths {
            if !project::is_granted(&m.grants, p) {
                return Err(err(
                    "not_granted",
                    "Evidence is not in this mount's source grants",
                ));
            }
            refs.push(self.p.source(p)?.1)
        }
        Ok(refs)
    }
    fn context_inputs(
        &self,
        m: &Mount,
        goal: &str,
        focus: &[String],
        budget: usize,
        focused_only: bool,
    ) -> Result<context_page::Inputs> {
        text(goal, 4096)?;
        if budget > 256 * 1024 {
            return Err(err("limit", "Maximum context body budget is 256 KiB"));
        }
        texts(focus)?;
        if focus.iter().any(|f| !project::is_granted(&m.grants, f)) {
            return Err(err("not_granted", "Target not in source grants"));
        }
        if ((!focused_only || m.external)
            && focus.iter().any(|f| shared_search::is_knowledge_path(f)))
            || m.grants
                .iter()
                .any(|g| g.required && shared_search::is_knowledge_path(&g.path))
        {
            return Err(err(
                "invalid_path",
                "Shared knowledge is data, not a bundle source or required rule; use --project-memory or an explicit page read on a declared mount",
            ));
        }
        let mut ins = vec![];
        let mut missing = vec![];
        let mut cargo_name = None;
        let (mut routed, route_source) = if m.grants.iter().any(|g| g.path == routes::PATH) {
            let (raw, source) = self.p.source(routes::PATH)?;
            (routes::select(&raw, goal, &m.grants)?, Some(source))
        } else {
            (Default::default(), None)
        };
        // Even an approved route cannot make shared candidate data a context rule.
        if routed
            .iter()
            .any(|(path, required)| *required && shared_search::is_knowledge_path(path))
        {
            return Err(err(
                "invalid_routes",
                "A shared candidate cannot be a required route",
            ));
        }
        routed.retain(|path, _| !shared_search::is_knowledge_path(path));
        // Directory grants authorize explicitly named files, not enumeration.
        let mut selected: std::collections::BTreeMap<_, _> = m
            .grants
            .iter()
            .filter(|g| {
                !project::directory_grant(&g.path)
                    && g.path != routes::PATH
                    && !shared_search::is_knowledge_path(&g.path)
            })
            .map(|g| (g.path.clone(), g.clone()))
            .collect();
        for path in focus
            .iter()
            .chain(routed.keys())
            .filter(|p| p.as_str() != routes::PATH)
        {
            selected.entry(path.clone()).or_insert_with(|| Grant {
                path: path.clone(),
                required: false,
            });
        }
        for mut g in selected.into_values() {
            g.required |= routed.get(&g.path).copied().unwrap_or(false);
            if focused_only && !g.required && !focus.contains(&g.path) {
                continue;
            }
            match self.p.source(&g.path) {
                Ok((text, evidence)) => {
                    if g.path == "Cargo.toml" {
                        cargo_name = text.parse::<toml::Value>().ok().and_then(|v| {
                            v.get("package")?.get("name")?.as_str().map(str::to_owned)
                        });
                    }
                    ins.push(Input {
                        grant: g.clone(),
                        text,
                        evidence,
                    })
                }
                Err(_) if g.required => {
                    return Err(err(
                        "required_unavailable",
                        "A required rule cannot be read",
                    ));
                }
                Err(_) => missing.push(g.path.clone()),
            }
        }
        Ok(context_page::Inputs {
            ins,
            missing,
            cargo_name,
            routed,
            route_source,
        })
    }
    pub fn context(
        &self,
        goal: &str,
        focus: &[String],
        budget: usize,
        options: ContextOptions<'_>,
    ) -> Result<Value> {
        let ContextOptions {
            explain,
            task,
            memory,
            ..
        } = options;
        if let Some(term) = options.project_memory {
            text(term, 256)?;
        }
        let (_lock, m) = self.active(false)?;
        let context_page::Inputs {
            ins,
            missing,
            cargo_name,
            routed,
            route_source,
        } = self.context_inputs(&m, goal, focus, budget, false)?;
        // Manifest evidence influences selection on build/test/package tasks, not just the banner.
        let mut targets = focus.to_vec();
        targets.extend(routed.keys().cloned());
        let goal_lower = goal.to_lowercase();
        if cargo_name.is_some()
            && ["build", "test", "cargo", "package"]
                .iter()
                .any(|w| goal_lower.contains(w))
        {
            targets.push("Cargo.toml".into())
        }
        // A requested checkpoint consumes the same byte budget as file bodies.
        // Do not silently inject a stale checkpoint's hypotheses as current context.
        let task_state = if let Some(id) = task {
            let c = self.state(&m.scope, false)?;
            let review = self.checked(&m, storage::get(&c, "task", id)?)?;
            if review.get("record").is_none() {
                return Err(err("not_granted", "Task evidence is restricted"));
            }
            if review["needs_review"] == true {
                Some(
                    json!({"task_id":id,"needs_review":true,"source_review":review["source_review"]}),
                )
            } else {
                Some(review)
            }
        } else {
            None
        };
        let task_bytes = task_state.as_ref().map_or(0, |v| v.to_string().len());
        let recalled = if let Some(id) = memory {
            let c = self.state(&m.scope, false)?;
            let v = self.checked(&m, storage::get(&c, "memory", id)?)?;
            if v.get("record").is_none() {
                return Err(err("not_granted", "Memory evidence is restricted"));
            }
            if v["needs_review"] != false || v["record"]["status"] != "verified" {
                return Err(err(
                    "not_verified",
                    "Only current verified memory can be recalled into a bundle",
                ));
            }
            Some(
                json!({"id":id,"revision":v["record"]["revision"],"quotation":v["record"]["body"],"verification":v["record"]["verification"],"sources":v["record"]["sources"]}),
            )
        } else {
            None
        };
        let memory_bytes = recalled.as_ref().map_or(0, |v| v.to_string().len());
        let available = budget
            .checked_sub(task_bytes + memory_bytes)
            .ok_or_else(|| err("budget_blocked", "Requested task exceeds budget"))?;
        let plan = plan(ins, goal, &targets, available)?;
        let capabilities = self.context_selection(&m, available - plan.bytes_used, options)?;
        let mut bundle = val(plan)?;
        if explain {
            for f in bundle["fragments"].as_array_mut().unwrap() {
                f.as_object_mut().unwrap().remove("text");
            }
        }
        Ok(
            json!({"scope":m.scope,"goal":goal,"bundle":bundle,"routes":routed,"route_source":route_source,"task":if explain{None}else{task_state},"task_bytes":task_bytes,"memory":if explain{None}else{recalled},"memory_bytes":memory_bytes,"unavailable":missing,"mode":if explain{"explanation"}else{"returned"},"host_injection":"unknown","capability_selection":capabilities}),
        )
    }
    fn state(&self, s: &Scope, write: bool) -> Result<Connection> {
        self.paths
            .state(s, write, write)?
            .ok_or_else(|| err("not_found", "No records in this mount"))
    }
    pub fn checkpoint(
        &self,
        id: Option<Uuid>,
        expected: u64,
        goal: &str,
        hypotheses: Vec<String>,
        next: Vec<String>,
        paths: &[String],
    ) -> Result<Value> {
        text(goal, 4096)?;
        texts(&hypotheses)?;
        texts(&next)?;
        if id.is_some() != (expected > 0) || expected >= i64::MAX as u64 {
            return Err(err(
                "invalid_input",
                "Updates require task ID and current positive revision",
            ));
        }
        let (_lock, m) = self.active(true)?;
        let sources = self.evidence(&m, paths)?;
        let c = self
            .paths
            .state(&m.scope, true, id.is_none())?
            .ok_or_else(|| err("not_found", "Unknown task"))?;
        let at = time();
        let created = if let Some(id) = id {
            let v = storage::get(&c, "task", id)?;
            if self.checked(&m, v.clone())?.get("record").is_none() {
                return Err(err("not_granted", "Cannot revise a restricted task"));
            }
            if v["revision"].as_u64() != Some(expected) {
                return Err(err("revision_conflict", "Stale task revision"));
            }
            v["created_at"]
                .as_str()
                .ok_or_else(|| err("database", "Invalid task timestamp"))?
                .into()
        } else {
            at.clone()
        };
        let id = id.unwrap_or_else(Uuid::new_v4);
        let v = val(TaskState {
            schema: "acf.task-state".into(),
            schema_version: 1,
            task_id: id,
            created_at: created,
            updated_at: at.clone(),
            revision: expected + 1,
            visibility: "private".into(),
            goal: goal.into(),
            scope: m.scope,
            hypotheses,
            next_actions: next,
            sources,
        })?;
        storage::save(&c, "task", id, expected, &at, &v)?;
        Ok(v)
    }
    fn checked(&self, m: &Mount, mut record: Value) -> Result<Value> {
        let refs: Vec<Evidence> = serde_json::from_value(record["sources"].clone())
            .map_err(|_| err("database", "Invalid evidence"))?;
        let mut review = vec![];
        let mut visible = vec![];
        let mut withheld = false;
        for e in refs {
            if !project::is_granted(&m.grants, &e.path) {
                withheld = true;
                continue;
            }
            let state = match self.p.source(&e.path) {
                Ok((_, now)) if now == e => "current",
                Ok(_) => "changed",
                Err(_) => "unavailable",
            };
            review.push(json!({"path":e.path,"state":state}));
            visible.push(e)
        }
        if withheld {
            return Ok(
                json!({"state":"restricted","message":"Record withheld because an evidence grant was revoked"}),
            );
        }
        record["sources"] = json!(visible);
        Ok(
            json!({"record":record,"source_review":review,"needs_review":review.iter().any(|v|v["state"]!="current")}),
        )
    }
    pub fn read_record(&self, kind: &str, id: Uuid) -> Result<Value> {
        let (_c, m) = self.active(false)?;
        let state = self.state(&m.scope, false)?;
        self.checked(&m, storage::get(&state, kind, id)?)
    }
    pub fn list(&self, kind: &str) -> Result<Value> {
        let (_c, m) = self.active(false)?;
        let mut rows = vec![];
        if let Some(c) = self.paths.state(&m.scope, false, false)? {
            for v in storage::list(&c, kind)? {
                let v = self.checked(&m, v)?;
                if v.get("record").is_some() {
                    rows.push(v)
                }
            }
        }
        Ok(json!({"items":rows,"limit":100}))
    }
    pub fn note(&self, kind: &str, title: &str, body: &str, paths: &[String]) -> Result<Value> {
        acf_core::memory_folder(kind)?;
        text(title, 256)?;
        text(body, 8192)?;
        let (_r, m) = self.active(true)?;
        let refs = self.evidence(&m, paths)?;
        let c = self.state(&m.scope, true)?;
        let at = time();
        let id = Uuid::new_v4();
        let v = val(Memory {
            schema: "acf.memory".into(),
            schema_version: 1,
            id,
            created_at: at.clone(),
            updated_at: at.clone(),
            revision: 1,
            kind: kind.into(),
            title: title.into(),
            status: "candidate".into(),
            visibility: "private".into(),
            scope: m.scope,
            sources: refs,
            body: body.into(),
        })?;
        storage::save(&c, "memory", id, 0, &at, &v)?;
        Ok(v)
    }
    pub fn run(&self, task: Uuid, action: &str, outcome: &str, paths: &[String]) -> Result<Value> {
        text(action, 2048)?;
        if !matches!(outcome, "unknown" | "succeeded" | "failed" | "cancelled") {
            return Err(err("invalid_input", "Unknown run outcome"));
        }
        let (_r, m) = self.active(true)?;
        let refs = self.evidence(&m, paths)?;
        if outcome == "succeeded" && refs.is_empty() {
            return Err(err("invalid_input", "Reported success requires evidence"));
        }
        let c = self.state(&m.scope, false)?;
        let parent = storage::get(&c, "task", task)?;
        if self.checked(&m, parent)?.get("record").is_none() {
            return Err(err("not_granted", "Task evidence is restricted"));
        }
        drop(c);
        let c = self.state(&m.scope, true)?;
        let at = time();
        let id = Uuid::new_v4();
        let v = val(RunRecord {
            schema: "acf.run-record".into(),
            schema_version: 1,
            run_id: id,
            created_at: at.clone(),
            updated_at: at.clone(),
            revision: 1,
            task_id: task,
            visibility: "private".into(),
            action: action.into(),
            outcome: outcome.into(),
            scope: m.scope,
            sources: refs,
        })?;
        storage::save(&c, "run", id, 0, &at, &v)?;
        Ok(v)
    }
    /// Create an independent shared document, never implicitly promote or copy a private record.
    pub fn share(
        &self,
        kind: &str,
        title: &str,
        body: &str,
        keywords: &str,
        language: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        markdown::publication_language(language)?;
        text(title, 256)?;
        text(body, 8192)?;
        if title.contains(['\r', '\n']) || body.contains("{{") {
            return Err(err(
                "invalid_input",
                "Expected single-line title and completed content",
            ));
        }
        let folder = acf_core::memory_folder(kind)?;
        let (_lock, m) = self.active(apply.is_some())?;
        if m.external {
            return Err(err(
                "not_granted",
                "External mount may not write project files",
            ));
        }
        let now = Utc::now();
        let at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut name = acf_core::filename(now.date_naive(), keywords, None)?;
        if self.p.name_taken("knowledge", folder, &name)? {
            let digest = hash(json!([title, body]).to_string().as_bytes());
            name = acf_core::filename(now.date_naive(), keywords, Some(&digest[..8]))?;
            if self.p.name_taken("knowledge", folder, &name)? {
                return Err(err(
                    "name_conflict",
                    "Record name already exists; inspect before creating again",
                ));
            }
        }
        let path = format!(".acf/knowledge/{folder}/{name}");
        let summary = markdown::summary(body);
        let details = json!({"mount":m.scope,"create":path,"title":title,"kind":kind,"summary":summary,"body":body,"language":language,"status":"candidate","visibility":"project"});
        if let Some(pre) = self.guard("memory.share-new", &details, apply)? {
            return Ok(pre);
        }
        let id = Uuid::new_v4();
        let header = markdown::frontmatter(&format!(
            "schema: acf.memory\nschema_version: 1\nid: \"{id}\"\ncreated_at: \"{at}\"\nupdated_at: \"{at}\"\nrevision: 1\nkind: {kind}\ntitle: {}\nsummary: {}\nstatus: candidate\nvisibility: project\nscope:\n  node_id: \"{}\"\nsources: []\nverification:\n  method: null\n  checked_at: null\n  checked_by: null",
            markdown::scalar(title),
            markdown::scalar(&summary),
            m.scope.node_id
        ));
        let md = format!("{header}\n{body}\n");
        self.p.publish("knowledge", folder, &name, &md)?;
        Ok(
            json!({"applied":true,"id":id,"path":path,"revision":1,"search":{
                "scope":"project",
                "source":path,
                "guidance":"Project search requires an exact source grant. Check status and retain all existing sources and rules in any node attach preview."
            }}),
        )
    }
}
