//! Thin CLI adapter; the same runtime operations serve people and agent tools.
mod managed;
mod notices;
mod update;
use acf_core::{Result, err, filename};
use acf_runtime::{App, ObservedRun, Roots};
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
const RESOURCES: &[(&str, &str)] = &[
    ("skill", include_str!("../resources/skills/acf/SKILL.md")),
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
    /// Show where ACF stores local data and cache files.
    Paths,
    /// Show the project declaration, local mount, and source grants.
    Status {
        /// Diagnose declaration, mount and instruction status without opening private records or writing files.
        #[arg(long)]
        explain: bool,
        /// Preview writing .acf/status.local.md (requires a valid project declaration).
        #[arg(long, conflicts_with = "explain")]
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
        #[arg(long, conflicts_with_all = ["host_binding", "expect_host_binding"])]
        write_view: bool,
        /// Return only a read-only binding to this workspace and current mount.
        #[arg(long, conflicts_with = "expect_host_binding")]
        host_binding: bool,
        /// Return live counts only if this read-only host binding still matches.
        #[arg(long)]
        expect_host_binding: Option<String>,
        /// Apply only the exact reviewed view preview.
        #[arg(long, requires_all = ["write_view", "yes"])]
        apply: Option<String>,
        /// Confirm creating the reviewed view; requires --apply.
        #[arg(long, requires = "apply")]
        yes: bool,
    },
    /// Inspect a fixed local Markdown snapshot before manual cleanup.
    #[command(subcommand)]
    Snapshot(Snapshot),
    /// Identify project files to consider before granting access.
    Inspect,
    /// Set up a project with default read grants and project instructions.
    #[command(
        long_about = "Initialize the current project (or --project), register a local mount, and install project instructions in AGENTS.md (like acf on). Use --no-instructions to leave AGENTS.md untouched. Without confirmation, no changes are made.\n\nDefault read grants: README.md, docs/, and .docs/. Files and folders need not exist yet and are not created. Use context build --path to select a file inside a granted folder; ACF does not scan it.",
        after_help = "Quick setup: acf init --yes\nReview first: acf init --preview --json, then acf init --apply <token> --yes\nReview grants: acf status --json\nAdd a grant: acf node attach --source README.md --source docs/ --source .docs/ --source path/to/file.md --json\n  Attach replaces all grants. Keep all existing --source and --rule entries you still need.\n  Apply the reviewed list by repeating it with --apply <token> --yes. See acf node attach --help."
    )]
    Init {
        /// Show the proposed declaration, grants, and instruction changes without writing.
        #[arg(long, conflicts_with = "yes")]
        preview: bool,
        /// Do not install or change project instructions.
        #[arg(long)]
        no_instructions: bool,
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
    /// Preview and confirm installation of project instructions; does not attach a mount.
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
}
#[derive(Subcommand)]
enum Task {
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
#[derive(Subcommand)]
enum Memory {
    /// Find current private knowledge matching a word or phrase.
    Search {
        term: String,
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
fn confirm(yes: bool) -> Result<()> {
    if yes {
        Ok(())
    } else {
        Err(err("approval_required", "Local persistence requires --yes"))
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
        ("update --rollback", "installation"),
        ("paths", "none"),
        ("resource", "none"),
        ("doc name", "none"),
        ("status", "none"),
        ("status --explain", "none"),
        ("status --write-summary", "project"),
        ("overview", "none"),
        ("overview --host-binding", "none"),
        ("overview --expect-host-binding", "none"),
        #[cfg(target_os = "linux")]
        ("overview --write-view", "project"),
        #[cfg(target_os = "linux")]
        ("snapshot review", "none"),
        ("inspect", "none"),
        ("init", "project"),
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
        ("task checkpoint", "local"),
        ("task amend-next", "local"),
        ("task resume", "none"),
        ("task list", "none"),
        ("memory add", "local"),
        ("memory propose", "local"),
        ("memory share-new", "project"),
        #[cfg(windows)]
        ("memory share-update", "project"),
        ("memory show", "none"),
        ("memory list", "none"),
        ("run record", "local"),
        ("run capture-target", "none"),
        ("run capture-failures", "local"),
        ("run export", "project"),
        ("run show", "none"),
        ("run list", "none"),
        ("backup create", "local"),
        ("backup inspect", "none"),
        ("backup restore", "local"),
    ];
    let preview_apply = [
        "init",
        "status --write-summary",
        #[cfg(target_os = "linux")]
        "overview --write-view",
        "instructions install",
        "instructions remove",
        "on",
        "off",
        "node init",
        "node restore-declaration",
        "node attach",
        "node detach",
        "task amend-next",
        "memory propose",
        "memory share-new",
        #[cfg(windows)]
        "memory share-update",
        "run capture-failures",
        "run export",
        "backup create",
        "backup restore",
    ];
    json!({"platform":std::env::consts::OS,"commands":names.iter().map(|(name,w)|json!({"name":name,"writeScope":w,"readOnly":*w=="none","requiresNetwork":matches!(*name,"update --check" | "update --from" | "update --online")})).collect::<Vec<_>>(),"previewApply":preview_apply,"retrieval":"bounded-direct","storage":"sqlite-delete-journal","host":"explicit-cli-tool-call","injectionReceipts":false,"network":true,"networkByDefault":false,"startupNotices":"separate-user-opt-in","executesProjectCode":false,"resources":RESOURCES.iter().map(|r|r.0).collect::<Vec<_>>()})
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
            write!(
                out,
                "Proposed change:\n{:#}\nApply this change? [y/N] ",
                preview["details"]
            )
            .and_then(|_| out.flush())
            .map_err(|e| err("terminal_io", e.to_string()))?;
        }
        let mut answer = String::new();
        stdin
            .read_line(&mut answer)
            .map_err(|e| err("terminal_io", e.to_string()))?;
        let answer = answer.trim();
        if !answer.eq_ignore_ascii_case("y") && !answer.eq_ignore_ascii_case("yes") {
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
fn init_project(app: &App, install_instructions: bool, write: SwitchArgs) -> Result<Value> {
    let mut result = app.init_project(install_instructions, write.apply.as_deref())?;
    if write.yes && write.apply.is_none() {
        let token = result["preview_token"].as_str().unwrap();
        result = app.init_project(install_instructions, Some(token))?;
    }
    result["next_steps"] = json!({
        "status": "acf status --json",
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
    if !cli.json
        && !cli.non_interactive
        && !matches!(
            &cli.command,
            Command::Capabilities
                | Command::Version
                | Command::Init { .. }
                | Command::Status { explain: true, .. }
                | Command::Status {
                    write_summary: true,
                    ..
                }
                | Command::Overview { .. }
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
        Command::Paths => return Ok(json!(Roots::resolve()?)),
        Command::Resource { name } => {
            return RESOURCES
                .iter()
                .find(|r| r.0 == name)
                .map(|r| json!({"name":r.0,"content":r.1}))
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
        Command::Inspect => a.inspect(),
        Command::Init {
            no_instructions,
            write,
            ..
        } => init_project(&a, !no_instructions, write),
        Command::Instructions(Instructions::Status) => a.instructions_status(),
        Command::On { policy, switch } => switch_instructions(
            &a,
            true,
            policy.policy.as_deref(),
            switch,
            cli.json || cli.non_interactive,
        ),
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
            include_candidates,
        }) => a.search(&term, include_candidates),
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
            };
            a.context(&q.goal, &q.focus, q.budget, explain, q.task, q.memory)
        }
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
            add_next,
            remove_next,
            write,
        }) => a.amend_next(
            task,
            expected,
            &add_next,
            &remove_next,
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
            write,
        }) => a.propose_candidate(
            note.kind.name(),
            &note.title,
            &note.body,
            &source,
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
