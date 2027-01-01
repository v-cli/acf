//! Thin CLI adapter; the same runtime operations serve people and agent tools.
mod activation;
mod managed;
mod notices;
mod update;
use acf_core::{Result, err, filename};
use acf_runtime::{
    App, ContextOptions, InitOptions, Migration, ObservedRun, Roots, SkillSelection, UserResources,
};
use chrono::{NaiveDate, Utc};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};
use uuid::Uuid;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SKILLS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/skills.rs"));
const DEVELOPMENT_SKILL: &str = "skill/human-efficient-development";
const DEVELOPMENT_KEYWORDS: &[&str] = &["build", "cargo", "refactor", "regression", "test"];
const RESOURCES: &[(&str, &str)] = &[
    (
        "pi-receipts",
        include_str!("../integrations/pi/acf-receipts.ts"),
    ),
    (
        "fact",
        include_str!("../resources/templates/memory/fact.md.tmpl"),
    ),
    (
        "decision",
        include_str!("../resources/templates/memory/decision.md.tmpl"),
    ),
    (
        "experience",
        include_str!("../resources/templates/memory/experience.md.tmpl"),
    ),
    (
        "procedure",
        include_str!("../resources/templates/memory/procedure.md.tmpl"),
    ),
    (
        "task",
        include_str!("../resources/templates/task/state.json.tmpl"),
    ),
    (
        "run",
        include_str!("../resources/templates/run/record.json.tmpl"),
    ),
    (
        "report",
        include_str!("../resources/templates/run/report.md.tmpl"),
    ),
];
#[derive(Parser)]
#[command(
    version,
    before_help = " ",
    about = "ACF (Agent Context Forge) — Build project context and resume agent tasks locally",
    long_about = "ACF (Agent Context Forge) — Build project context and resume agent tasks locally.\n\nSelect project files an agent may read, build context for a specific goal, and save a private checkpoint. When you resume a task, ACF checks whether its sources have changed. This alpha supports Linux and Windows."
)]
struct Cli {
    /// Emit one machine-readable JSON response.
    #[arg(long, global = true)]
    json: bool,
    /// Skip interactive prompts and optional startup notices
    #[arg(long, global = true)]
    non_interactive: bool,
    /// Use this project root without searching parent directories.
    #[arg(long, global = true, default_value = ".")]
    project: PathBuf,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Show the ACF software and protocol versions.
    Version,
    /// Check releases or explicitly upgrade a managed installation from GitHub or a local bundle.
    Update(managed::UpdateArgs),
    /// List the operations supported by this build.
    Capabilities,
    /// Show the data, cache, and user resource locations without creating them.
    Paths,
    /// Manage user resource folders without loading or executing their contents.
    #[command(subcommand)]
    User(User),
    /// Show the project declaration, local mount, and source grants.
    Status {
        /// Diagnose declaration, mount and instruction status without opening private records or writing files.
        #[arg(long)]
        explain: bool,
        /// Check activation, policy and local overview status without opening private records.
        #[arg(long, conflicts_with = "explain")]
        runtime: bool,
        /// Preview writing .acf/status.local.md (requires a valid project declaration).
        #[arg(long, conflicts_with_all = ["explain", "runtime"])]
        write_summary: bool,
        /// Also disclose active project-relative grant paths in the summary.
        #[arg(long, requires = "write_summary")]
        include_grant_paths: bool,
        /// Apply only the exact reviewed summary preview.
        #[arg(long, requires_all = ["write_summary", "yes"])]
        apply: Option<String>,
        /// Confirm writing the reviewed summary; requires --apply.
        #[arg(long, requires = "apply")]
        yes: bool,
    },
    /// Summarize visible private tasks, memories and runs (read-only by default).
    Overview {
        /// Preview creating a local Markdown overview; never replace an existing file.
        #[arg(long, group = "overview_writer", conflicts_with_all = ["host_binding", "expect_host_binding"])]
        write_view: bool,
        /// Preview installing local grant generation tracking; no file publication.
        #[arg(long, group = "overview_writer", conflicts_with_all = ["write_view", "write_version", "check_view", "latest_version", "host_binding", "expect_host_binding"])]
        prepare_versions: bool,
        /// Preview creating one new versioned local overview; never replace a file.
        #[arg(long, group = "overview_writer", conflicts_with_all = ["write_view", "check_view", "latest_version", "host_binding", "expect_host_binding"])]
        write_version: bool,
        /// Locate the latest confirmed version without writing or returning its body.
        #[arg(long, conflicts_with_all = ["write_view", "check_view", "host_binding", "expect_host_binding"])]
        latest_version: bool,
        /// Compare a fixed local overview with live aggregate counts without writing.
        #[arg(long, conflicts_with_all = ["write_view", "host_binding", "expect_host_binding"])]
        check_view: bool,
        /// Return only a read-only binding to this workspace and current mount.
        #[arg(long, conflicts_with = "expect_host_binding")]
        host_binding: bool,
        /// Return live counts only if this read-only host binding still matches.
        #[arg(long)]
        expect_host_binding: Option<String>,
        /// Apply only the exact reviewed view preview.
        #[arg(long, requires_all = ["overview_writer", "yes"])]
        apply: Option<String>,
        /// Confirm creating the reviewed view; requires --apply.
        #[arg(long, requires = "apply")]
        yes: bool,
    },
    /// Inspect a fixed local Markdown snapshot before manual cleanup.
    #[command(subcommand)]
    Snapshot(Snapshot),
    /// Manage separately approved automatic versioned views (Linux).
    #[cfg(target_os = "linux")]
    #[command(subcommand)]
    ViewAuto(ViewAuto),
    /// Identify project files to consider before granting access.
    Inspect,
    /// Set up a project with default read grants, instructions, and optional local views.
    #[command(
        long_about = "Initialize the current project (or --project), register a local mount, and install project instructions in AGENTS.md (like acf on). Use --no-instructions to leave AGENTS.md untouched. Without confirmation, no changes are made.\n\nDefault read grants: README.md, docs/, and .docs/. Files and folders need not exist yet and are not created. On Linux, --with-overview creates an English initial snapshot and --prepare-versions prepares version tracking. These options do not approve capture, private saves, automatic publication or sharing. Use context build --path to select a file inside a granted folder; ACF does not scan it.",
        after_help = "Quick setup: acf init --yes\nLinux setup with an initial view: acf init --with-overview --yes\nReview first: acf init --preview --json, then acf init --apply <token> --yes (repeat the selected options)\nReview grants: acf status --json\nAdd a grant: acf node attach --source README.md --source docs/ --source .docs/ --source path/to/file.md --json\n  Attach replaces all grants. Keep all existing --source and --rule entries you still need.\n  Apply the reviewed list by repeating it with --apply <token> --yes. See acf node attach --help."
    )]
    Init {
        /// Show the proposed declaration, grants, and instruction changes without writing.
        #[arg(long, conflicts_with = "yes")]
        preview: bool,
        /// Do not install or change project instructions.
        #[arg(long)]
        no_instructions: bool,
        /// Create an English .acf/local/overview.md without replacing any file (Linux).
        #[arg(long)]
        with_overview: bool,
        /// Prepare local version tracking without authorizing publication (Linux).
        #[arg(long)]
        prepare_versions: bool,
        #[command(flatten)]
        write: SwitchArgs,
    },
    /// Check for source changes or refresh cached fingerprints.
    #[command(subcommand)]
    Index(Index),
    /// Read an embedded resource without installing it.
    Resource { name: String },
    /// Prepare names and front matter for Markdown under docs/ or .docs/ without writing files.
    #[command(subcommand)]
    Doc(Doc),
    /// Manage the optional English ACF block in project agent instructions.
    #[command(subcommand)]
    Instructions(Instructions),
    /// Manage project instructions and show optional setup steps in a terminal; never attach a mount.
    On {
        #[command(flatten)]
        policy: InstructionPolicy,
        #[command(flatten)]
        switch: SwitchArgs,
    },
    /// Preview and confirm removal of project instructions; does not disable a mount.
    Off(SwitchArgs),
    /// Create or recover a project declaration, attach a local mount, or detach it.
    #[command(subcommand)]
    Node(Node),
    /// Build a context bundle or explain why sources were selected.
    #[command(subcommand)]
    Context(Context),
    /// Save checkpoints and resume tasks against current project sources.
    #[command(subcommand)]
    Task(Task),
    /// Manage private knowledge or shared Markdown notes.
    #[command(subcommand)]
    Memory(Memory),
    /// Record task outcomes and export reviewed summaries.
    #[command(subcommand)]
    Run(Run),
    /// Create, inspect, or restore explicit local snapshots of private records.
    #[command(subcommand)]
    Backup(Backup),
}
#[cfg(target_os = "linux")]
#[derive(Subcommand)]
enum ViewAuto {
    /// Read the current local authorization without writing.
    Status,
    /// Preview a ten-minute, eight-version local view authorization.
    Enable {
        /// Select which freshly committed, reviewed private records trigger publication. Repeatable.
        #[arg(long, required = true, value_parser = ["tasks", "runs", "memories"])]
        after: Vec<String>,
        #[command(flatten)]
        write: Apply,
    },
    /// Preview stopping future automatic publication without deleting any files.
    Stop(Apply),
}
#[derive(Subcommand)]
enum Snapshot {
    /// Check the snapshot and its working copy without changing any files.
    Review {
        /// The fixed overview or status snapshot; arbitrary paths are not accepted.
        #[arg(value_parser = ["overview", "status"])]
        target: String,
    },
}
#[derive(Args)]
struct Apply {
    /// Apply only the exact reviewed preview token.
    #[arg(long, requires = "yes")]
    apply: Option<String>,
    #[arg(long, requires = "apply")]
    yes: bool,
}
#[derive(Args)]
struct SwitchArgs {
    /// Apply only the exact reviewed preview token.
    #[arg(long, requires = "yes")]
    apply: Option<String>,
    /// Apply without prompting, generating a fresh preview unless --apply is given.
    #[arg(long)]
    yes: bool,
}
#[derive(Args)]
struct InstructionPolicy {
    /// Standing permission to persist ACF records (default: require separate approval on first install). Does not restrict editing AGENTS.md.
    #[arg(long, value_parser = ["read-only", "private", "shared"])]
    policy: Option<String>,
}
#[derive(Subcommand)]
enum Instructions {
    /// Preview or install the managed instructions, preserving other content.
    Install {
        #[command(flatten)]
        policy: InstructionPolicy,
        #[command(flatten)]
        write: Apply,
    },
    /// Preview or remove the managed instructions without changing grants or records.
    Remove(Apply),
    /// Check the instruction file and its policy without changing it.
    Status,
}
#[derive(Subcommand)]
enum Doc {
    /// Return a filename and starter YAML front matter without writing files.
    Name {
        /// Meaningful ASCII PascalCase keywords (1–64 characters).
        #[arg(long)]
        keywords: String,
        /// Known UTC creation date (YYYYMMDD); defaults to today in UTC.
        #[arg(long)]
        created_date: Option<String>,
        /// Optional lowercase ASCII alphanumeric suffix (1–16 characters) for a collision.
        #[arg(long)]
        collision_key: Option<String>,
        /// Human-readable title; defaults to the filename keywords.
        #[arg(long)]
        title: Option<String>,
        /// Short description of the document's purpose and key findings.
        #[arg(long)]
        summary: Option<String>,
    },
}
#[derive(Subcommand)]
enum Backup {
    /// Preview a private snapshot of the current mount's records.
    Create(Apply),
    /// Validate a backup and show metadata without exposing record contents.
    Inspect { id: String },
    /// Import into an empty active mount of the same logical node without granting access.
    Restore {
        id: String,
        #[command(flatten)]
        write: Apply,
    },
}
#[derive(Subcommand)]
enum Node {
    /// Preview or create a minimal ACF node declaration.
    Init(Apply),
    /// Restore a missing declaration for the same registered working copy without changing its mount.
    RestoreDeclaration(Apply),
    /// Register this project and replace its list of readable sources.
    Attach {
        #[arg(long)]
        external: bool,
        /// Readable project-relative text path, or docs/ or .docs/ for on-demand reads. Repeatable; replaces the grant list.
        #[arg(long)]
        source: Vec<String>,
        /// Always included; failure or insufficient budget blocks the request.
        #[arg(long)]
        rule: Vec<String>,
        #[command(flatten)]
        write: Apply,
    },
    /// Disable the local mount without deleting project files or private records.
    Detach(Apply),
}
#[derive(Args)]
struct Query {
    /// Search exact-granted shared candidates for TERM; include metadata, not file bodies.
    #[arg(long, value_name = "TERM")]
    project_memory: Option<String>,
    /// Disable automatic built-in skill selection for this call; explicit options still apply.
    #[arg(long)]
    no_auto: bool,
    /// Include an explicitly selected verified, current memory quotation.
    #[arg(long)]
    memory: Option<Uuid>,
    /// Include this mount's reviewed checkpoint within the same byte budget.
    #[arg(long)]
    task: Option<Uuid>,
    #[arg(long)]
    goal: String,
    #[arg(long = "path")]
    focus: Vec<String>,
    #[arg(long, default_value_t = 16384)]
    budget: usize,
}
#[derive(Subcommand)]
enum Index {
    /// Compare current sources with cached fingerprints without writing.
    Status,
    /// Update fingerprints in the local cache.
    Refresh {
        #[arg(long)]
        yes: bool,
    },
}
#[derive(Subcommand)]
enum Context {
    /// Return source text and evidence within the requested byte budget.
    Build(Query),
    /// Show selection reasons without returning the source text.
    Explain(Query),
    /// Read one granted source in UTF-8 pages alongside unsplit required rules.
    Page {
        #[arg(long)]
        goal: String,
        #[arg(long)]
        path: String,
        #[arg(long, default_value_t = 16384)]
        budget: usize,
        /// Continue using next_cursor from the previous page of this source and goal.
        #[arg(long)]
        cursor: Option<String>,
    },
}
#[derive(Subcommand)]
enum Task {
    /// Return the only current visible checkpoint, or explain why a choice or review is needed.
    Resolve {
        /// Also review the latest separately approved success report for this task.
        #[arg(long)]
        include_progress: bool,
        /// Restrict the read to this exact workspace and mount snapshot.
        #[arg(long)]
        expect_host_binding: Option<String>,
    },
    /// Preview or apply a private first checkpoint for a stable host event (no task ID required).
    Start {
        /// Unique opaque event UUID. Keep it unchanged on retry.
        #[arg(long)]
        event: Uuid,
        /// Binding from overview --host-binding in this working copy.
        #[arg(long)]
        expect_host_binding: String,
        #[arg(long)]
        goal: String,
        #[arg(long)]
        next: Vec<String>,
        #[arg(long)]
        source: Vec<String>,
        #[command(flatten)]
        write: Apply,
    },
    /// Save a new checkpoint or replace one at the expected revision.
    Checkpoint {
        #[arg(long, requires = "expected")]
        task: Option<Uuid>,
        #[arg(long, requires = "task")]
        expected: Option<u64>,
        #[arg(long)]
        goal: String,
        #[arg(long)]
        hypothesis: Vec<String>,
        #[arg(long)]
        next: Vec<String>,
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Preview changing only the next actions of an existing private checkpoint.
    AmendNext {
        #[arg(long)]
        task: Uuid,
        /// Current positive revision of the selected checkpoint.
        #[arg(long)]
        expected: u64,
        /// Only prepare or apply changes under this workspace and grant snapshot.
        #[arg(long)]
        expect_host_binding: Option<String>,
        /// Append this exact action if absent. Repeat for several actions.
        #[arg(long)]
        add_next: Vec<String>,
        /// Remove all exact matches for this action. Repeat for several actions.
        #[arg(long)]
        remove_next: Vec<String>,
        #[command(flatten)]
        write: Apply,
    },
    /// Read a checkpoint and check its sources for changes.
    Resume { id: Uuid },
    /// List task checkpoints for this mount.
    List,
}
#[derive(ValueEnum, Clone)]
enum Kind {
    Fact,
    Decision,
    Experience,
    Procedure,
}
impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Decision => "decision",
            Self::Experience => "experience",
            Self::Procedure => "procedure",
        }
    }
}
#[derive(Args)]
struct Note {
    #[arg(long, value_enum)]
    kind: Kind,
    #[arg(long)]
    title: String,
    #[arg(long)]
    body: String,
}
#[derive(Clone, ValueEnum)]
enum MemorySearchScope {
    /// Search private records in the current mount.
    Private,
    /// Search explicitly granted shared candidates in the current project.
    Project,
}
#[derive(Subcommand)]
enum Memory {
    /// Find knowledge matching a word or phrase within one scope.
    Search {
        term: String,
        #[arg(long, value_enum, default_value = "private")]
        scope: MemorySearchScope,
        /// Include candidates in private search; project search always includes them.
        #[arg(long)]
        include_candidates: bool,
    },
    /// Verify that a fact's exact text appears in a granted source.
    VerifyQuote {
        id: Uuid,
        #[arg(long)]
        expected: u64,
        #[arg(long)]
        source: String,
        #[arg(long)]
        yes: bool,
    },
    /// Save a private candidate without publishing it.
    Add {
        #[command(flatten)]
        note: Note,
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Preview a private evidence-backed candidate, or save the exact approved preview.
    Propose {
        #[command(flatten)]
        note: Note,
        /// Restrict preview, duplicate lookup and application to the approved mount snapshot.
        #[arg(long)]
        expect_host_binding: Option<String>,
        /// Granted project source; repeat to cite more than one.
        #[arg(long, required = true)]
        source: Vec<String>,
        #[command(flatten)]
        write: Apply,
    },
    /// Preview or create a new shared Markdown note without copying private records.
    ShareNew {
        #[command(flatten)]
        note: Note,
        #[arg(long)]
        keywords: String,
        /// Attest that the title and body are ready for English publication.
        #[arg(long, value_parser = ["en"])]
        language: String,
        #[command(flatten)]
        write: Apply,
    },
    /// Preview or replace the full body of an existing shared candidate note.
    #[cfg(windows)]
    ShareUpdate {
        /// Project-relative path to the existing shared note.
        #[arg(long)]
        path: String,
        /// Current revision of the note.
        #[arg(long)]
        expected: u64,
        /// Complete replacement body, not a patch or an append.
        #[arg(long)]
        body: String,
        /// Attest that the retained title and replacement body are ready for English publication.
        #[arg(long, value_parser = ["en"])]
        language: String,
        #[command(flatten)]
        write: Apply,
    },
    /// Read one private memory and check its evidence.
    Show { id: Uuid },
    /// List private memories for this mount.
    List,
}
#[derive(Subcommand)]
enum Run {
    /// Export only the reviewed public summary and source revision.
    Export {
        id: Uuid,
        #[arg(long)]
        keywords: String,
        #[arg(long)]
        summary: String,
        /// Attest that the report title and public summary are ready for English publication.
        #[arg(long, value_parser = ["en"])]
        language: String,
        #[command(flatten)]
        write: Apply,
    },
    /// Record a reported action and its outcome for a task.
    Record {
        #[arg(long)]
        task: Uuid,
        #[arg(long)]
        action: String,
        #[arg(long, default_value = "unknown")]
        outcome: String,
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Check a Pi capture target without writing or returning private text.
    CaptureTarget {
        #[arg(long)]
        task: Uuid,
        #[arg(long)]
        expected: u64,
        #[arg(long)]
        expect_host_binding: String,
    },
    /// Review one reported success against current evidence. Never auto-approved by failure capture.
    CaptureSuccess {
        #[arg(long)]
        task: Uuid,
        #[arg(long)]
        expected: u64,
        #[arg(long)]
        expect_host_binding: String,
        /// Stable opaque session UUID; do not pass a raw conversation ID.
        #[arg(long)]
        session: Uuid,
        /// Stable UUID of the completed work event, not the review request.
        #[arg(long)]
        event: Uuid,
        /// Reviewed single-line report, not tool output (512 bytes maximum).
        #[arg(long)]
        summary: String,
        /// Checked, granted evidence path. Supply one to four files.
        #[arg(long, required = true)]
        source: Vec<String>,
        #[command(flatten)]
        write: Apply,
    },
    /// Preview saving one observed Pi failure, or apply the exact approved preview.
    CaptureFailures {
        #[arg(long)]
        task: Uuid,
        /// Current revision of the selected private checkpoint.
        #[arg(long)]
        expected: u64,
        /// Binding from a read-only overview query made for this workspace.
        #[arg(long)]
        expect_host_binding: String,
        /// Stable opaque Pi session identifier.
        #[arg(long)]
        session: Uuid,
        /// Stable opaque completed-turn identifier; reuse it on retry.
        #[arg(long)]
        event: Uuid,
        /// Number of executed top-level tool calls that failed (zero skips).
        #[arg(long)]
        failed_tools: u16,
        #[command(flatten)]
        write: Apply,
    },
    /// Read a run record and check its evidence.
    Show { id: Uuid },
    /// List run records for this mount.
    List,
}
#[derive(Subcommand)]
enum User {
    /// Preview copying legacy default user data without replacing or removing anything.
    Migrate {
        /// Apply only the exact reviewed migration preview.
        #[arg(long, requires = "yes")]
        apply: Option<String>,
        /// Approve the reviewed local migration; requires --apply.
        #[arg(long, requires = "apply")]
        yes: bool,
    },
    /// Create the user skills, MCP, and extensions folders without installing anything.
    Init {
        /// Confirm creating missing folders under the user ACF home.
        #[arg(long)]
        yes: bool,
    },
    /// Copy one bundled skill and its Markdown resources to the user skills folder.
    ExportSkill {
        /// Bundled skill name, for example human-efficient-development (acf is the core skill).
        name: String,
        /// Confirm writing a new skill directory; never overwrites an existing entry.
        #[arg(long)]
        yes: bool,
    },
}

fn user_resources(command: &User) -> Result<Value> {
    if let User::Migrate { apply, .. } = command {
        return Ok(json!(match apply {
            Some(token) => Migration::apply(token)?,
            None => Migration::preview()?,
        }));
    }
    let paths =
        UserResources::locate().ok_or_else(|| err("invalid_root", "Platform home unavailable"))?;
    match command {
        User::Migrate { .. } => unreachable!(),
        User::Init { yes } => {
            confirm(*yes)?;
            paths.init()?;
            Ok(json!({"user": paths}))
        }
        User::ExportSkill { name, yes } => {
            confirm(*yes)?;
            let id = if name == "acf" {
                "skill".to_owned()
            } else {
                format!("skill/{name}")
            };
            let (_, body) = SKILLS
                .iter()
                .find(|(key, _)| *key == id)
                .ok_or_else(|| err("not_found", "Unknown bundled skill"))?;
            let prefix = format!("{id}/");
            let mut files = vec![("SKILL.md", *body)];
            if name != "acf" {
                files.extend(SKILLS.iter().filter_map(|(key, content)| {
                    key.strip_prefix(&prefix).map(|rel| (rel, *content))
                }));
            }
            let path = paths.export_skill(name, &files)?;
            Ok(
                json!({"name": name, "path": path, "files": files.iter().map(|(file, _)| file).collect::<Vec<_>>() }),
            )
        }
    }
}

fn confirm(yes: bool) -> Result<()> {
    if yes {
        Ok(())
    } else {
        Err(err("approval_required", "Local persistence requires --yes"))
    }
}
fn select_context_skill(goal: &str, disabled: bool) -> SkillSelection {
    if disabled {
        return SkillSelection::Disabled;
    }
    let words = goal.split(|c: char| !c.is_alphanumeric());
    let Some(trigger) = DEVELOPMENT_KEYWORDS
        .iter()
        .copied()
        .find(|keyword| words.clone().any(|word| word.eq_ignore_ascii_case(keyword)))
    else {
        return SkillSelection::NoMatch;
    };
    let (_, content) = SKILLS
        .iter()
        .find(|(name, _)| *name == DEVELOPMENT_SKILL)
        .expect("compiled development skill");
    SkillSelection::Matched {
        resource: DEVELOPMENT_SKILL,
        trigger,
        content,
    }
}

fn capabilities() -> Value {
    let names = [
        ("version", "none"),
        ("capabilities", "none"),
        ("update --check", "none"),
        ("update --reminders status", "none"),
        ("update --reminders on", "local"),
        ("update --reminders off", "local"),
        ("update --from", "installation"),
        ("update --online", "installation"),
        ("update --from --migrate-data", "installation-and-local"),
        ("update --online --migrate-data", "installation-and-local"),
        ("update --from --install-root", "installation-and-local"),
        ("update --rollback", "installation"),
        ("paths", "none"),
        ("user init", "local"),
        ("user export-skill", "local"),
        ("user migrate", "local"),
        ("resource", "none"),
        ("doc name", "none"),
        ("status", "none"),
        ("status --explain", "none"),
        ("status --runtime", "none"),
        ("status --write-summary", "project"),
        ("overview", "none"),
        ("overview --host-binding", "none"),
        ("overview --expect-host-binding", "none"),
        #[cfg(target_os = "linux")]
        ("overview --write-view", "project"),
        #[cfg(target_os = "linux")]
        ("overview --check-view", "none"),
        #[cfg(target_os = "linux")]
        ("overview --prepare-versions", "local"),
        #[cfg(target_os = "linux")]
        ("overview --write-version", "project"),
        #[cfg(target_os = "linux")]
        ("overview --latest-version", "none"),
        #[cfg(target_os = "linux")]
        ("view-auto status", "none"),
        #[cfg(target_os = "linux")]
        ("view-auto enable", "local"),
        #[cfg(target_os = "linux")]
        ("view-auto stop", "local"),
        #[cfg(target_os = "linux")]
        ("snapshot review", "none"),
        ("inspect", "none"),
        ("init", "project"),
        #[cfg(target_os = "linux")]
        ("init --with-overview", "project"),
        #[cfg(target_os = "linux")]
        ("init --prepare-versions", "project"),
        ("instructions status", "none"),
        ("instructions install", "project"),
        ("instructions remove", "project"),
        ("on", "project"),
        ("off", "project"),
        ("index status", "none"),
        ("index refresh", "cache"),
        ("memory search", "none"),
        ("memory verify-quote", "local"),
        ("node init", "project"),
        ("node restore-declaration", "project"),
        ("node attach", "local"),
        ("node detach", "local"),
        ("context build", "none"),
        ("context explain", "none"),
        ("context page", "none"),
        ("task checkpoint", "local"),
        ("task start", "local"),
        ("task resolve", "none"),
        ("task resolve --expect-host-binding", "none"),
        ("task resolve --include-progress", "none"),
        ("task amend-next", "local"),
        ("task amend-next --expect-host-binding", "local"),
        ("task resume", "none"),
        ("task list", "none"),
        ("memory add", "local"),
        ("memory propose", "local"),
        ("memory propose --expect-host-binding", "local"),
        ("memory share-new", "project"),
        #[cfg(windows)]
        ("memory share-update", "project"),
        ("memory show", "none"),
        ("memory list", "none"),
        ("run record", "local"),
        ("run capture-target", "none"),
        ("run capture-failures", "local"),
        ("run capture-success", "local"),
        ("run export", "project"),
        ("run show", "none"),
        ("run list", "none"),
        ("backup create", "local"),
        ("backup inspect", "none"),
        ("backup restore", "local"),
    ];
    let preview_apply = [
        "user migrate",
        "init",
        #[cfg(target_os = "linux")]
        "init --with-overview",
        #[cfg(target_os = "linux")]
        "init --prepare-versions",
        "status --write-summary",
        #[cfg(target_os = "linux")]
        "overview --write-view",
        #[cfg(target_os = "linux")]
        "overview --prepare-versions",
        #[cfg(target_os = "linux")]
        "overview --write-version",
        #[cfg(target_os = "linux")]
        "view-auto enable",
        #[cfg(target_os = "linux")]
        "view-auto stop",
        "instructions install",
        "instructions remove",
        "on",
        "off",
        "node init",
        "node restore-declaration",
        "node attach",
        "node detach",
        "task start",
        "task amend-next",
        "task amend-next --expect-host-binding",
        "memory propose",
        "memory propose --expect-host-binding",
        "memory share-new",
        #[cfg(windows)]
        "memory share-update",
        "run capture-failures",
        "run capture-success",
        "run export",
        "backup create",
        "backup restore",
    ];
    json!({"platform":std::env::consts::OS,"commands":names.iter().map(|(name,w)|json!({"name":name,"writeScope":w,"readOnly":*w=="none","requiresNetwork":matches!(*name,"update --check" | "update --from" | "update --online" | "update --from --migrate-data" | "update --online --migrate-data" | "update --from --install-root")})).collect::<Vec<_>>(),"previewApply":preview_apply,"retrieval":"bounded-direct","memorySearchScopes":["private","project"],"contextSelection":{"commands":["context build","context explain"],"disableFlag":"--no-auto","builtinSkill":{"resource":DEVELOPMENT_SKILL,"match":"case-insensitive whole goal words","keywords":DEVELOPMENT_KEYWORDS},"projectMemory":{"flag":"--project-memory","automatic":false,"scope":"declared-exact-grants"}},"storage":"sqlite-delete-journal","host":"explicit-cli-tool-call","injectionReceipts":false,"network":true,"networkByDefault":false,"startupNotices":"separate-user-opt-in","executesProjectCode":false,"resources":SKILLS.iter().chain(RESOURCES).map(|r|r.0).collect::<Vec<_>>()})
}
fn switch_instructions(
    app: &App,
    install: bool,
    policy: Option<&str>,
    args: SwitchArgs,
    machine: bool,
) -> Result<Value> {
    if let Some(token) = args.apply.as_deref() {
        return app.instructions_change(install, policy, Some(token));
    }

    let preview = app.instructions_change(install, policy, None)?;
    if !args.yes {
        let stdin = io::stdin();
        let stdout = io::stdout();
        if machine
            || !stdin.is_terminal()
            || !stdout.is_terminal()
            || preview["details"]["change"] == "unchanged"
        {
            return Ok(preview);
        }

        {
            let mut out = stdout.lock();
            writeln!(out, "Proposed change:\n{:#}", preview["details"])
                .map_err(|e| err("terminal_io", e.to_string()))?;
        }
        if !activation::confirm_prompt("Apply this change?")? {
            return Ok(json!({"operation":preview["operation"],"applied":false,"cancelled":true}));
        }
    }

    // Revalidate the exact preview rather than applying a freshly computed change.
    let token = preview["preview_token"].as_str().ok_or_else(|| {
        err(
            "stale_preview",
            "Instruction preview did not return a token",
        )
    })?;
    app.instructions_change(install, policy, Some(token))
}
fn init_project(app: &App, options: InitOptions, write: SwitchArgs) -> Result<Value> {
    let mut result = app.init_project(&options, write.apply.as_deref())?;
    if write.yes && write.apply.is_none() {
        let token = result["preview_token"].as_str().unwrap();
        result = app.init_project(&options, Some(token))?;
    }
    result["next_steps"] = json!({
        "status": "acf status --json",
        "runtime": "acf status --runtime --json",
        "host": "In Pi, review and register the matching optional adapter, then use /acf-capture status. Initialization does not start capture or authorize private saves.",
        "attach_help": "acf node attach --help",
        "add_grant_example": "acf node attach --source README.md --source docs/ --source .docs/ --source path/to/file.md --json",
        "apply": "Attach replaces all grants. Retain existing --source and --rule entries, then repeat the reviewed command with --apply <token> --yes.",
        "read_doc_example": "acf context build --goal 'Review project documentation' --path docs/overview.md",
    });
    Ok(result)
}
fn dispatch(cli: Cli) -> Result<Value> {
    if matches!(&cli.command, Command::Init { preview: false, write, .. } if !write.yes) {
        let mut cmd = Cli::command();
        cmd.build();
        let help = cmd
            .find_subcommand_mut("init")
            .unwrap()
            .render_long_help()
            .to_string();
        return Ok(json!({"init_help":help}));
    }
    if let Command::Update(args) = cli.command {
        return managed::execute(args, &cli.project);
    }
    #[cfg(target_os = "linux")]
    let is_view_auto = matches!(&cli.command, Command::ViewAuto(_));
    #[cfg(not(target_os = "linux"))]
    let is_view_auto = false;
    if !cli.json
        && !cli.non_interactive
        && !is_view_auto
        && !matches!(
            &cli.command,
            Command::Capabilities
                | Command::Version
                | Command::User(_)
                | Command::Init { .. }
                | Command::Status { explain: true, .. }
                | Command::Status { runtime: true, .. }
                | Command::Status {
                    write_summary: true,
                    ..
                }
                | Command::Overview { .. }
                | Command::Context(Context::Page { .. })
                | Command::Task(Task::Resolve { .. } | Task::Start { .. })
                | Command::Snapshot(_)
                | Command::Node(Node::RestoreDeclaration(_))
                | Command::Backup(_)
        )
    {
        notices::startup(&cli.project);
    }
    match &cli.command {
        Command::Capabilities => return Ok(capabilities()),
        Command::Version => return Ok(json!({"version":VERSION,"protocol":"acf/1.0"})),
        Command::Paths => {
            let mut paths = json!(Roots::resolve()?);
            paths["user"] = json!(UserResources::locate());
            return Ok(paths);
        }
        Command::User(command) => return user_resources(command),
        Command::Resource { name } => {
            return SKILLS
                .iter()
                .chain(RESOURCES)
                .find(|r| r.0 == name)
                .map(|r| {
                    let mut resource = json!({"name":r.0,"content":r.1});
                    if r.0 == "pi-receipts" {
                        resource["sha256"] = json!(acf_core::hash(r.1.as_bytes()));
                    }
                    resource
                })
                .ok_or_else(|| err("not_found", "Unknown resource"));
        }
        Command::Doc(Doc::Name {
            keywords,
            created_date,
            collision_key,
            title,
            summary,
        }) => {
            let date = match created_date {
                Some(raw) => (raw.len() == 8 && raw.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| NaiveDate::parse_from_str(raw, "%Y%m%d").ok())
                    .flatten()
                    .ok_or_else(|| {
                        err("invalid_name", "Expected a UTC creation date (YYYYMMDD)")
                    })?,
                None => Utc::now().date_naive(),
            };
            let name = filename(date, keywords, collision_key.as_deref())?;
            let frontmatter = acf_runtime::document_frontmatter(
                title.as_deref().unwrap_or(keywords),
                summary.as_deref(),
                date,
            )?;
            return Ok(
                json!({"filename":name,"created_date":date.format("%Y%m%d").to_string(),"frontmatter":frontmatter}),
            );
        }
        _ => (),
    }
    let a = App::open(&cli.project)?;
    match cli.command {
        Command::Status { explain: true, .. } => Ok(a.status_explain()),
        Command::Status { runtime: true, .. } => Ok(activation::report(&a)),
        Command::Status {
            write_summary: true,
            include_grant_paths,
            apply,
            ..
        } => a.status_summary(include_grant_paths, apply.as_deref()),
        Command::Status { .. } => a.status(),
        Command::Overview {
            host_binding: true, ..
        } => Ok(json!({
            "schema": "acf.overview-host-binding", "schema_version": 1,
            "binding": a.overview_host_binding()?,
        })),
        #[cfg(target_os = "linux")]
        Command::Overview {
            check_view: true, ..
        } => a.check_overview_view(),
        #[cfg(not(target_os = "linux"))]
        Command::Overview {
            check_view: true, ..
        } => Err(err(
            "unsupported",
            "Local overview comparison is not supported on this platform",
        )),
        #[cfg(target_os = "linux")]
        Command::Overview {
            prepare_versions: true,
            apply,
            ..
        } => a.prepare_versions(apply.as_deref()),
        #[cfg(target_os = "linux")]
        Command::Overview {
            write_version: true,
            apply,
            ..
        } => a.write_overview_version(apply.as_deref()),
        #[cfg(target_os = "linux")]
        Command::Overview {
            latest_version: true,
            ..
        } => a.latest_overview_version(),
        #[cfg(not(target_os = "linux"))]
        Command::Overview {
            prepare_versions: true,
            ..
        }
        | Command::Overview {
            write_version: true,
            ..
        }
        | Command::Overview {
            latest_version: true,
            ..
        } => Err(err(
            "unsupported",
            "Versioned views are not supported on this platform",
        )),
        Command::Overview {
            write_view: false,
            expect_host_binding,
            ..
        } => {
            let report = if let Some(expected) = expect_host_binding {
                a.overview_for_host(&expected)?
            } else {
                a.overview()?
            };
            serde_json::to_value(report).map_err(|_| err("internal", "Serialization failed"))
        }
        #[cfg(target_os = "linux")]
        Command::Overview { apply, .. } => a.overview_view(apply.as_deref()),
        #[cfg(not(target_os = "linux"))]
        Command::Overview { .. } => Err(err(
            "unsupported",
            "Writing a local overview is not supported on this platform",
        )),
        #[cfg(target_os = "linux")]
        Command::Snapshot(Snapshot::Review { target }) => a.review_snapshot(&target),
        #[cfg(not(target_os = "linux"))]
        Command::Snapshot(Snapshot::Review { target }) => Err(err(
            "unsupported",
            format!("Local {target} snapshot review is not supported on this platform"),
        )),
        #[cfg(target_os = "linux")]
        Command::ViewAuto(ViewAuto::Status) => a.overview_auto_status(),
        #[cfg(target_os = "linux")]
        Command::ViewAuto(ViewAuto::Enable { after, write }) => a.enable_overview_auto(
            &after.iter().map(String::as_str).collect::<Vec<_>>(),
            write.apply.as_deref(),
        ),
        #[cfg(target_os = "linux")]
        Command::ViewAuto(ViewAuto::Stop(write)) => a.stop_overview_auto(write.apply.as_deref()),
        Command::Inspect => a.inspect(),
        Command::Init {
            no_instructions,
            with_overview,
            prepare_versions,
            write,
            ..
        } => init_project(
            &a,
            InitOptions {
                install_instructions: !no_instructions,
                with_overview,
                prepare_versions,
            },
            write,
        ),
        Command::Instructions(Instructions::Status) => a.instructions_status(),
        Command::On { policy, switch } => {
            let machine = cli.json || cli.non_interactive;
            let guided =
                !machine && !switch.yes && io::stdin().is_terminal() && io::stdout().is_terminal();
            let result = switch_instructions(&a, true, policy.policy.as_deref(), switch, machine)?;
            if guided {
                activation::guide(&a, result)
            } else {
                Ok(result)
            }
        }
        Command::Off(switch) => {
            switch_instructions(&a, false, None, switch, cli.json || cli.non_interactive)
        }
        Command::Instructions(Instructions::Install { policy, write }) => {
            a.instructions_change(true, policy.policy.as_deref(), write.apply.as_deref())
        }
        Command::Instructions(Instructions::Remove(w)) => {
            a.instructions_change(false, None, w.apply.as_deref())
        }
        Command::Index(Index::Status) => a.index(false),
        Command::Index(Index::Refresh { yes }) => {
            confirm(yes)?;
            a.index(true)
        }
        Command::Memory(Memory::Search {
            term,
            scope,
            include_candidates,
        }) => match scope {
            MemorySearchScope::Private => a.search(&term, include_candidates),
            MemorySearchScope::Project => a.search_project(&term),
        },
        Command::Memory(Memory::VerifyQuote {
            id,
            expected,
            source,
            yes,
        }) => {
            confirm(yes)?;
            a.verify_quote(id, expected, &source)
        }
        Command::Node(Node::Init(w)) => a.init(w.apply.as_deref()),
        Command::Node(Node::RestoreDeclaration(w)) => a.restore_declaration(w.apply.as_deref()),
        Command::Node(Node::Attach {
            external,
            source,
            rule,
            write,
        }) => a.attach(external, &source, &rule, write.apply.as_deref()),
        Command::Node(Node::Detach(w)) => a.detach(w.apply.as_deref()),
        Command::Context(c) => {
            let explain = matches!(c, Context::Explain(_));
            let q = match c {
                Context::Build(q) | Context::Explain(q) => q,
                Context::Page {
                    goal,
                    path,
                    budget,
                    cursor,
                } => return a.context_page(&goal, path, budget, cursor.as_deref()),
            };
            a.context(
                &q.goal,
                &q.focus,
                q.budget,
                ContextOptions {
                    explain,
                    task: q.task,
                    memory: q.memory,
                    project_memory: q.project_memory.as_deref(),
                    skill: select_context_skill(&q.goal, q.no_auto),
                },
            )
        }
        Command::Task(Task::Resolve {
            expect_host_binding,
            include_progress,
        }) => a.resolve_with_options(expect_host_binding.as_deref(), include_progress),
        Command::Task(Task::Start {
            event,
            goal,
            next,
            source,
            expect_host_binding,
            write,
        }) => a.start_task(
            acf_runtime::TaskStart {
                event,
                goal,
                next,
                sources: source,
            },
            &expect_host_binding,
            write.apply.as_deref(),
        ),
        Command::Task(Task::Checkpoint {
            task,
            expected,
            goal,
            hypothesis,
            next,
            source,
            yes,
        }) => {
            confirm(yes)?;
            a.checkpoint(
                task,
                expected.unwrap_or_default(),
                &goal,
                hypothesis,
                next,
                &source,
            )
        }
        Command::Task(Task::AmendNext {
            task,
            expected,
            expect_host_binding,
            add_next,
            remove_next,
            write,
        }) => a.amend_next_bound(
            task,
            expected,
            &add_next,
            &remove_next,
            expect_host_binding.as_deref(),
            write.apply.as_deref(),
        ),
        Command::Task(Task::Resume { id }) => a.read_record("task", id),
        Command::Task(Task::List) => a.list("task"),
        Command::Memory(Memory::Add { note, source, yes }) => {
            confirm(yes)?;
            a.note(note.kind.name(), &note.title, &note.body, &source)
        }
        Command::Memory(Memory::Propose {
            note,
            source,
            expect_host_binding,
            write,
        }) => a.propose_candidate_bound(
            note.kind.name(),
            &note.title,
            &note.body,
            &source,
            expect_host_binding.as_deref(),
            write.apply.as_deref(),
        ),
        Command::Memory(Memory::ShareNew {
            note,
            keywords,
            language,
            write,
        }) => a.share(
            note.kind.name(),
            &note.title,
            &note.body,
            &keywords,
            &language,
            write.apply.as_deref(),
        ),
        #[cfg(windows)]
        Command::Memory(Memory::ShareUpdate {
            path,
            expected,
            body,
            language,
            write,
        }) => a.share_update(&path, expected, &body, &language, write.apply.as_deref()),
        Command::Memory(Memory::Show { id }) => a.read_record("memory", id),
        Command::Memory(Memory::List) => a.list("memory"),
        Command::Run(Run::Export {
            id,
            keywords,
            summary,
            language,
            write,
        }) => a.export_run(id, &keywords, &summary, &language, write.apply.as_deref()),
        Command::Run(Run::Record {
            task,
            action,
            outcome,
            source,
            yes,
        }) => {
            confirm(yes)?;
            a.run(task, &action, &outcome, &source)
        }
        Command::Backup(Backup::Create(w)) => a.backup_create(w.apply.as_deref()),
        Command::Backup(Backup::Inspect { id }) => a.backup_inspect(&id),
        Command::Backup(Backup::Restore { id, write }) => {
            a.backup_restore(&id, write.apply.as_deref())
        }
        Command::Run(Run::CaptureTarget {
            task,
            expected,
            expect_host_binding,
        }) => a.capture_target(task, expected, &expect_host_binding),
        Command::Run(Run::CaptureSuccess {
            task,
            expected,
            expect_host_binding,
            session,
            event,
            summary,
            source,
            write,
        }) => a.capture_success(
            acf_runtime::SuccessReport {
                task,
                expected,
                session,
                event,
                summary,
                sources: source,
            },
            &expect_host_binding,
            write.apply.as_deref(),
        ),
        Command::Run(Run::CaptureFailures {
            task,
            expected,
            expect_host_binding,
            session,
            event,
            failed_tools,
            write,
        }) => a.capture_failures(
            &ObservedRun {
                task,
                expected,
                session,
                event,
                failed_tools,
            },
            &expect_host_binding,
            write.apply.as_deref(),
        ),
        Command::Run(Run::List) => a.list("run"),
        Command::Run(Run::Show { id }) => a.read_record("run", id),
        _ => unreachable!(),
    }
}
fn main() -> ExitCode {
    if notices::worker_entry() {
        return ExitCode::SUCCESS;
    }
    let machine = std::env::args_os().any(|x| x == "--json");
    let result = match Cli::try_parse() {
        Ok(cli) => dispatch(cli),
        Err(e) if !e.use_stderr() => {
            if machine {
                Ok(json!({"text":e.to_string()}))
            } else {
                let _ = e.print();
                return ExitCode::SUCCESS;
            }
        }
        // Clap renders help for a bare command group as a parse error. For a
        // human this is the help screen; keep missing commands errors in JSON.
        Err(e)
            if !machine
                && e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand =>
        {
            return if write!(io::stdout().lock(), "{e}").is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            };
        }
        Err(e) if !machine => {
            let _ = e.print();
            return ExitCode::from(2);
        }
        Err(_) => Err(err("invalid_arguments", "Invalid arguments; use --help")),
    };
    let (code, data, error) = match result {
        Ok(v) => (0, v, Value::Null),
        Err(e) => {
            let c = match e.code {
                "invalid_input" | "invalid_arguments" | "invalid_name" | "invalid_path" => 2,
                "revision_conflict"
                | "event_conflict"
                | "review_required"
                | "mount_conflict"
                | "node_conflict"
                | "name_conflict"
                | "stale_preview"
                | "stale_cursor"
                | "instructions_conflict"
                | "summary_conflict"
                | "view_conflict"
                | "host_scope_changed"
                | "backup_conflict" => 3,
                "approval_required" | "not_granted" | "budget_blocked" | "required_unavailable" => {
                    4
                }
                _ => 1,
            };
            (
                c,
                Value::Null,
                json!({"code":e.code,"message":e.message,"retryable":e.code=="update_unavailable","details":{}}),
            )
        }
    };
    let out = if machine {
        json!({"tool":"acf","toolVersion":VERSION,"protocolVersion":"acf/1.0","requestId":Uuid::new_v4(),"ok":code==0,"data":data,"error":error,"warnings":[]}).to_string()
    } else if let Some(help) = data["init_help"].as_str() {
        help.trim_end().to_owned()
    } else if code == 0 {
        serde_json::to_string_pretty(&data).unwrap()
    } else {
        let _ = writeln!(
            io::stderr(),
            "acf: {}: {}",
            error["code"].as_str().unwrap(),
            error["message"].as_str().unwrap()
        );
        return ExitCode::from(code);
    };
    if writeln!(io::stdout().lock(), "{out}").is_err() {
        return ExitCode::from(1);
    }
    ExitCode::from(code)
}
