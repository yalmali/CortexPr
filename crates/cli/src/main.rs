use std::io::IsTerminal;
mod server;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result as AnyResult, bail};
use clap::{Args, Parser, Subcommand};
use cortex_core::checkpoint::VerifyOutcome;
use cortex_core::code_index::{CodeEditInput, format_code_block, format_code_hit_line};
use cortex_core::config::CorePaths;
use cortex_core::context::ContextPackOptions;
use cortex_core::demo::seed_demo;
use cortex_core::hygiene::format_report_compact;
use cortex_core::hygiene_explain::format_report_explained;
use cortex_core::integrations::{
    ApplyOutcome, IntegrationPaths, bundled_skill_md, integration_apply, integration_infos,
    integration_preview, integration_revoke,
};
use cortex_core::mcp::serve_stdio;
use cortex_core::model::{NodeKind, Project, RememberInput, SearchHit};
use cortex_core::opencode_plugin::{
    install_opencode_plugin, installed_plugin_status, remove_opencode_plugin,
};
use cortex_core::redact::sanitize_line;
use cortex_core::store::Store;
use cortex_core::usage::{
    PriceTable, UsageReport, default_claude_projects_dir, default_opencode_db_path,
    read_claude_usage, read_opencode_usage,
};
use cortex_core::util::iso_from_ms;
use serde_json::{Value, json};

#[derive(Parser, Debug)]
#[command(
    name = "cortex",
    version,
    about = "Local-first brain for vibe coders: memory graph, context packs, truth ledger, checkpoints, hygiene + MCP server for OpenCode and other AI coding tools."
)]
struct Cli {
    /// Override data directory (defaults to CORTEX_HOME or ~/.local/share/cortex)
    #[arg(long, global = true, env = "CORTEX_HOME")]
    data_dir: Option<PathBuf>,
    /// Workspace directory for the active project (defaults to current directory)
    #[arg(long, global = true, env = "CORTEX_PROJECT_DIR")]
    project_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Initialize the local database and register this directory as a project
    Init {
        #[arg(long)]
        json: bool,
    },
    /// Host hooks: run one (reads the host's JSON on stdin) or install/remove them
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },
    /// Connect a host (--apply/--revoke) or preview setup for OpenCode, Claude Code, Cursor, Codex
    Integrate {
        /// opencode | claude-code | cursor | codex | list
        #[arg(default_value = "opencode")]
        target: String,
        /// Write the host config + skill and the project AGENTS.md/CLAUDE.md reminder block (creates backups)
        #[arg(long)]
        apply: bool,
        /// Remove the Cortex MCP entry, skill and project reminder block
        #[arg(long, conflicts_with = "apply")]
        revoke: bool,
        /// Explicit opt-in: also install (or with --revoke remove) the hash-pinned Cortex OpenCode plugin
        #[arg(long)]
        plugin: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run the MCP stdio server (used by OpenCode / other MCP clients)
    Mcp,
    /// Show project, database and integration status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Save a memory node (fact, decision, dead_end, file, symbol, source, claim, idea, task, note)
    Remember(RememberArgs),
    /// Update a node's curatorial fields (title, content, status, confidence, tags)
    Update {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        confidence: Option<f64>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Delete a node from the memory graph (requires --yes)
    Forget {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Merge two memories of one kind: ID stays with its text, the links and
    /// tags of OTHER move to it, and OTHER is deleted (requires --yes)
    Merge {
        id: String,
        other: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Hybrid search over saved knowledge
    Search {
        query: String,
        /// Only one kind of memory; `document` looks into the Markdown, JSON,
        /// YAML and TOML files of the project instead
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Build a token-budgeted context pack for a task
    Pack {
        task: String,
        #[arg(long, default_value_t = 1200)]
        budget: usize,
        /// Workspace-relative files to prioritise
        #[arg(long = "file")]
        files: Vec<String>,
        #[arg(long)]
        json: bool,
        /// Build the pack without recording analytics or savings (MCP parity)
        #[arg(long)]
        preview: bool,
        /// Explain selected memory items in the JSON output
        #[arg(long, requires = "json")]
        explain: bool,
    },
    /// Check a literal quote against a memory's explicit local source file
    CheckQuote {
        node_id: String,
        quote: String,
        /// Optional exact text immediately before the quote
        #[arg(long, default_value = "")]
        before: String,
        /// Optional exact text immediately after the quote
        #[arg(long, default_value = "")]
        after: String,
    },
    /// Show a read-only evidence trail and gaps for a memory node
    Evidence {
        node_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Workspace checkpoints: create, list, rollback
    Checkpoint {
        #[command(subcommand)]
        action: CheckpointAction,
    },
    /// Undo what one destructive shell command did (recorded by the PreToolUse hook; preview unless --yes)
    Undo {
        /// Record id from --list; the newest command without it
        id: Option<String>,
        /// List the recorded commands
        #[arg(long)]
        list: bool,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Record a verification result; failed steps with a checkpoint auto-rollback
    Verify {
        name: String,
        #[arg(long)]
        result: String,
        #[arg(long)]
        checkpoint: Option<String>,
        #[arg(long)]
        command: Option<String>,
        #[arg(long)]
        notes: Option<String>,
        #[arg(long)]
        no_auto_revert: bool,
    },
    /// Let a memory hold in every project, or list those that do
    Everywhere {
        /// Memory id; without one the list is shown
        id: Option<String>,
        /// Keep it in its own project again
        #[arg(long)]
        off: bool,
    },
    /// Earlier sessions of Claude Code and OpenCode in this project
    Sessions {
        /// Show this one step by step
        id: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Checks Cortex may run itself: list, allow, forbid, run
    Checks {
        #[command(subcommand)]
        action: Option<ChecksAction>,
    },
    /// Composite task loop: start (git + context pack + briefing) and finish (verify + remember + hygiene)
    Task {
        #[command(subcommand)]
        action: TaskAction,
    },
    /// Guarded workspace: tree, grep, apply (preview default, policy-gated, one checkpoint)
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    /// Your Cortex server: connect this computer to it and use it from here
    Server {
        #[command(subcommand)]
        action: server::ServerAction,
    },
    /// A newer version of Cortex: show what is new, and install it if you say yes
    Upgrade(cortex_link::update::Upgrade),
    /// Your own text model: connect one, on this computer or of a provider, so that search also understands meaning
    Model {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Find stored memories that are out of date, lack evidence or say the same thing twice
    Lint {
        #[arg(long)]
        json: bool,
    },
    /// Workspace hygiene: scan for junk, secrets and untracked files; clean safe junk
    Hygiene {
        #[command(subcommand)]
        action: HygieneAction,
    },
    /// Export the bundled Cortex protocol skill
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// Check database, workspace and integration health
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Run the deterministic retrieval eval (fixed weights, or --ab vs RRF)
    Eval {
        #[arg(long)]
        json: bool,
        /// A/B fixed weights vs RRF on the frozen fixture suite
        #[arg(long)]
        ab: bool,
        /// Run the deterministic local agent-loop tool-call eval
        #[arg(long, conflicts_with = "ab")]
        agent_loop: bool,
        /// Agent-loop trials per task (>= 1)
        #[arg(long, default_value_t = 3)]
        trials: u32,
        /// Agent-loop cluster bootstrap resamples (>= 1)
        #[arg(long, default_value_t = 10_000)]
        bootstrap_resamples: usize,
    },
    /// Create (or reuse) the safe demo workspace + populated brain for exploring the GUI
    Demo {
        #[arg(long)]
        json: bool,
    },
    /// Feature flags and settings (list, get, set, reset)
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
    /// Skill library: scan installed skills, inspect categories, search, adopt/restore
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    /// Unified code brain: index, search symbols/blocks, outline, refs, safe edits
    Code {
        #[command(subcommand)]
        action: CodeAction,
    },
    /// Token savings ledger (estimates + deterministic counterfactuals)
    Savings {
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        reset: bool,
        #[arg(long)]
        json: bool,
    },
    /// Observed billed usage report (P2 usage.v2): read-only OpenCode SQLite import, local price table, reconciliation
    Usage {
        /// OpenCode SQLite database path (default: $OPENCODE_DB or ~/.local/share/opencode/opencode.db)
        #[arg(long)]
        opencode_db: Option<PathBuf>,
        /// Read Claude Code session transcripts instead, as without OpenCode (default folder: $CLAUDE_CONFIG_DIR/projects or ~/.claude/projects)
        #[arg(long, value_name = "DIR", num_args = 0..=1, conflicts_with = "opencode_db")]
        claude: Option<Option<PathBuf>>,
        /// Override the built-in local price table (JSON)
        #[arg(long)]
        prices: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Short summary: omit examples and the long disclaimer
        #[arg(long)]
        quiet: bool,
    },
    /// Extension hub (DeskDive built-in + custom MCP entries)
    Ext {
        #[command(subcommand)]
        action: ExtAction,
    },
    /// Compact storage: requantize legacy embeddings and VACUUM (reports bytes before/after)
    Optimize {
        #[arg(long)]
        json: bool,
    },
    /// Create a consistent database backup (VACUUM INTO + integrity check)
    Backup {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Export this project's memories as Obsidian-friendly Markdown files
    Export {
        /// Destination directory outside the repository (new, empty or an earlier Cortex export)
        #[arg(long)]
        out: PathBuf,
        /// Project id or name (default: current directory's project)
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Take Markdown notes in as memories: an earlier `cortex export` or notes
    /// of another program. They wait for your review
    Import {
        /// A Markdown file, or a folder of them
        path: PathBuf,
        /// Write them; without this only what would come in is shown
        #[arg(long)]
        yes: bool,
        /// You know these notes: they count at once, without review
        #[arg(long)]
        approved: bool,
        #[arg(long)]
        json: bool,
    },
    /// Append-only rolling context: append chunks, compact only the uncompacted tail, render stable prefix + tail
    Roll {
        #[command(subcommand)]
        action: RollAction,
    },
    /// Local development diagnostics: content-free usage counters and manual export
    Diagnostics {
        #[command(subcommand)]
        action: DiagnosticsAction,
    },
    /// Capture review queue: list/show/approve/reject pending agent captures
    Review {
        #[command(subcommand)]
        action: ReviewAction,
    },
}

#[derive(Subcommand, Debug)]
enum ChecksAction {
    /// Show the allowed checks of this project (also without a word)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Allow a command under a name; agents can then run it by that name
    Allow {
        name: String,
        /// The whole command in quotes, run in the project's folder
        command: String,
    },
    /// Take an allowed check back
    Forbid { name: String },
    /// Run an allowed check and record what came out
    Run {
        name: String,
        /// Go back to this checkpoint when it fails
        #[arg(long)]
        checkpoint: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ReviewAction {
    /// List captured candidates (default: pending)
    List {
        #[arg(long, default_value = "pending")]
        state: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show one candidate with its review metadata and event history
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Approve a capture with a reason and evidence (test|commit|file|user + ref)
    Approve {
        id: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        evidence: String,
        #[arg(long = "ref")]
        evidence_ref: String,
        #[arg(long)]
        json: bool,
    },
    /// Reject a capture with a mandatory reason (node stays as tombstone, hidden from recall)
    Reject {
        id: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        json: bool,
    },
    /// Take a decision back; the capture waits for review again
    Reopen {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum DiagnosticsAction {
    /// Write a local JSON bundle (aggregate counters only; no content, paths or queries)
    Export {
        /// Output file (.json) or directory (default: ~/Downloads or the Cortex data dir)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Include combined token/message totals from all local OpenCode projects
        #[arg(long)]
        include_host_usage: bool,
        #[arg(long)]
        json: bool,
    },
    /// Print the diagnostics bundle JSON without writing a file
    Show {
        /// Include combined token/message totals from all local OpenCode projects
        #[arg(long)]
        include_host_usage: bool,
    },
}

#[derive(Args, Debug)]
struct RememberArgs {
    #[arg(long)]
    kind: String,
    #[arg(long, default_value = "")]
    title: String,
    #[arg(long, default_value = "")]
    content: String,
    #[arg(long)]
    summary: Option<String>,
    #[arg(long)]
    status: Option<String>,
    #[arg(long)]
    confidence: Option<f64>,
    #[arg(long)]
    source_url: Option<String>,
    #[arg(long)]
    file_path: Option<String>,
    #[arg(long = "tag")]
    tags: Vec<String>,
    #[arg(long = "evidence")]
    evidence_ids: Vec<String>,
    #[arg(long = "contradicts")]
    contradicts_ids: Vec<String>,
    #[arg(long)]
    meta: Option<String>,
    /// Store as a pending capture (hidden from recall until reviewed)
    #[arg(long)]
    capture: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand, Debug)]
enum CheckpointAction {
    /// Snapshot the workspace
    Create {
        #[arg(default_value = "checkpoint")]
        label: String,
        #[arg(long)]
        json: bool,
    },
    /// List snapshots
    List {
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Restore a snapshot (removes files created after it; reversible)
    Rollback {
        checkpoint_id: String,
        /// Keep files created after the checkpoint instead of removing them
        #[arg(long)]
        keep_created: bool,
        /// Apply the rollback. Without it, only show what would change.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Delete old checkpoints and the blobs only they used (preview by default)
    Prune {
        /// Keep this many of the newest checkpoints
        #[arg(long)]
        keep: Option<usize>,
        /// Only prune checkpoints older than DAYS days
        #[arg(long)]
        older_than: Option<u64>,
        /// Apply the pruning. Without it, only show what would be deleted.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum WorkspaceAction {
    /// List workspace files (ignore-aware, symlink/binary filtered, redacted preview)
    Tree {
        /// Workspace-relative directory prefix
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 200)]
        max_entries: usize,
        #[arg(long)]
        json: bool,
    },
    /// Literal case-insensitive search across workspace files
    Grep {
        pattern: String,
        /// Workspace-relative glob filter (`*`, `?`, `**`)
        #[arg(long)]
        glob: Option<String>,
        #[arg(long, default_value_t = 50)]
        max_matches: usize,
        #[arg(long)]
        max_file_bytes: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Validate (default) or apply create/replace/rename/delete ops
    Apply {
        /// WorkspaceOp JSON object (repeatable, max 20)
        #[arg(long = "op")]
        ops: Vec<String>,
        /// Apply the ops. Without it, only validate (preview).
        #[arg(long)]
        yes: bool,
        /// Preview token from a previous preview (when policy.require_preview=true)
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum HygieneAction {
    Scan {
        /// Say what each finding means and what to do about it
        #[arg(long, conflicts_with = "json")]
        explain: bool,
        /// Only files that git reports as changed or new
        #[arg(long)]
        changed: bool,
        #[arg(long)]
        json: bool,
    },
    Clean {
        /// Confirm deletion of high-confidence junk files (required)
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ModelAction {
    /// Check a model and use it: Ollama http://localhost:11434, LM Studio http://localhost:1234, or a provider such as https://api.openai.com/v1 (first `model key`)
    Connect {
        /// Address of the model program or the provider
        address: String,
        /// Name of a text embedding model there
        name: String,
    },
    /// Keep your key for a provider. It is asked for, not shown and never printed again
    Key {
        /// Address of the provider; without it that of the connected model
        address: Option<String>,
        /// Forget the key
        #[arg(long)]
        remove: bool,
    },
    /// Show which model is connected and how much of this project is prepared
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Check the connected model again
    Test,
    /// Prepare this project for search by meaning; continues where it stopped
    Build,
    /// Forget the model and everything made with it; search goes on by words
    Off,
}

#[derive(Subcommand, Debug)]
enum SkillAction {
    /// Print the bundled skill markdown
    Show,
    /// Write the skill for a target: opencode, claude-code, or a custom --out path
    Export {
        #[arg(long, default_value = "opencode")]
        target: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum SettingsAction {
    /// List all settings and their current values
    List {
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show one setting
    Get {
        key: String,
        #[arg(long)]
        json: bool,
    },
    /// Change a setting value (bool/int/string validated against its schema)
    Set {
        key: String,
        value: String,
        #[arg(long)]
        json: bool,
    },
    /// Reset a setting to its default
    Reset {
        key: String,
        #[arg(long)]
        json: bool,
    },
    /// Compact project/database/code-health status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Diagnostic health report with coded issues and hints
    Doctor {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum TaskAction {
    /// Briefing, git status, context pack and latest checkpoint/verification
    Start {
        task: String,
        #[arg(long, default_value_t = 1200)]
        budget: usize,
        /// Workspace-relative files to prioritise
        #[arg(long = "file")]
        files: Vec<String>,
        /// Short "done when" line; finish shows which passing check mentions it (up to 8)
        #[arg(long = "done-when")]
        done_when: Vec<String>,
        /// Build the pack without recording analytics or savings
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        json: bool,
    },
    /// Record verification, save memories and run read-only hygiene
    Finish {
        #[arg(long)]
        result: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        checkpoint: Option<String>,
        #[arg(long)]
        command: Option<String>,
        #[arg(long)]
        notes: Option<String>,
        #[arg(long)]
        no_auto_revert: bool,
        #[arg(long)]
        skip_hygiene: bool,
        /// RememberInput JSON object (repeatable)
        #[arg(long = "memory")]
        memories: Vec<String>,
        /// Store each --memory entry as a pending capture
        #[arg(long)]
        capture: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum HookAction {
    /// Claude Code UserPromptSubmit: name at most two matching skills (silent when unsure)
    UserPromptSubmit,
    /// Claude Code PreToolUse: save files a destructive shell command may lose
    PreToolUse,
    /// Claude Code PostToolUse: record what checks really did, learn skill use, add short notes after edits
    PostToolUse,
    /// Claude Code PostToolUseFailure: record a failed check
    PostToolUseFailure,
    /// Claude Code SessionStart: short project brief (git + Cortex decisions/dead ends/tasks)
    SessionStart,
    /// Claude Code PreCompact: tell the compaction summary what must survive (goal, files, last check, decisions)
    PreCompact,
    /// Add Cortex hooks to Claude Code settings or to Pi (preview unless --yes; keeps other hooks)
    Install {
        /// user (~/.claude/settings.json) or project (.claude/settings.local.json)
        #[arg(long, default_value = "user")]
        scope: String,
        #[arg(long)]
        yes: bool,
        /// Install for the Pi coding agent instead: one extension file and an MCP entry
        #[arg(long, conflicts_with = "scope")]
        pi: bool,
    },
    /// Remove Cortex hooks from Claude Code settings or from Pi (preview unless --yes)
    Uninstall {
        #[arg(long, default_value = "user")]
        scope: String,
        #[arg(long)]
        yes: bool,
        /// Remove the Pi extension and MCP entry instead
        #[arg(long, conflicts_with = "scope")]
        pi: bool,
    },
}

#[derive(Subcommand, Debug)]
enum SkillsAction {
    /// Scan host skill folders (OpenCode, Claude Code, Agent Skills) into the registry
    Scan {
        /// Re-read and hash every skill file even when mtime/size/ctime/inode are unchanged
        #[arg(long)]
        verify: bool,
        #[arg(long)]
        json: bool,
    },
    /// List enabled skills, optionally filtered by category prefix or query
    List {
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show the nested category tree
    Tree {
        #[arg(long)]
        json: bool,
    },
    /// Registry statistics and catalog token estimates
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Hybrid search over skills
    Search {
        query: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Pick at most two skills for a prompt (precision-gated; silent when unsure)
    Route {
        prompt: String,
        #[arg(long, default_value_t = 2)]
        max: usize,
        /// Also print the best candidates that did not pass the gate
        #[arg(long)]
        explain: bool,
        #[arg(long)]
        json: bool,
    },
    /// Test the router with the prompts that skills ship for their own evaluation, and find look-alikes
    SelfTest {
        #[arg(long)]
        json: bool,
    },
    /// List installed npm packages that carry guides for agents, and allow or stop using them
    Packages {
        /// Tell the agent about this package's guides when it edits a file that uses it
        #[arg(long, value_name = "PACKAGE")]
        allow: Vec<String>,
        #[arg(long, value_name = "PACKAGE")]
        disallow: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Score the router on a JSONL file of {"prompt", "expect": [skill names]}
    RouteEval {
        file: std::path::PathBuf,
        /// Print every miss and false fire
        #[arg(long)]
        verbose: bool,
        #[arg(long)]
        json: bool,
    },
    /// Load a skill body by id or name
    Load {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Move installed host skills into Cortex's hidden vault (requires --yes)
    Adopt {
        #[arg(long, default_value = "global")]
        scope: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Restore adopted skills from the vault back to their original host folders
    Restore {
        ids: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Override a skill's category (manual override; use with restore/disable)
    Category {
        id: String,
        category: String,
        #[arg(long)]
        json: bool,
    },
    /// Enable a skill in the router
    Enable {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Disable a skill in the router
    Disable {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum CodeAction {
    /// Incrementally index source files in the workspace
    Index {
        #[arg(long)]
        json: bool,
    },
    /// Code index statistics
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Search indexed symbols/blocks
    Search {
        query: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Read one symbol block (--id) or a validated line range (--file --start --end)
    Read {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        start: Option<u32>,
        #[arg(long)]
        end: Option<u32>,
        #[arg(long, default_value_t = 6000)]
        max_chars: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show the symbol outline for a path or files overview
    Outline {
        path: Option<String>,
        #[arg(long, default_value_t = 40)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Find callers/importers of a symbol
    Refs {
        ident: String,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// List reasons written in comments (WHY, NOTE, HACK, FIXME) and decision records
    Reasons {
        /// Only this file or folder
        path: Option<String>,
        /// Also put them into the review queue, where you decide what becomes memory
        #[arg(long)]
        save: bool,
        #[arg(long)]
        json: bool,
    },
    /// Apply hash-guarded edits (creates a checkpoint first by default)
    Edit {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        start: Option<u32>,
        #[arg(long)]
        end: Option<u32>,
        #[arg(long)]
        sha: Option<String>,
        #[arg(long)]
        new_text: Option<String>,
        /// Read replacement text from a file
        #[arg(long)]
        text_file: Option<PathBuf>,
        /// JSON array of edit objects
        #[arg(long)]
        edits_json: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ExtAction {
    /// List registered extensions
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show one extension
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Show what Install would execute (no changes)
    Plan { id: String },
    /// Install a built-in extension from its pinned, SHA-256-verified release asset (requires --yes)
    Install {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Add (or verify) mcp.servers.<id> in OpenCode config (backup created)
    Integrate {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove mcp.servers.<id> from OpenCode config (backup created)
    Unintegrate {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Register a custom MCP extension (never executed by Cortex; entry is merged on Integrate)
    Add {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, default_value = "")]
        source_url: String,
        /// JSON object: OpenCode-style MCP server entry
        #[arg(long)]
        entry: String,
        #[arg(long)]
        json: bool,
    },
    /// Delete a custom extension (must not be integrated)
    Remove {
        id: String,
        #[arg(long)]
        json: bool,
    },
    Enable {
        id: String,
        #[arg(long)]
        json: bool,
    },
    Disable {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum RollAction {
    /// Append one raw chunk from --text or --file
    Append {
        stream: String,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long, default_value = "text")]
        kind: String,
        #[arg(long)]
        json: bool,
    },
    /// Compact the uncompacted tail into a new immutable block (earlier blocks stay unchanged)
    Compact {
        stream: String,
        /// Compact summary of ONLY the uncompacted tail (omit for deterministic extractive compaction)
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        summary_file: Option<PathBuf>,
        /// Extractive mode only: keep newest raw tail chunks up to this token budget
        #[arg(long)]
        keep_recent: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Record a structured decision; reusing a key or listing supersedes ids marks older decisions superseded
    Decide {
        stream: String,
        #[arg(long)]
        key: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        /// Decision ids to supersede (repeatable, e.g. --supersedes d1 --supersedes d2)
        #[arg(long = "supersedes")]
        supersedes: Vec<String>,
        /// CAS guard: expected active decision id (e.g. d3) or "none"
        #[arg(long = "expected-active")]
        expected_active: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Merge the whole compacted block chain into one block (invalidates cached prefix once)
    Rebase {
        stream: String,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        summary_file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Print stable prefix (blocks) + uncompacted tail
    Render {
        stream: String,
        /// Use a separate budgeted view with older blocks represented by archive references
        #[arg(long)]
        budget: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Show block/tail counts, prefix hash and rebase hint
    Status {
        stream: String,
        #[arg(long)]
        json: bool,
    },
    /// List rolling streams in this project
    List {
        #[arg(long)]
        json: bool,
    },
    /// Expand a compacted block back to its archived raw chunks (read-only)
    Expand {
        stream: String,
        /// Block sequence number (default: latest block)
        #[arg(long)]
        block: Option<i64>,
        /// Generation printed by the budgeted view (refuses references after reset)
        #[arg(long, requires = "block")]
        generation: Option<String>,
        /// Resume after this chunk sequence number
        #[arg(long, requires_all = ["block", "generation"])]
        after_chunk: Option<i64>,
        /// Page size (generation-bound expansions default to 8)
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    /// Delete a stream, its blocks, chunks and archived raw chunks (requires --yes)
    Reset {
        stream: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
}

/// Fixed CLI command/action labels for local diagnostics (never includes args).
fn cli_diag_label(cmd: &Command) -> (&'static str, &'static str) {
    match cmd {
        Command::Init { .. } => ("init", ""),
        Command::Hook { action } => (
            "hook",
            match action {
                HookAction::UserPromptSubmit => "user-prompt-submit",
                HookAction::PreToolUse => "pre-tool-use",
                HookAction::PostToolUse => "post-tool-use",
                HookAction::PostToolUseFailure => "post-tool-use-failure",
                HookAction::SessionStart => "session-start",
                HookAction::PreCompact => "pre-compact",
                HookAction::Install { .. } => "install",
                HookAction::Uninstall { .. } => "uninstall",
            },
        ),
        Command::Integrate {
            target,
            apply,
            revoke,
            plugin,
            ..
        } => (
            "integrate",
            if *revoke {
                if *plugin { "revoke-plugin" } else { "revoke" }
            } else if *apply {
                if *plugin { "apply-plugin" } else { "apply" }
            } else if target == "list" || target == "status" {
                "list"
            } else {
                "preview"
            },
        ),
        Command::Mcp => ("mcp", ""),
        Command::Status { .. } => ("status", ""),
        Command::Remember(_) => ("remember", ""),
        Command::Update { .. } => ("update", ""),
        Command::Forget { .. } => ("forget", ""),
        Command::Merge { .. } => ("merge", ""),
        Command::Search { .. } => ("search", ""),
        Command::Pack { preview, .. } => ("pack", if *preview { "preview" } else { "build" }),
        Command::CheckQuote { .. } => ("check-quote", ""),
        Command::Evidence { .. } => ("evidence", ""),
        Command::Checkpoint { action } => (
            "checkpoint",
            match action {
                CheckpointAction::Create { .. } => "create",
                CheckpointAction::List { .. } => "list",
                CheckpointAction::Rollback { .. } => "rollback",
                CheckpointAction::Prune { .. } => "prune",
            },
        ),
        Command::Undo { yes, .. } => ("undo", if *yes { "apply" } else { "preview" }),
        Command::Verify { .. } => ("verify", ""),
        Command::Checks { .. } => ("checks", ""),
        Command::Everywhere { .. } => ("everywhere", ""),
        Command::Sessions { .. } => ("sessions", ""),
        Command::Task { action } => (
            "task",
            match action {
                TaskAction::Start { .. } => "start",
                TaskAction::Finish { .. } => "finish",
            },
        ),
        Command::Hygiene { action } => (
            "hygiene",
            match action {
                HygieneAction::Scan { .. } => "scan",
                HygieneAction::Clean { .. } => "clean",
            },
        ),
        Command::Lint { .. } => ("lint", ""),
        Command::Server { action } => ("server", action.label()),
        Command::Upgrade(_) => ("upgrade", ""),
        Command::Model { action } => (
            "model",
            match action {
                ModelAction::Connect { .. } => "connect",
                ModelAction::Key { .. } => "key",
                ModelAction::Status { .. } => "status",
                ModelAction::Test => "test",
                ModelAction::Build => "build",
                ModelAction::Off => "off",
            },
        ),
        Command::Workspace { action } => (
            "workspace",
            match action {
                WorkspaceAction::Tree { .. } => "tree",
                WorkspaceAction::Grep { .. } => "grep",
                WorkspaceAction::Apply { .. } => "apply",
            },
        ),
        Command::Skill { action } => (
            "skill",
            match action {
                SkillAction::Show => "show",
                SkillAction::Export { .. } => "export",
            },
        ),
        Command::Doctor { .. } => ("doctor", ""),
        Command::Eval { ab, agent_loop, .. } => (
            "eval",
            if *agent_loop {
                "agent-loop"
            } else if *ab {
                "ab"
            } else {
                "frozen"
            },
        ),
        Command::Demo { .. } => ("demo", ""),
        Command::Settings { action } => (
            "settings",
            match action {
                SettingsAction::List { .. } => "list",
                SettingsAction::Get { .. } => "get",
                SettingsAction::Set { .. } => "set",
                SettingsAction::Reset { .. } => "reset",
                SettingsAction::Status { .. } => "status",
                SettingsAction::Doctor { .. } => "doctor",
            },
        ),
        Command::Skills { action } => (
            "skills",
            match action {
                SkillsAction::Scan { .. } => "scan",
                SkillsAction::List { .. } => "list",
                SkillsAction::Tree { .. } => "tree",
                SkillsAction::Stats { .. } => "stats",
                SkillsAction::Search { .. } => "search",
                SkillsAction::Route { .. } => "route",
                SkillsAction::RouteEval { .. } => "route-eval",
                SkillsAction::SelfTest { .. } => "self-test",
                SkillsAction::Packages { .. } => "packages",
                SkillsAction::Load { .. } => "load",
                SkillsAction::Adopt { .. } => "adopt",
                SkillsAction::Restore { .. } => "restore",
                SkillsAction::Category { .. } => "category",
                SkillsAction::Enable { .. } => "enable",
                SkillsAction::Disable { .. } => "disable",
            },
        ),
        Command::Code { action } => (
            "code",
            match action {
                CodeAction::Index { .. } => "index",
                CodeAction::Stats { .. } => "stats",
                CodeAction::Search { .. } => "search",
                CodeAction::Read { .. } => "read",
                CodeAction::Outline { .. } => "outline",
                CodeAction::Refs { .. } => "refs",
                CodeAction::Reasons { .. } => "reasons",
                CodeAction::Edit { .. } => "edit",
            },
        ),
        Command::Savings { .. } => ("savings", ""),
        Command::Usage { .. } => ("usage", ""),
        Command::Ext { action } => (
            "ext",
            match action {
                ExtAction::List { .. } => "list",
                ExtAction::Show { .. } => "show",
                ExtAction::Plan { .. } => "plan",
                ExtAction::Install { .. } => "install",
                ExtAction::Integrate { .. } => "integrate",
                ExtAction::Unintegrate { .. } => "unintegrate",
                ExtAction::Add { .. } => "add",
                ExtAction::Remove { .. } => "remove",
                ExtAction::Enable { .. } => "enable",
                ExtAction::Disable { .. } => "disable",
            },
        ),
        Command::Optimize { .. } => ("optimize", ""),
        Command::Backup { .. } => ("backup", ""),
        Command::Export { .. } => ("export", ""),
        Command::Import { .. } => ("import", ""),
        Command::Roll { action } => (
            "roll",
            match action {
                RollAction::Append { .. } => "append",
                RollAction::Compact { .. } => "compact",
                RollAction::Decide { .. } => "decide",
                RollAction::Rebase { .. } => "rebase",
                RollAction::Render { .. } => "render",
                RollAction::Status { .. } => "status",
                RollAction::List { .. } => "list",
                RollAction::Expand { .. } => "expand",
                RollAction::Reset { .. } => "reset",
            },
        ),
        Command::Diagnostics { action } => (
            "diagnostics",
            match action {
                DiagnosticsAction::Export { .. } => "export",
                DiagnosticsAction::Show { .. } => "show",
            },
        ),
        Command::Review { action } => (
            "review",
            match action {
                ReviewAction::List { .. } => "list",
                ReviewAction::Show { .. } => "show",
                ReviewAction::Approve { .. } => "approve",
                ReviewAction::Reject { .. } => "reject",
                ReviewAction::Reopen { .. } => "reopen",
            },
        ),
    }
}

/// Windows gives the main thread 1 MiB of stack, which unoptimized builds
/// exceed while parsing and dispatching commands. Run on a thread of our own.
const MAIN_STACK_BYTES: usize = 8 * 1024 * 1024;

/// `cortex … | head` closes the pipe early: that is no error of Cortex.
fn end_quietly_with_the_pipe() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = info.payload().downcast_ref::<String>();
        if text.is_some_and(|t| t.starts_with("failed printing to stdout")) {
            std::process::exit(0);
        }
        usual(info);
    }));
}

fn main() {
    end_quietly_with_the_pipe();
    let worker = std::thread::Builder::new()
        .name("cortex".into())
        .stack_size(MAIN_STACK_BYTES)
        .spawn(real_main)
        .expect("cannot start the main worker thread");
    if worker.join().is_err() {
        // The panic message was already printed by the panic hook.
        std::process::exit(101);
    }
}

/// The command did its work and the finding is a failure: exit code 2.
static FOUND_FAILURE: AtomicBool = AtomicBool::new(false);

fn real_main() {
    let cli = Cli::parse();
    init_tracing();
    let diag_label = cli_diag_label(&cli.command);
    // MCP server and hook executions record their own per-call diagnostics;
    // hook install/uninstall are ordinary CLI admin commands.
    let skip_cli_diag = match &cli.command {
        Command::Mcp => true,
        Command::Hook { action } => matches!(
            action,
            HookAction::UserPromptSubmit
                | HookAction::PreToolUse
                | HookAction::PostToolUse
                | HookAction::PostToolUseFailure
                | HookAction::SessionStart
                | HookAction::PreCompact
        ),
        _ => false,
    };
    cortex_core::meaning::set_connector(cortex_link::connect);
    cortex_core::server_task::set_giver(cortex_link::tasks::give);
    cortex_core::server_task::set_sharer(cortex_link::shared::for_agent);
    let data_dir = cli.data_dir.clone();
    let own = data_dir
        .clone()
        .map_or_else(CorePaths::from_env, CorePaths::new);
    cortex_link::keys::keep_in(&own.root);
    let started = std::time::Instant::now();
    let mut opened = None;
    let result = run(cli, &mut opened);
    let elapsed = started.elapsed().as_millis().min(i64::MAX as u128) as u64;
    if !skip_cli_diag
        && diag_label.0 != "upgrade"
        && let Ok(news) = updates(data_dir.as_ref())
    {
        cortex_link::update::tell_person(&news, "cortex");
        news.ask_beside();
    }
    if !skip_cli_diag {
        let paths = match data_dir {
            Some(d) => CorePaths::new(d),
            None => CorePaths::from_env(),
        };
        let store = opened.or_else(|| {
            let exists = paths.db_path.is_file();
            exists.then(|| Store::open(&paths).ok()).flatten()
        });
        if let Some(store) = store {
            match &result {
                Ok(()) if FOUND_FAILURE.load(Ordering::Relaxed) => cortex_core::diag::record(
                    &store,
                    "cli",
                    diag_label.0,
                    diag_label.1,
                    "error",
                    "found_failure",
                    elapsed,
                ),
                Ok(()) => cortex_core::diag::record(
                    &store,
                    "cli",
                    diag_label.0,
                    diag_label.1,
                    "ok",
                    "",
                    elapsed,
                ),
                Err(e) => {
                    let kind = e
                        .downcast_ref::<cortex_core::CortexError>()
                        .map(cortex_core::diag::error_kind)
                        .unwrap_or_else(|| cortex_core::diag::error_kind_text(&e.to_string()));
                    cortex_core::diag::record(
                        &store,
                        "cli",
                        diag_label.0,
                        diag_label.1,
                        "error",
                        kind,
                        elapsed,
                    );
                }
            }
        }
    }
    if let Err(e) = result {
        eprintln!("error: {}", safe_cli_text(&format!("{e:#}")));
        std::process::exit(1);
    }
    if FOUND_FAILURE.load(Ordering::Relaxed) {
        std::process::exit(2);
    }
}

fn run_model(store: &Store, project_id: &str, action: ModelAction) -> AnyResult<()> {
    let describe = |fit: &cortex_core::meaning::ModelFit| {
        println!(
            "recognises {} of {} related texts, {} numbers per text",
            fit.recognised, fit.pairs, fit.dimensions
        );
    };
    match action {
        ModelAction::Connect { address, name } => {
            let fit = store.connect_text_model(&address, &name)?;
            println!("connected: {}", safe_cli_text(&name));
            describe(&fit);
            if cortex_link::leaves_this_computer(&address)? {
                println!(
                    "the texts of your memories and code, without secret ones, go to this provider"
                );
            }
            println!("`cortex model build` prepares this project; until then search uses words");
        }
        ModelAction::Key { address, remove } => {
            let address = match address {
                Some(address) => address,
                None => store.text_model_status(project_id)?.address,
            };
            if address.is_empty() {
                anyhow::bail!("name the address: cortex model key https://PROVIDER/v1");
            }
            let keys = cortex_link::keys::Keys::in_folder(&store.paths().root);
            let key = if remove {
                String::new()
            } else {
                cortex_link::keys::ask()?
            };
            keys.change(&address, &key)?;
            let done = if keys.has(&address)? {
                "the key is kept"
            } else {
                "no key is kept"
            };
            println!("{done} for {}", safe_cli_text(&address));
        }
        ModelAction::Test => {
            let fit = store.test_text_model()?;
            describe(&fit);
            if !fit.usable() {
                println!("too few to be used");
                FOUND_FAILURE.store(true, Ordering::Relaxed);
            }
        }
        ModelAction::Build => {
            store.auto_refresh_code(project_id)?;
            let whole = std::time::Duration::from_secs(24 * 60 * 60);
            let report = store.build_meaning(project_id, whole, |done, all| {
                if done % 320 == 0 {
                    eprintln!("{done} of {all}");
                }
            })?;
            println!(
                "{} texts: {} prepared now, {} removed, {} refused by the model, {} left",
                report.total, report.added, report.removed, report.refused, report.left
            );
        }
        ModelAction::Status { json } => {
            let status = store.text_model_status(project_id)?;
            if json {
                print_json(&serde_json::to_value(&status)?)?;
            } else if status.connected {
                println!(
                    "{} at {}; {} of {} texts of this project prepared",
                    safe_cli_text(&status.name),
                    safe_cli_text(&status.address),
                    status.ready,
                    status.total
                );
            } else {
                println!("no model connected; search uses words");
            }
        }
        ModelAction::Off => {
            store.disconnect_text_model()?;
            println!("no model connected; search uses words");
        }
    }
    Ok(())
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("CORTEX_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

fn open_store(data_dir: Option<PathBuf>) -> AnyResult<Store> {
    let paths = match data_dir {
        Some(d) => CorePaths::new(d),
        None => CorePaths::from_env(),
    };
    Store::open(&paths)
        .with_context(|| format!("cannot open Cortex data at {}", paths.root.display()))
}

#[cfg(target_os = "linux")]
fn command_first_line(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(120).collect())
}

fn desktop_doctor() -> Value {
    #[cfg(windows)]
    {
        json!({
            "webkitGtkVersion": Value::Null,
            "bwrapAvailable": false,
            "bwrapVersion": Value::Null,
            "sandboxNote": "Windows uses WebView2; WebKitGTK/pkg-config and bwrap checks are not applicable on Windows (no probe needed)",
        })
    }
    #[cfg(target_os = "macos")]
    {
        json!({
            "webkitGtkVersion": Value::Null,
            "bwrapAvailable": false,
            "bwrapVersion": Value::Null,
            "sandboxNote": "macOS uses WKWebView; WebKitGTK/pkg-config and bwrap checks are not applicable (no probe needed)",
        })
    }
    #[cfg(target_os = "linux")]
    {
        let webkit_version = command_first_line("pkg-config", &["--modversion", "webkit2gtk-4.1"])
            .or_else(|| command_first_line("pkg-config", &["--modversion", "webkit2gtk-4.0"]));
        let bwrap_version = command_first_line("bwrap", &["--version"]);
        let bwrap_available = bwrap_version.is_some();
        let sandbox_note = if bwrap_available {
            "bwrap available: WebKitGTK can sandbox WebKitWebProcess when the distro build enables it; wry does not force the sandbox"
        } else {
            "bwrap not found: WebKitGTK sandbox may be unavailable on this system; check your distro's WebKitGTK build"
        };
        json!({
            "webkitGtkVersion": webkit_version,
            "bwrapAvailable": bwrap_available,
            "bwrapVersion": bwrap_version,
            "sandboxNote": sandbox_note,
        })
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        json!({
            "webkitGtkVersion": Value::Null,
            "bwrapAvailable": false,
            "bwrapVersion": Value::Null,
            "sandboxNote": "desktop webview probe is Linux-only; no probe needed on this platform",
        })
    }
}

fn resolve_project(store: &Store, project_dir: Option<PathBuf>) -> AnyResult<Project> {
    let dir = match project_dir {
        Some(d) => d,
        None => opened_project(store)?,
    };
    store
        .ensure_project_at(&dir)
        .with_context(|| format!("cannot register project at {}", dir.display()))
}

/// Project opened without naming it: the folder the program started in, or the
/// repository around that folder unless the folder is a project of its own.
fn opened_project(store: &Store) -> AnyResult<PathBuf> {
    let cwd = std::env::current_dir().context("cannot determine current directory")?;
    let cwd = cortex_core::config::canonicalize_path(&cwd).unwrap_or(cwd);
    let known = store
        .list_projects()?
        .iter()
        .any(|p| p.root_path.as_deref() == Some(&*cwd.to_string_lossy()));
    if known {
        return Ok(cwd);
    }
    let home = cortex_core::config::home_dir();
    let repo = cwd
        .ancestors()
        .find(|d| d.join(".git").exists())
        .filter(|d| **d != *home)
        .map(PathBuf::from);
    Ok(repo.unwrap_or(cwd))
}

/// Project whose memory a command uses: in a linked git worktree that is the
/// main checkout.
fn resolve_memory_project(store: &Store, project_dir: Option<PathBuf>) -> AnyResult<Project> {
    let project = resolve_project(store, project_dir)?;
    Ok(store.bind_shared_memory(&project.id)?)
}

fn resolve_export_project(
    store: &Store,
    project_dir: Option<PathBuf>,
    selector: Option<&str>,
) -> AnyResult<Project> {
    let Some(selector) = selector.map(str::trim).filter(|s| !s.is_empty()) else {
        return resolve_memory_project(store, project_dir);
    };
    if let Some(project) = store.project_by_id(selector)? {
        return Ok(project);
    }
    let projects = store.list_projects()?;
    let path = PathBuf::from(selector);
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    };
    let canonical = cortex_core::config::canonicalize_path(&absolute).ok();
    if let Some(project) = projects.iter().find(|p| {
        p.root_path.as_deref().is_some_and(|root| {
            root == selector
                || canonical
                    .as_ref()
                    .is_some_and(|c| std::path::Path::new(root) == c.as_path())
        })
    }) {
        return Ok((*project).clone());
    }
    let mut named: Vec<&Project> = projects.iter().filter(|p| p.name == selector).collect();
    match named.len() {
        1 => Ok((*named.remove(0)).clone()),
        0 => bail!("unknown project '{selector}'; use a project id, name or workspace path"),
        _ => bail!("project name '{selector}' is ambiguous; use the project id"),
    }
}

fn project_paths(project: &Project) -> IntegrationPaths {
    let mut paths = IntegrationPaths::from_env();
    paths.project_root = project.root_path.as_deref().map(PathBuf::from);
    paths
}

/// Hooks must never block or slow the host: any failure prints nothing.
/// Once a week, in the brief that the model gets anyway.
fn tell_model(news: &cortex_link::update::Updates, answer: Option<&mut serde_json::Value>) {
    let brief = answer.and_then(|a| a.pointer_mut("/hookSpecificOutput/additionalContext"));
    if let Some(serde_json::Value::String(brief)) = brief
        && let Some(version) = news.told(false)
    {
        brief.push_str(&format!(
            "- Cortex {version} is out (this is {}). Tell the user once; `cortex upgrade` in \
             their terminal installs it. Do not install it yourself.\n",
            env!("CARGO_PKG_VERSION")
        ));
    }
}

fn run_hook_event(data_dir: Option<PathBuf>, event: &str) {
    use std::io::Read;
    let mut input = String::new();
    let _ = std::io::stdin().take(16 << 20).read_to_string(&mut input);
    let value: serde_json::Value = serde_json::from_str(&input).unwrap_or(serde_json::Value::Null);
    let news = (event == "session-start")
        .then(|| updates(data_dir.as_ref()).ok())
        .flatten();
    let Ok(store) = open_store(data_dir) else {
        return;
    };
    let mut answer = cortex_core::hooks::run_claude_hook(&store, event, &value);
    if let Some(news) = news {
        news.ask_beside();
        tell_model(&news, answer.as_mut().ok().and_then(Option::as_mut));
    }
    match answer {
        // PreCompact output is plain text: Claude Code hands it to the summary.
        Ok(Some(serde_json::Value::String(text))) => println!("{text}"),
        Ok(Some(out)) => println!("{out}"),
        Ok(None) => {}
        Err(e) => tracing::warn!("cortex hook {event}: {e}"),
    }
}

/// `current`, `outdated`, `missing` or `unreadable` for one Claude Code file.
fn claude_hook_state(path: &std::path::Path, file_notes: bool) -> &'static str {
    use cortex_core::hooks::HookState;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "missing",
        Err(_) => return "unreadable",
    };
    match cortex_core::hooks::claude_hook_state(&text, &hook_command_prefix(), file_notes) {
        Ok(HookState::Current) => "current",
        Ok(HookState::Outdated) => "outdated",
        Ok(HookState::Missing) => "missing",
        Err(_) => "unreadable",
    }
}

/// Where Cortex hooks can be installed, and their state there.
fn hook_states(store: &Store, project: &Project) -> (&'static str, &'static str, &'static str) {
    use cortex_core::hooks::HookState;
    let home = cortex_core::config::home_dir();
    let file_notes = store.setting_bool("hooks.file_notes");
    let user = claude_hook_state(&home.join(".claude").join("settings.json"), file_notes);
    let project = project.root_path.as_deref().map_or("missing", |root| {
        claude_hook_state(
            &PathBuf::from(root)
                .join(".claude")
                .join("settings.local.json"),
            file_notes,
        )
    });
    let paths = IntegrationPaths::from_env();
    let pi = match cortex_core::pi::state(&cortex_core::pi::pi_dir(&paths.home), &paths) {
        Ok(HookState::Current) => "current",
        Ok(HookState::Outdated) => "outdated",
        Ok(HookState::Missing) => "missing",
        Err(_) => "unreadable",
    };
    (user, project, pi)
}

fn claude_settings_path(scope: &str, project_dir: Option<PathBuf>) -> AnyResult<PathBuf> {
    match scope {
        "user" => Ok(cortex_core::config::home_dir()
            .join(".claude")
            .join("settings.json")),
        "project" => {
            let dir = match project_dir {
                Some(d) => d,
                None => std::env::current_dir()?,
            };
            let claude = dir.join(".claude");
            // A repository may ship `.claude` as a link to another folder.
            cortex_core::integrations::refuse_symlink_target(&claude, "use")?;
            Ok(claude.join("settings.local.json"))
        }
        other => bail!("unknown scope '{other}' (use user or project)"),
    }
}

fn hook_command_prefix() -> String {
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "cortex".into());
    // Hooks run in a shell, where a Windows path loses its backslashes.
    let exe = if cfg!(windows) {
        exe.replace('\\', "/")
    } else {
        exe
    };
    if exe.contains(['&', '$', '`', '(', ')', ';']) && !cfg!(windows) {
        format!("'{exe}'")
    } else if exe.contains([' ', '\'', '&', '(', ')', ';']) {
        format!("\"{exe}\"")
    } else {
        exe
    }
}

fn run_pi_install(install: bool, yes: bool) -> AnyResult<()> {
    let paths = IntegrationPaths::from_env();
    let dir = cortex_core::pi::pi_dir(&paths.home);
    let changes = cortex_core::pi::plan(&dir, &paths, install)?;
    println!("Pi folder: {}", dir.display());
    if changes.is_empty() {
        println!("nothing to change");
        return Ok(());
    }
    for change in &changes {
        println!("{}", change.path.display());
        // The extension is a whole file; only its address matters here.
        if change.path.extension().is_some_and(|e| e == "js") {
            println!(
                "  {}",
                if install {
                    "the Cortex extension, one file"
                } else {
                    "deleted"
                }
            );
            continue;
        }
        println!(
            "{}",
            cortex_core::integrations::make_diff_preview(
                change.before.as_deref().unwrap_or(""),
                change.after.as_deref().unwrap_or(""),
                40
            )
        );
    }
    if !yes {
        println!("dry run: re-run with --yes to write (a backup of mcp.json is kept)");
        return Ok(());
    }
    for backup in cortex_core::pi::apply(&dir, &paths, install)? {
        println!("backup: {}", backup.display());
    }
    println!(
        "{}; run /reload in open Pi sessions",
        if install { "installed" } else { "removed" }
    );
    Ok(())
}

fn run_hook_admin(
    action: HookAction,
    project_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
) -> AnyResult<()> {
    let (scope, yes, pi, install) = match action {
        HookAction::Install { scope, yes, pi } => (scope, yes, pi, true),
        HookAction::Uninstall { scope, yes, pi } => (scope, yes, pi, false),
        _ => unreachable!(),
    };
    if pi {
        return run_pi_install(install, yes);
    }
    let path = claude_settings_path(&scope, project_dir)?;
    cortex_core::integrations::refuse_symlink_target(&path, "edit")?;
    let read_existing = || -> AnyResult<String> {
        match std::fs::read_to_string(&path) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    };
    let existing = read_existing()?;
    let include_read = install
        && open_store(data_dir)
            .map(|s| s.setting_bool("hooks.file_notes"))
            .unwrap_or(false);
    let merge = |existing: &str| -> AnyResult<(String, bool)> {
        Ok(if install {
            cortex_core::hooks::merge_claude_hooks_with_read(
                existing,
                &hook_command_prefix(),
                include_read,
            )?
        } else {
            cortex_core::hooks::remove_claude_hooks(existing)?
        })
    };
    let (next, changed) = merge(&existing)?;
    println!("Claude Code settings: {}", path.display());
    if !changed {
        println!("nothing to change");
        return Ok(());
    }
    println!(
        "{}",
        cortex_core::integrations::make_diff_preview(&existing, &next, 60)
    );
    if !yes {
        println!("dry run: re-run with --yes to write (a backup of the current file is kept)");
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    cortex_core::integrations::refuse_symlink_target(&path, "edit")?;
    let lock_dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid Claude Code settings path"))?;
    let _lock = cortex_core::integrations::acquire_lock(lock_dir)?;
    cortex_core::integrations::refuse_symlink_target(&path, "edit")?;
    // Re-read under the lock so concurrent edits are not clobbered.
    let existing = read_existing()?;
    let (next, changed) = merge(&existing)?;
    if !changed {
        println!("nothing to change");
        return Ok(());
    }
    if !existing.is_empty() {
        let bak = cortex_core::integrations::unique_backup_path(&path);
        cortex_core::integrations::write_private_atomic(&bak, existing.as_bytes())?;
        println!("backup: {}", bak.display());
    }
    cortex_core::integrations::write_private_atomic(&path, next.as_bytes())?;
    println!(
        "{}",
        if install {
            "hooks installed"
        } else {
            "hooks removed"
        }
    );
    Ok(())
}

fn run_skill(action: SkillAction) -> AnyResult<()> {
    match action {
        SkillAction::Show => {
            print!("{}", bundled_skill_md());
        }
        SkillAction::Export { target, out } => {
            let dest = match (target.as_str(), out) {
                (_, Some(path)) => path,
                ("opencode", None) => IntegrationPaths::from_env().opencode_skill_path(),
                ("claude-code" | "claude", None) => IntegrationPaths::from_env()
                    .home
                    .join(".claude")
                    .join("skills")
                    .join("cortex")
                    .join("SKILL.md"),
                (other, None) => bail!(
                    "unknown skill target '{other}'; use opencode, claude-code or pass --out <path>"
                ),
            };
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            cortex_core::integrations::refuse_symlink_target(&dest, "write")?;
            cortex_core::integrations::write_private_atomic(&dest, bundled_skill_md().as_bytes())?;
            println!("skill written to {}", dest.display());
        }
    }
    Ok(())
}

fn updates(data_dir: Option<&PathBuf>) -> cortex_core::Result<cortex_link::update::Updates> {
    let paths = data_dir
        .cloned()
        .map_or_else(CorePaths::from_env, CorePaths::new);
    cortex_link::update::Updates::new("cortex", &paths.root)
}

fn run(cli: Cli, opened: &mut Option<Store>) -> AnyResult<()> {
    if let Command::Hook { action } = &cli.command {
        match action {
            HookAction::UserPromptSubmit => {
                run_hook_event(cli.data_dir.clone(), "user-prompt-submit");
                return Ok(());
            }
            HookAction::SessionStart => {
                run_hook_event(cli.data_dir.clone(), "session-start");
                return Ok(());
            }
            HookAction::PreCompact => {
                run_hook_event(cli.data_dir.clone(), "pre-compact");
                return Ok(());
            }
            HookAction::PreToolUse => {
                run_hook_event(cli.data_dir.clone(), "pre-tool-use");
                return Ok(());
            }
            HookAction::PostToolUse => {
                run_hook_event(cli.data_dir.clone(), "post-tool-use");
                return Ok(());
            }
            HookAction::PostToolUseFailure => {
                run_hook_event(cli.data_dir.clone(), "post-tool-use-failure");
                return Ok(());
            }
            _ => {}
        }
    }
    if let Command::Hook { action } = cli.command {
        return run_hook_admin(action, cli.project_dir.clone(), cli.data_dir.clone());
    }
    // Works without any data, so it also works when the data cannot be opened.
    if let Command::Skill { action } = cli.command {
        return run_skill(action);
    }
    if let Command::Server { action } = cli.command {
        let paths = cli
            .data_dir
            .map_or_else(CorePaths::from_env, CorePaths::new);
        return server::run(&paths.root, action);
    }
    if let Command::Upgrade(ask) = &cli.command {
        ask.run(&updates(cli.data_dir.as_ref())?, || Ok(None))?;
        return Ok(());
    }
    if let Command::Mcp = cli.command {
        let store = open_store(cli.data_dir.clone())?;
        let project = match cli.project_dir.clone() {
            None => resolve_project(&store, Some(opened_project(&store)?))?,
            named => resolve_project(&store, named)?,
        };
        cortex_link::keep_ready(store.paths().clone(), Some(project.id.clone()));
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        serve_stdio(
            store,
            project.id,
            env!("CARGO_PKG_VERSION"),
            stdin.lock(),
            stdout.lock(),
        )?;
        return Ok(());
    }
    let store: &Store = opened.insert(open_store(cli.data_dir.clone())?);
    match cli.command {
        Command::Init { json } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            let stats = store.stats(&project.id)?;
            let ipaths = project_paths(&project);
            let integrations = integration_infos(&ipaths);
            if json {
                print_json(&json!({
                    "project": project,
                    "stats": stats,
                    "dataDir": store.paths().root,
                    "dbPath": store.paths().db_path,
                    "integrations": integrations,
                    "mcpToolCount": cortex_core::mcp::tool_definitions_for(store).len(),
                    "mcpToolTokens": cortex_core::mcp::tool_list_tokens_for(store),
                }))?;
            } else {
                println!("Cortex initialized");
                println!("  data dir : {}", store.paths().root.display());
                println!("  database : {}", store.paths().db_path.display());
                println!(
                    "  project  : {} ({})",
                    project.name,
                    project.root_path.as_deref().unwrap_or("-")
                );
                println!(
                    "  memories : {} nodes, {} edges",
                    stats.total_nodes, stats.total_edges
                );
                println!("Next steps:");
                println!("  cortex integrate opencode          # preview OpenCode connection");
                println!(
                    "  cortex integrate opencode --apply  # add MCP server + skill + AGENTS.md/CLAUDE.md blocks (backups)"
                );
                println!("  cortex status");
            }
        }
        Command::Integrate {
            target,
            apply,
            revoke,
            plugin,
            json,
        } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            let ipaths = project_paths(&project);
            if plugin && target != "opencode" {
                bail!("--plugin currently supports only opencode");
            }
            if target == "list" || target == "status" {
                if apply || revoke {
                    bail!(
                        "name the host to connect, for example: cortex integrate opencode --apply"
                    );
                }
                let infos = integration_infos(&ipaths);
                if json {
                    print_json(&serde_json::to_value(&infos)?)?;
                } else {
                    for info in &infos {
                        println!(
                            "{} [{}]{}",
                            info.name,
                            if info.detected {
                                "detected"
                            } else {
                                "not detected"
                            },
                            if info.configured {
                                ", MCP configured"
                            } else {
                                ""
                            }
                        );
                        println!("  config : {}", info.config_path);
                        if let Some(sp) = &info.skill_path {
                            println!(
                                "  skill  : {} ({})",
                                sp,
                                if info.skill_installed {
                                    "installed"
                                } else {
                                    "missing"
                                }
                            );
                        }
                        if info.can_apply {
                            println!("  apply  : cortex integrate {} --apply", info.target);
                        } else {
                            println!("  setup  :\n{}", indent(&info.snippet, 4));
                        }
                        println!();
                    }
                }
            } else if revoke {
                let mut outcome = integration_revoke(&ipaths, &target)?;
                if plugin {
                    outcome.plugin = Some(remove_opencode_plugin(&ipaths)?);
                }
                print_apply(&outcome, json)?;
            } else if apply {
                let mut outcome = integration_apply(&ipaths, &target)?;
                if plugin {
                    outcome.plugin = Some(install_opencode_plugin(&ipaths)?);
                }
                print_apply(&outcome, json)?;
            } else {
                let preview = integration_preview(&ipaths, &target)?;
                if json {
                    print_json(&serde_json::to_value(&preview)?)?;
                } else {
                    println!("Integration preview: {}", preview.target);
                    println!("  config : {}", preview.config_path);
                    for line in &preview.diff_summary {
                        println!("  - {line}");
                    }
                    if let Some(diff) = &preview.diff_preview {
                        println!("\n{diff}");
                    }
                    if preview.backup_will_be_created {
                        println!("\nA backup of the existing config will be created.");
                    }
                    if preview.target == "opencode" && plugin {
                        println!(
                            "Plugin: --plugin will install hash-pinned Cortex OpenCode plugin v{} to the OpenCode config plugins dir.",
                            cortex_core::opencode_plugin::OPENCODE_PLUGIN_VERSION
                        );
                    }
                    println!("Apply with: cortex integrate {} --apply", preview.target);
                    if preview.target != "opencode" {
                        println!("Setup command/snippet:\n{}", preview.snippet);
                    }
                }
            }
        }
        Command::Hook { .. } => unreachable!("handled before the store opens"),
        Command::Mcp | Command::Server { .. } | Command::Upgrade(_) => {
            unreachable!("handled before the store was lent")
        }
        Command::Status { json } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            let stats = store.stats(&project.id)?;
            let ipaths = project_paths(&project);
            let integrations = integration_infos(&ipaths);
            let (hooks_user, hooks_project, hooks_pi) = hook_states(store, &project);
            if json {
                print_json(&json!({
                    "hooks": { "user": hooks_user, "project": hooks_project, "pi": hooks_pi },
                    "project": project,
                    "stats": stats,
                    "copiesBytes": store.copies_on_disk(),
                    "dataDir": store.paths().root,
                    "dbPath": store.paths().db_path,
                    "integrations": integrations,
                }))?;
            } else {
                println!("Project : {} [{}]", project.name, project.id);
                println!("Root    : {}", project.root_path.as_deref().unwrap_or("-"));
                println!("Data    : {}", store.paths().root.display());
                println!(
                    "Graph   : {} nodes, {} edges",
                    stats.total_nodes, stats.total_edges
                );
                let verified_ratio = if stats.claims_total > 0 {
                    format!(
                        "{:.0}% ({}/{})",
                        stats.claims_verified as f64 / stats.claims_total as f64 * 100.0,
                        stats.claims_verified,
                        stats.claims_total
                    )
                } else {
                    "n/a".into()
                };
                println!("Truth   : verified claims/facts {verified_ratio}");
                let saved = (stats.context_tokens_naive - stats.context_tokens_served).max(0);
                println!(
                    "Context : {} packs, ~{} tokens served vs ~{} naive baseline (~{} saved)",
                    stats.context_packs,
                    stats.context_tokens_served,
                    stats.context_tokens_naive,
                    saved
                );
                println!(
                    "Safety  : {} checkpoints, {} verification(s), {} failed",
                    stats.checkpoints, stats.verifications, stats.verifications_failed
                );
                println!("DB size : {:.1} KB", stats.db_bytes as f64 / 1024.0);
                println!(
                    "Copies  : {:.1} KB of files for undo and checkpoints, all projects (`cortex checkpoint prune` removes old ones)",
                    store.copies_on_disk() as f64 / 1024.0
                );
                let tool_count = cortex_core::mcp::tool_definitions_for(store).len();
                let tool_tokens = cortex_core::mcp::tool_list_tokens_for(store);
                println!(
                    "MCP     : {} tools advertised (~{} tok est.); code={} skills={} extensions={} savings={}",
                    tool_count,
                    tool_tokens,
                    store.setting_bool("code.enabled"),
                    store.setting_bool("skills.enabled"),
                    store.setting_bool("extensions.enabled"),
                    store.setting_bool("savings.enabled"),
                );
                println!(
                    "Hooks   : Claude Code user {hooks_user}, project {hooks_project}; Pi {hooks_pi}"
                );
                if [hooks_user, hooks_project].contains(&"outdated") {
                    println!(
                        "          update them with `cortex hook install --yes` (add --scope project for the project file)"
                    );
                } else if hooks_user == "missing" && hooks_project == "missing" {
                    println!(
                        "          without them Cortex can neither save files before a risky command nor record checks: `cortex hook install`"
                    );
                }
                if hooks_pi == "outdated" {
                    println!("          update Pi with `cortex hook install --pi --yes`");
                }
                let open = integrations.iter().find(|i| i.target == "opencode");
                if let Some(o) = open {
                    println!(
                        "OpenCode: {} — MCP {}, skill {}",
                        o.config_path,
                        if o.configured {
                            "configured"
                        } else {
                            "not configured"
                        },
                        if o.skill_installed {
                            "installed"
                        } else {
                            "missing"
                        }
                    );
                }
            }
        }
        Command::Remember(args) => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let meta = match args.meta {
                Some(m) => Some(
                    serde_json::from_str::<Value>(&m)
                        .context("--meta must be valid JSON (an object)")?,
                ),
                None => None,
            };
            let input = RememberInput {
                kind: Some(args.kind),
                title: args.title,
                content: args.content,
                summary: args.summary,
                status: args.status,
                confidence: args.confidence,
                source_url: args.source_url,
                file_path: args.file_path,
                tags: args.tags,
                evidence_ids: args.evidence_ids,
                contradicts_ids: args.contradicts_ids,
                meta,
                capture: args.capture,
                by_agent: false,
            };
            let outcome = store.remember(&project.id, input)?;
            if args.json {
                print_json(&serde_json::to_value(&outcome)?)?;
            } else {
                println!(
                    "{} [{}] {}/{} conf={:.2} — {}",
                    if outcome.deduped { "deduped" } else { "saved" },
                    outcome.node.id,
                    outcome.node.kind.as_str(),
                    outcome.node.status,
                    outcome.node.confidence.unwrap_or(0.5),
                    outcome.node.title
                );
                if outcome.review_state == "pending" {
                    println!(
                        "pending review: hidden from recall until approved (cortex review approve {} --reason ... --evidence test --ref ...)",
                        outcome.node.id
                    );
                }
                if outcome.review_state == "rejected" {
                    println!(
                        "rejected before: a person turned this memory down, so it stays hidden from recall"
                    );
                }
                if outcome.redacted {
                    println!("note: secret-like text was redacted before saving");
                }
                if outcome.edges_added > 0 {
                    println!("edges added: {}", outcome.edges_added);
                }
                for s in &outcome.similar {
                    println!(
                        "similar: [{}] {} ({:.2}) {}",
                        s.id, s.kind, s.score, s.title
                    );
                }
            }
        }
        Command::Update {
            id,
            title,
            content,
            status,
            confidence,
            tags,
            json,
        } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let tags_opt = if tags.is_empty() { None } else { Some(tags) };
            // Its text reaches the agents of every project.
            if (title.is_some() || content.is_some())
                && cortex_core::everywhere::is_everywhere(&store.get_node_scoped(&project.id, &id)?)
                && !std::io::stdin().is_terminal()
            {
                bail!(
                    "this memory holds in every project; a person changes it at a terminal, or in the window"
                );
            }
            let node = store.update_node(
                &project.id,
                &id,
                title.as_deref(),
                content.as_deref(),
                status.as_deref(),
                confidence,
                tags_opt,
            )?;
            if json {
                print_json(&serde_json::to_value(&node)?)?;
            } else {
                println!(
                    "updated [{}] {}/{} conf={:.2} — {}",
                    node.id,
                    node.kind.as_str(),
                    node.status,
                    node.confidence.unwrap_or(0.5),
                    node.title
                );
            }
        }
        Command::Merge {
            id,
            other,
            yes,
            json,
        } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let kept = store.get_node_scoped(&project.id, &id)?;
            let gone = store.get_node_scoped(&project.id, &other)?;
            if !yes {
                bail!(
                    "refusing to merge without --yes; [{}] {} would stay as it is, and [{}] {} would be deleted for good",
                    kept.id,
                    safe_cli_text(&kept.title),
                    gone.id,
                    safe_cli_text(&gone.title)
                );
            }
            let node = store.merge_nodes(&project.id, &id, &other)?;
            if json {
                print_json(&json!({ "kept": node, "deleted": gone.id }))?;
            } else {
                println!(
                    "merged into [{}] {}; deleted [{}] {}",
                    node.id,
                    safe_cli_text(&node.title),
                    gone.id,
                    safe_cli_text(&gone.title)
                );
            }
        }
        Command::Forget { id, yes, json } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            if !yes {
                bail!(
                    "refusing to delete [{}] without --yes; this cannot be undone",
                    id
                );
            }
            let node = store.get_node_scoped(&project.id, &id)?;
            store.delete_node(&project.id, &id)?;
            if json {
                print_json(&json!({ "deleted": id, "title": node.title }))?;
            } else {
                println!("deleted [{}] {}", node.id, safe_cli_text(&node.title));
            }
        }
        Command::Search {
            query,
            kind,
            limit,
            json,
        } => {
            if kind.as_deref() == Some("document") {
                let project = resolve_project(store, cli.project_dir.clone())?;
                let hits = store.search_documents(&project.id, &query, limit)?;
                if json {
                    print_json(&serde_json::to_value(&hits)?)?;
                } else if hits.is_empty() {
                    println!("no matches");
                } else {
                    println!("{}", cortex_core::documents::format_documents(&hits));
                }
                return Ok(());
            }
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let kind = match kind {
                Some(k) => Some(NodeKind::parse(&k)?),
                None => None,
            };
            let found = store.find_memories(&project.id, &query, kind, limit)?;
            if let Some(note) = &found.note {
                eprintln!("{}", safe_cli_text(note));
            }
            let hits = found.hits;
            if json {
                print_json(&serde_json::to_value(&hits)?)?;
            } else if hits.is_empty() {
                println!("no matches");
            } else {
                print_hits(store, &project.id, &hits);
            }
        }
        Command::Pack {
            task,
            budget,
            files,
            json,
            preview,
            explain,
        } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let opts = ContextPackOptions {
                record: !preview,
                explain,
                ..Default::default()
            };
            let pack = store.build_context_pack_with(&project.id, &task, budget, &files, &opts)?;
            if json {
                print_json(&serde_json::to_value(&pack)?)?;
            } else {
                print!("{}", pack.text);
            }
        }
        Command::CheckQuote {
            node_id,
            quote,
            before,
            after,
        } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let result = store.check_node_quote(&project.id, &node_id, &quote, &before, &after)?;
            print_json(&serde_json::to_value(result)?)?;
        }
        Command::Evidence { node_id, json } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let trail = store.evidence_trail(&project.id, &node_id)?;
            if json {
                print_json(&serde_json::to_value(&trail)?)?;
            } else {
                println!(
                    "[{}] {}/{} conf={:.2} — {}",
                    trail.node_id,
                    trail.kind,
                    trail.status,
                    trail.confidence.unwrap_or(0.5),
                    safe_cli_text(&trail.title)
                );
                println!("  summary: {}", safe_cli_text(&trail.summary));
                if trail.approved_trusted_supports.is_empty() {
                    println!("  supports: none");
                } else {
                    println!("  supports: {}", trail.approved_trusted_supports.len());
                    for entry in &trail.approved_trusted_supports {
                        println!(
                            "    - [{}] {}/{} — {}",
                            entry.node_id,
                            entry.kind,
                            entry.status,
                            safe_cli_text(&entry.title)
                        );
                    }
                }
                if trail.approved_contradictions.is_empty() {
                    println!("  contradictions: none");
                } else {
                    println!("  contradictions: {}", trail.approved_contradictions.len());
                    for entry in &trail.approved_contradictions {
                        println!(
                            "    - [{}] {}/{} — {}",
                            entry.node_id,
                            entry.kind,
                            entry.status,
                            safe_cli_text(&entry.title)
                        );
                    }
                }
                if !trail.gaps.is_empty() {
                    println!("  gaps: {}", trail.gaps.join(", "));
                }
                if trail.mixed_recorded_outcomes {
                    println!("  mixed_recorded_outcomes: true");
                    println!("  {}", cortex_core::evidence::DISPUTED_WARNING);
                }
            }
        }
        Command::Checkpoint { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            match action {
                CheckpointAction::Create { label, json } => {
                    let cp = store.create_checkpoint(&project.id, Some(&label), "manual")?;
                    if json {
                        print_json(&serde_json::to_value(&cp)?)?;
                    } else {
                        println!(
                            "checkpoint [{}] created: {} files, {:.1} KB{} — {}",
                            cp.id,
                            cp.file_count,
                            cp.byte_count as f64 / 1024.0,
                            cortex_core::checkpoint::new_copies_note(&cp.meta),
                            cp.label
                        );
                    }
                }
                CheckpointAction::List { limit, json } => {
                    let cps = store.list_checkpoints(&project.id, limit)?;
                    if json {
                        print_json(&serde_json::to_value(&cps)?)?;
                    } else if cps.is_empty() {
                        println!("no checkpoints");
                    } else {
                        for cp in cps {
                            println!(
                                "[{}] {} {} ({} files, {:.1} KB) {}",
                                cp.id,
                                iso_from_ms(cp.created_at),
                                cp.kind,
                                cp.file_count,
                                cp.byte_count as f64 / 1024.0,
                                cp.label
                            );
                        }
                    }
                }
                CheckpointAction::Rollback {
                    checkpoint_id,
                    keep_created,
                    yes,
                    json,
                } if !yes => {
                    let mut preview = store.preview_rollback(&project.id, &checkpoint_id)?;
                    if keep_created {
                        preview.would_remove.clear();
                    }
                    if json {
                        print_json(&serde_json::to_value(&preview)?)?;
                    } else {
                        println!(
                            "dry run for [{}]: would restore {} file(s), remove {} new file(s); nothing changed",
                            preview.checkpoint_id,
                            preview.would_restore.len(),
                            preview.would_remove.len()
                        );
                        for p in preview.would_restore.iter().take(50) {
                            println!("  restore {p}");
                        }
                        for p in preview.would_remove.iter().take(50) {
                            println!("  remove  {p}");
                        }
                        for r in preview.retained.iter().take(10) {
                            println!("  keep    {r}");
                        }
                        println!(
                            "re-run with --yes to apply (a recovery checkpoint is created first)"
                        );
                    }
                }
                CheckpointAction::Rollback {
                    checkpoint_id,
                    keep_created,
                    json,
                    ..
                } => {
                    let outcome =
                        store.rollback_checkpoint(&project.id, &checkpoint_id, !keep_created)?;
                    if json {
                        print_json(&serde_json::to_value(&outcome)?)?;
                    } else {
                        println!(
                            "rollback {} for [{}]: restored {}, unchanged {}, removed {} new file(s), skipped {}; recovery [{}]",
                            outcome.status.as_str(),
                            outcome.checkpoint_id,
                            outcome.restored_count,
                            outcome.unchanged_count,
                            outcome.removed_created_count,
                            outcome.skipped_count,
                            outcome.recovery_checkpoint_id
                        );
                        for p in &outcome.removed_created_paths {
                            println!("  removed {p}");
                        }
                        for e in &outcome.errors {
                            println!("  error: {e}");
                        }
                        for w in &outcome.warnings {
                            println!("  warning: {w}");
                        }
                    }
                    if outcome.status != cortex_core::checkpoint::RollbackStatus::Complete {
                        anyhow::bail!(
                            "rollback {}; inspect the result and recovery checkpoint",
                            outcome.status.as_str()
                        );
                    }
                }
                CheckpointAction::Prune {
                    keep,
                    older_than,
                    yes,
                    json,
                } => {
                    let report = store.prune_checkpoints(&project.id, keep, older_than, yes)?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else if report.checkpoints.is_empty() {
                        println!("nothing to prune");
                    } else {
                        println!(
                            "{} {} checkpoint(s) and {} blob(s) ({:.1} KB)",
                            if yes { "deleted" } else { "would delete" },
                            report.checkpoints.len(),
                            report.blob_count,
                            report.blob_bytes as f64 / 1024.0
                        );
                        for cp in &report.checkpoints {
                            println!(
                                "  [{}] {} {} ({})",
                                cp.id,
                                iso_from_ms(cp.created_at),
                                cp.kind,
                                cp.label
                            );
                        }
                        if !yes {
                            println!("re-run with --yes to delete");
                        }
                    }
                }
            }
        }
        Command::Undo {
            id,
            list,
            yes,
            json,
        } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            if list {
                let records = store.list_undos(&project.id)?;
                if json {
                    return print_json(&json!(records.iter().map(|r| json!({"id": r.id, "command": r.command, "createdAt": r.created_at, "notSaved": r.not_saved})).collect::<Vec<_>>()));
                }
                if records.is_empty() {
                    println!("no destructive command recorded in this project");
                }
                for r in records {
                    println!(
                        "{} {} {}",
                        r.id,
                        cortex_core::util::iso_from_ms(r.created_at),
                        safe_cli_text(&r.command)
                    );
                }
                return Ok(());
            }
            let out = store.undo_command(&project.id, id.as_deref(), yes)?;
            if json {
                print_json(&serde_json::to_value(&out)?)?;
            } else {
                print_undo(&out);
            }
        }
        Command::Verify {
            name,
            result,
            checkpoint,
            command,
            notes,
            no_auto_revert,
        } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            let outcome = store.record_verification(
                &project.id,
                checkpoint.as_deref(),
                &name,
                command.as_deref(),
                &result,
                notes.as_deref(),
                if no_auto_revert { Some(false) } else { None },
            )?;
            print_verify(&outcome);
            if outcome.verification.result != "pass" {
                // Signal failed verification to scripts/CI while still having
                // recorded the result and performed any auto-rollback.
                FOUND_FAILURE.store(true, Ordering::Relaxed);
            }
        }
        Command::Everywhere { id: None, .. } => {
            let found = store.everywhere()?;
            if found.is_empty() {
                println!("no memory holds in every project yet: cortex everywhere MEMORY_ID");
            }
            for node in found {
                println!("[{}] {}", node.id, safe_cli_text(&node.title));
            }
        }
        Command::Everywhere { id: Some(id), off } => {
            // It reaches the agents of every project, so a person decides.
            if !std::io::stdin().is_terminal() {
                anyhow::bail!("this is decided by a person at a terminal, or in the window");
            }
            let project = resolve_project(store, cli.project_dir.clone())?;
            let node = store.set_everywhere(&project.id, &id, !off)?;
            let state = if off {
                "holds only in its own project"
            } else {
                "holds in every project"
            };
            println!("{}: {state}", safe_cli_text(&node.title));
        }
        Command::Sessions { id, limit, json } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            print_sessions(&project, id.as_deref(), limit, json)?;
        }
        Command::Checks { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            checks(
                store,
                &project.id,
                action.unwrap_or(ChecksAction::List { json: false }),
            )?;
        }
        Command::Task { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            match action {
                TaskAction::Start {
                    task,
                    budget,
                    files,
                    done_when,
                    preview,
                    json,
                } => {
                    let opts = cortex_core::task::TaskStartOptions {
                        task,
                        budget_tokens: budget,
                        focus_files: files,
                        done_when,
                        preview,
                    };
                    let report = store.task_start(&project.id, &opts)?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else {
                        println!("{}", report.text);
                    }
                }
                TaskAction::Finish {
                    result,
                    name,
                    checkpoint,
                    command,
                    notes,
                    no_auto_revert,
                    skip_hygiene,
                    memories,
                    capture,
                    json,
                } => {
                    let mut parsed_memories = Vec::with_capacity(memories.len());
                    for (idx, raw) in memories.iter().enumerate() {
                        let mut input: RememberInput =
                            serde_json::from_str(raw).with_context(|| {
                                format!(
                                    "--memory #{} must be a valid RememberInput JSON object",
                                    idx + 1
                                )
                            })?;
                        if capture {
                            input.capture = true;
                        }
                        parsed_memories.push(input);
                    }
                    let opts = cortex_core::task::TaskFinishOptions {
                        name,
                        result,
                        checkpoint_id: checkpoint,
                        command,
                        notes,
                        auto_revert: if no_auto_revert { Some(false) } else { None },
                        memories: parsed_memories,
                        skip_hygiene,
                    };
                    let report = store.task_finish(&project.id, &opts)?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else {
                        println!("{}", report.text);
                    }
                }
            }
        }
        Command::Model { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            run_model(store, &project.id, action)?;
        }
        Command::Lint { json } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let problems = store.lint_memory(&project.id)?;
            if json {
                print_json(&serde_json::to_value(&problems)?)?;
            } else if problems.is_empty() {
                println!("no problems found in the stored memories");
            } else {
                for p in &problems {
                    println!("{}  {}\n  {}: {}", p.id, p.title, p.problem, p.suggestion);
                }
                println!("{} problem(s); nothing was changed", problems.len());
            }
        }
        Command::Workspace { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            match action {
                WorkspaceAction::Tree {
                    path,
                    max_entries,
                    json,
                } => {
                    let opts = cortex_core::workspace::WorkspaceTreeOptions { path, max_entries };
                    let report = store.workspace_tree(&project.id, &opts)?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else {
                        println!("{}", report.text);
                    }
                }
                WorkspaceAction::Grep {
                    pattern,
                    glob,
                    max_matches,
                    max_file_bytes,
                    json,
                } => {
                    let opts = cortex_core::workspace::WorkspaceGrepOptions {
                        pattern,
                        glob,
                        max_matches,
                        max_file_bytes,
                    };
                    let report = store.workspace_grep(&project.id, &opts)?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else {
                        println!("{}", report.text);
                    }
                }
                WorkspaceAction::Apply {
                    ops,
                    yes,
                    token,
                    json,
                } => {
                    let mut parsed = Vec::with_capacity(ops.len());
                    for (idx, raw) in ops.iter().enumerate() {
                        let op: cortex_core::workspace::WorkspaceOp = serde_json::from_str(raw)
                            .with_context(|| {
                                format!("--op #{} must be a valid WorkspaceOp JSON object", idx + 1)
                            })?;
                        parsed.push(op);
                    }
                    if parsed.is_empty() {
                        bail!("workspace apply requires at least one --op");
                    }
                    let report =
                        store.workspace_apply(&project.id, &parsed, !yes, token.as_deref())?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else {
                        println!("{}", report.text);
                    }
                }
            }
        }
        Command::Hygiene { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            match action {
                HygieneAction::Scan {
                    explain,
                    changed,
                    json,
                } => {
                    let report = if changed {
                        store.hygiene_scan_changed(&project.id)?
                    } else {
                        store.hygiene_scan(&project.id)?
                    };
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else if explain {
                        print!("{}", format_report_explained(&report));
                    } else {
                        print!("{}", format_report_compact(&report));
                    }
                    if report.secret_count > 0 {
                        // High-severity findings signal failure for CI/scripts.
                        FOUND_FAILURE.store(true, Ordering::Relaxed);
                    }
                }
                HygieneAction::Clean { yes, json } => {
                    if !yes {
                        bail!(
                            "refusing to delete junk files without --yes; run `cortex hygiene scan` first and review the list"
                        );
                    }
                    let outcome = store.hygiene_clean_junk(&project.id)?;
                    if json {
                        print_json(&serde_json::to_value(&outcome)?)?;
                    } else {
                        println!(
                            "cleaned {} junk file(s); failed {}",
                            outcome.removed_count,
                            outcome.failed.len()
                        );
                        for p in &outcome.removed {
                            println!("  removed {p}");
                        }
                        for f in &outcome.failed {
                            println!("  failed: {f}");
                        }
                    }
                    if !outcome.failed.is_empty() {
                        FOUND_FAILURE.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        Command::Skill { .. } => unreachable!("handled before the store was opened"),
        Command::Settings { action } => match action {
            SettingsAction::List { category, json } => {
                let mut list = store.list_settings()?;
                if let Some(c) = category {
                    list.retain(|s| s.category == c.trim());
                }
                if json {
                    print_json(&serde_json::to_value(&list)?)?;
                } else {
                    for s in &list {
                        println!(
                            "{}={} — {} [{}] (default {})",
                            s.key,
                            serde_json::to_string(&s.value).unwrap_or_default(),
                            s.label,
                            s.category,
                            serde_json::to_string(&s.default).unwrap_or_default()
                        );
                    }
                }
            }
            SettingsAction::Get { key, json } => {
                let def = cortex_core::settings::setting_def(&key)
                    .ok_or_else(|| anyhow::anyhow!("unknown setting '{key}'"))?;
                let value = store.get_setting(&key)?;
                if json {
                    print_json(&json!({
                        "key": def.key, "value": value, "default": def.default_value(),
                        "kind": def.kind.as_str(), "category": def.category,
                        "label": def.label, "description": def.description
                    }))?;
                } else {
                    println!(
                        "{}={} ({}) — {}: {}",
                        def.key,
                        serde_json::to_string(&value).unwrap_or_default(),
                        def.kind.as_str(),
                        def.label,
                        def.description
                    );
                }
            }
            SettingsAction::Set { key, value, json } => {
                let new = store.save_setting(&key, &json!(value))?;
                if json {
                    print_json(&json!({ "key": key, "value": new }))?;
                } else {
                    println!("{key}={}", serde_json::to_string(&new).unwrap_or_default());
                }
            }
            SettingsAction::Reset { key, json } => {
                let new = store.reset_setting(&key)?;
                if json {
                    print_json(&json!({ "key": key, "value": new }))?;
                } else {
                    println!(
                        "{key}={} (default)",
                        serde_json::to_string(&new).unwrap_or_default()
                    );
                }
            }
            SettingsAction::Status { json } => {
                let project = resolve_project(store, cli.project_dir.clone())?;
                if json {
                    let health = store.project_health(&project.id)?;
                    print_json(&serde_json::to_value(&health)?)?;
                } else {
                    println!("{}", store.settings_status_text(&project.id)?);
                }
            }
            SettingsAction::Doctor { json } => {
                let project = resolve_project(store, cli.project_dir.clone())?;
                if json {
                    let health = store.project_health(&project.id)?;
                    print_json(&serde_json::to_value(&health)?)?;
                } else {
                    println!("{}", store.settings_doctor_text(&project.id)?);
                }
            }
        },
        Command::Skills { action } => match action {
            SkillsAction::Scan { verify, json } => {
                let project = resolve_project(store, cli.project_dir.clone())?;
                let root = project.root_path.map(PathBuf::from);
                let rep = store.sync_skills_with_options(root.as_deref(), verify)?;
                if json {
                    print_json(&serde_json::to_value(&rep)?)?;
                } else {
                    println!(
                        "skills synced{}: {} roots, {} files scanned, +{} added, {} updated, {} unchanged, -{} removed, {} skipped ({} ms)",
                        if verify { " (verified)" } else { "" },
                        rep.roots,
                        rep.scanned_files,
                        rep.added,
                        rep.updated,
                        rep.unchanged,
                        rep.removed,
                        rep.skipped,
                        rep.duration_ms
                    );
                }
            }
            SkillsAction::List {
                category,
                query,
                limit,
                json,
            } => {
                let hits = store.search_skills(
                    query.as_deref().unwrap_or(""),
                    category.as_deref(),
                    limit,
                )?;
                if json {
                    print_json(&serde_json::to_value(&hits)?)?;
                } else {
                    print!("{}", cortex_core::skills::format_skill_hits(&hits));
                    if !hits.is_empty() {
                        println!();
                    }
                }
            }
            SkillsAction::Tree { json } => {
                if json {
                    print_json(&serde_json::to_value(store.skill_tree()?)?)?;
                } else {
                    print!("{}", store.skill_tree_text()?);
                }
            }
            SkillsAction::Stats { json } => {
                let stats = store.skill_stats()?;
                if json {
                    print_json(&serde_json::to_value(&stats)?)?;
                } else {
                    println!(
                        "skills: {} total, {} enabled ({} managed/hidden, {} host-visible), {} categories",
                        stats.total,
                        stats.enabled,
                        stats.managed,
                        stats.host_visible,
                        stats.category_count
                    );
                    println!(
                        "catalog ~{} tok (all) / ~{} tok (managed only); bodies ~{} tok",
                        stats.catalog_tokens_all,
                        stats.catalog_tokens_managed,
                        stats.body_tokens_total
                    );
                }
            }
            SkillsAction::Search {
                query,
                category,
                limit,
                json,
            } => {
                let hits = store.search_skills(&query, category.as_deref(), limit)?;
                if json {
                    print_json(&serde_json::to_value(&hits)?)?;
                } else {
                    print!("{}", cortex_core::skills::format_skill_hits(&hits));
                    if !hits.is_empty() {
                        println!();
                    }
                }
            }
            SkillsAction::Route {
                prompt,
                max,
                explain,
                json,
            } => {
                let out = store.route_skills(&prompt, max)?;
                if json {
                    print_json(&serde_json::to_value(&out)?)?;
                } else {
                    if out.hits.is_empty() && out.shortlist.is_empty() {
                        println!("no confident skill match");
                    }
                    if !out.shortlist.is_empty() {
                        let names: Vec<String> = out
                            .shortlist
                            .iter()
                            .map(|h| format!("{} ({:.2})", h.skill.name, h.score))
                            .collect();
                        println!("shortlist: {}", names.join(", "));
                    }
                    for h in &out.hits {
                        println!(
                            "[{}] {} ({:.2}) — {}",
                            h.skill.id,
                            h.skill.name,
                            h.score,
                            cortex_core::util::truncate_words(&h.skill.description, 120)
                        );
                    }
                    if explain {
                        println!("terms: {}", out.terms.join(" "));
                        for c in &out.candidates {
                            println!(
                                "  cand {} {:.2} [{}]",
                                c.skill.name,
                                c.score,
                                c.matched.join(",")
                            );
                        }
                    }
                }
            }
            SkillsAction::SelfTest { json } => {
                let r = store.skill_self_test()?;
                if json {
                    print_json(&serde_json::to_value(&r)?)?;
                } else {
                    println!(
                        "{} skills, {} with prompts of their own",
                        r.skills, r.skills_with_prompts
                    );
                    println!(
                        "meant for the skill: {}/{} named first, {} got another skill; not meant: {}/{} named anyway",
                        r.found, r.prompts, r.misled, r.wrongly_named, r.not_meant
                    );
                    for p in &r.problems {
                        println!("  {p}");
                    }
                    for (a, b) in &r.alike {
                        println!(
                            "  look-alikes: {a} and {b} have nearly the same description; disable one or make them differ"
                        );
                    }
                }
            }
            SkillsAction::Packages {
                allow,
                disallow,
                json,
            } => {
                let project = resolve_project(store, cli.project_dir.clone())?;
                for (names, on) in [(&allow, true), (&disallow, false)] {
                    for name in names {
                        store.allow_package_guides(&project.id, name, on)?;
                    }
                }
                let packages = store.package_guides(&project.id)?;
                if json {
                    print_json(&serde_json::to_value(&packages)?)?;
                } else if packages.is_empty() {
                    println!("no installed npm package of this project carries guides");
                } else {
                    for p in &packages {
                        let state = if p.allowed { "allowed" } else { "not allowed" };
                        println!("{} {} ({state})", p.package, p.version);
                        for g in &p.guides {
                            println!("  {}  {}", safe_cli_text(&g.path), safe_cli_text(&g.title));
                        }
                    }
                    println!(
                        "Read a guide before you allow it: `cortex skills packages --allow <package>`"
                    );
                }
            }
            SkillsAction::RouteEval {
                file,
                verbose,
                json,
            } => {
                let text = std::fs::read_to_string(&file)?;
                let mut cases = Vec::new();
                for (i, line) in text.lines().enumerate() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    let case: cortex_core::skill_route::RouteCase = serde_json::from_str(line)
                        .with_context(|| format!("{}:{}", file.display(), i + 1))?;
                    cases.push(case);
                }
                let rep = store.route_eval(&cases)?;
                if json {
                    print_json(&serde_json::to_value(&rep)?)?;
                } else {
                    let side = |name: &str, s: &cortex_core::skill_route::RouteEvalSide| {
                        println!(
                            "{name:<7} top1 {}/{}  any {}/{}  silent {}  wrong {}  false-fire {}/{}  cards {}",
                            s.top1_correct,
                            rep.positives,
                            s.any_correct,
                            rep.positives,
                            s.silent,
                            s.wrong,
                            s.false_fires,
                            rep.negatives,
                            s.cards_shown
                        );
                    };
                    println!("{} skills, {} cases", rep.skills, cases.len());
                    side("router", &rep.router);
                    side("+short", &rep.with_shortlist);
                    side("pack", &rep.context_pack);
                    println!(
                        "candidate recall@3 {}/{}  avg route {} µs",
                        rep.candidate_recall_at3, rep.positives, rep.avg_route_micros
                    );
                    if verbose {
                        for (t, s) in &rep.sweep {
                            side(&format!("min{t}"), s);
                        }
                        for f in &rep.failures {
                            println!("  miss: {f}");
                        }
                    }
                }
            }
            SkillsAction::Load { id, json } => {
                let (skill, body) = store.load_skill_body(&id)?;
                if json {
                    print_json(&json!({ "skill": skill, "body": body }))?;
                } else {
                    print!("{body}");
                    if !body.ends_with('\n') {
                        println!();
                    }
                }
            }
            SkillsAction::Adopt { scope, yes, json } => {
                if !yes {
                    bail!(
                        "refusing to adopt skills without --yes: this moves skill folders from host directories into Cortex's hidden vault (reversible with `cortex skills restore`)"
                    );
                }
                let rep = store.adopt_skills(&scope)?;
                if json {
                    print_json(&serde_json::to_value(&rep)?)?;
                } else {
                    println!(
                        "adopted {} skill(s), skipped {} (errors: {})",
                        rep.changed,
                        rep.skipped,
                        rep.errors.len()
                    );
                    for line in rep.items.iter().take(20) {
                        println!("  {line}");
                    }
                    for e in rep.errors.iter().take(10) {
                        println!("  ! {e}");
                    }
                }
            }
            SkillsAction::Restore { ids, json } => {
                let sel = if ids.is_empty() {
                    None
                } else {
                    Some(ids.as_slice())
                };
                let rep = store.restore_skills(sel)?;
                if json {
                    print_json(&serde_json::to_value(&rep)?)?;
                } else {
                    println!("restored {} skill(s), skipped {}", rep.changed, rep.skipped);
                    for e in rep.errors.iter().take(10) {
                        println!("  ! {e}");
                    }
                }
            }
            SkillsAction::Category { id, category, json } => {
                let skill = store.set_skill_category(&id, &category)?;
                if json {
                    print_json(&serde_json::to_value(&skill)?)?;
                } else {
                    println!(
                        "{} [{}] → category {}",
                        skill.name, skill.id, skill.category_path
                    );
                }
            }
            SkillsAction::Enable { id, json } => {
                let skill = store.set_skill_enabled(&id, true)?;
                if json {
                    print_json(&serde_json::to_value(&skill)?)?;
                } else {
                    println!("enabled {} [{}]", safe_cli_text(&skill.name), skill.id);
                }
            }
            SkillsAction::Disable { id, json } => {
                let skill = store.set_skill_enabled(&id, false)?;
                if json {
                    print_json(&serde_json::to_value(&skill)?)?;
                } else {
                    println!("disabled {} [{}]", safe_cli_text(&skill.name), skill.id);
                }
            }
        },
        Command::Code { action } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            let pid = &project.id;
            match action {
                CodeAction::Index { json } => {
                    let rep = store.index_code(pid)?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "indexed {} file(s), {} unchanged, {} removed, {} skipped; {} symbols, {} edges ({} ms){}",
                            rep.indexed_files,
                            rep.unchanged_files,
                            rep.removed_files,
                            rep.skipped_files,
                            rep.symbols,
                            rep.edges,
                            rep.duration_ms,
                            if rep.truncated { " [truncated]" } else { "" }
                        );
                        if rep.skipped_files > 0 {
                            println!("skipped: {}", rep.skipped_line());
                        }
                    }
                }
                CodeAction::Stats { json } => {
                    let st = store.code_stats(pid)?;
                    if json {
                        print_json(&serde_json::to_value(&st)?)?;
                    } else {
                        println!(
                            "code index: {} files, {} lines, ~{} tok, {} symbols, {} edges; languages: {}; last indexed: {}",
                            st.files,
                            st.lines,
                            st.tokens,
                            st.symbols,
                            st.edges,
                            if st.languages.is_empty() {
                                "none".into()
                            } else {
                                st.languages.join(", ")
                            },
                            st.last_indexed_at
                                .map(iso_from_ms)
                                .unwrap_or_else(|| "never".into())
                        );
                    }
                }
                CodeAction::Search {
                    query,
                    kind,
                    path,
                    limit,
                    json,
                } => {
                    let found =
                        store.find_code(pid, &query, kind.as_deref(), path.as_deref(), limit)?;
                    if let Some(note) = &found.note {
                        eprintln!("{}", safe_cli_text(note));
                    }
                    let hits = found.hits;
                    if json {
                        print_json(&serde_json::to_value(&hits)?)?;
                    } else if hits.is_empty() {
                        println!("no matching symbols");
                    } else {
                        for h in &hits {
                            println!("{}", format_code_hit_line(h));
                        }
                    }
                }
                CodeAction::Read {
                    id,
                    file,
                    start,
                    end,
                    max_chars,
                    json,
                } => {
                    let block = if let Some(id) = id {
                        store.read_code_symbol(pid, &id)?
                    } else if let Some(file) = file {
                        store.read_code_lines(pid, &file, start, end)?
                    } else {
                        bail!("provide --id or --file for code read");
                    };
                    if json {
                        print_json(&serde_json::to_value(&block)?)?;
                    } else {
                        print!("{}", format_code_block(&block, max_chars));
                    }
                }
                CodeAction::Outline { path, limit, json } => {
                    let out = store.code_outline(pid, path.as_deref(), limit)?;
                    if json {
                        print_json(&json!({ "outline": out }))?;
                    } else {
                        print!("{out}");
                    }
                }
                CodeAction::Reasons { path, save, json } => {
                    let reasons = store.code_reasons(pid, path.as_deref())?;
                    let saved = match save {
                        true => Some(store.propose_code_reasons(pid, &reasons)?),
                        false => None,
                    };
                    if json {
                        print_json(&json!({ "reasons": reasons, "queued": saved }))?;
                    } else {
                        for r in &reasons {
                            println!("{}:{}  {}: {}", r.file_path, r.line, r.tag, r.text);
                        }
                        println!("{} reason(s)", reasons.len());
                        if let Some(n) = saved {
                            println!("{n} new in the review queue (see `cortex review list`)");
                        }
                    }
                }
                CodeAction::Refs { ident, limit, json } => {
                    let out = store.code_references(pid, &ident, limit)?;
                    if json {
                        print_json(&json!({ "references": out }))?;
                    } else {
                        print!("{out}");
                    }
                }
                CodeAction::Edit {
                    id,
                    file,
                    start,
                    end,
                    sha,
                    new_text,
                    text_file,
                    edits_json,
                    json,
                } => {
                    let edits: Vec<CodeEditInput> = if let Some(raw) = edits_json {
                        serde_json::from_str(&raw)
                            .context("invalid --edits-json (expected a JSON array)")?
                    } else {
                        if id.is_some() && sha.is_some() {
                            bail!(
                                "--sha applies to --file range edits; --id symbol edits use the indexed file sha"
                            );
                        }
                        let text = match (new_text, text_file) {
                            (Some(t), None) => t,
                            (None, Some(p)) => std::fs::read_to_string(&p)
                                .with_context(|| format!("cannot read {}", p.display()))?,
                            _ => bail!(
                                "provide exactly one of --new-text or --text-file (or use --edits-json)"
                            ),
                        };
                        vec![CodeEditInput {
                            id,
                            file,
                            start_line: start,
                            end_line: end,
                            sha,
                            new_text: text,
                        }]
                    };
                    let rep = store.edit_code(pid, &edits)?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "edited {} file(s), reindexed={}",
                            rep.edited_files.len(),
                            rep.reindexed
                        );
                        if let Some(cp) = &rep.checkpoint_id {
                            println!("checkpoint: {cp}");
                        }
                        for f in &rep.edited_files {
                            println!("  {} (sha {})", f.path, &f.sha[..8.min(f.sha.len())]);
                        }
                    }
                }
            }
        }
        Command::Savings { limit, reset, json } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            if reset {
                let n = store.reset_savings(&project.id)?;
                if json {
                    print_json(&json!({ "reset": n }))?;
                } else {
                    println!("cleared {n} savings event(s) for {}", project.name);
                }
            } else {
                let s = store.savings_summary(&project.id, limit)?;
                if json {
                    print_json(&serde_json::to_value(&s)?)?;
                } else {
                    println!("Cortex token savings — {} ({})", project.name, project.id);
                    println!("  estimator         : {}", s.token_estimator);
                    let print_bucket = |name: &str, b: &cortex_core::savings::SavingsBucket| {
                        println!(
                            "  {:18}: {} events | baseline ~{} → used ~{} (+overhead ~{}; saved ~{}, net ~{})",
                            name,
                            b.events,
                            b.baseline_tokens,
                            b.used_tokens,
                            b.overhead_tokens,
                            b.saved_tokens,
                            b.net_saved_tokens
                        );
                    };
                    print_bucket("measured-in-process", &s.measured);
                    print_bucket("potential", &s.potential);
                    print_bucket("observed-billed", &s.observed_billed);
                    if !s.by_category.is_empty() {
                        println!("  by category (never summed across buckets):");
                        for c in &s.by_category {
                            println!(
                                "   - {:16} [{}] {} events: ~{} → ~{} (+overhead ~{}; saved ~{}, net ~{})",
                                c.category,
                                c.label,
                                c.events,
                                c.baseline_tokens,
                                c.used_tokens,
                                c.overhead_tokens,
                                c.saved_tokens,
                                c.net_saved_tokens
                            );
                        }
                    }
                    if !s.computed.is_empty() {
                        println!("  computed (current settings; potential):");
                        for c in &s.computed {
                            println!(
                                "   - {:24} [{}] ~{} tok — {}",
                                c.item, c.label, c.saved_tokens, c.detail
                            );
                        }
                    }
                    println!("  note: {}", s.disclaimer);
                }
            }
        }
        Command::Usage {
            opencode_db,
            claude,
            prices,
            json,
            quiet,
        } => {
            // Without a choice, the program that is used here.
            let has_no_choice = claude.is_none() && opencode_db.is_none();
            let has_open_code = default_opencode_db_path().is_some_and(|f| f.is_file());
            let claude = match has_no_choice && !has_open_code {
                true => default_claude_projects_dir().is_dir().then_some(None),
                false => claude,
            };
            let from_claude = claude.is_some();
            let source_path = match (claude, opencode_db) {
                (Some(dir), _) => dir.unwrap_or_else(default_claude_projects_dir),
                (None, Some(p)) => p,
                (None, None) => default_opencode_db_path().ok_or_else(|| {
                    anyhow::anyhow!(
                        "cannot determine OpenCode database path; pass --opencode-db <path>"
                    )
                })?,
            };
            let price_table = match prices {
                Some(p) => PriceTable::from_path(&p)?,
                None => PriceTable::builtin()?,
            };
            let read = if from_claude {
                read_claude_usage
            } else {
                read_opencode_usage
            };
            let report = read(&source_path, cli.project_dir.as_deref(), &price_table)?;
            if json {
                print_json(&serde_json::to_value(&report)?)?;
            } else {
                print_usage_report(&report, &source_path, quiet);
                let month = store.month_budget(&report.days)?;
                let limit = match month.limit_usd {
                    0 => String::new(),
                    limit => format!(" of ${limit}"),
                };
                println!(
                    "  this month: ${:.2}{limit}, at this pace ${:.2} by its end",
                    month.spent_usd, month.expected_usd
                );
                if matches!(month.state(), "near" | "over") {
                    eprintln!(
                        "warning: the monthly limit is {}",
                        match month.state() {
                            "over" => "used up",
                            _ => "nearly used up",
                        }
                    );
                }
            }
        }
        Command::Review { action } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            match action {
                ReviewAction::List {
                    state,
                    kind,
                    limit,
                    json,
                } => {
                    let kind_parsed = match kind.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    {
                        Some(k) => Some(NodeKind::parse(k)?),
                        None => None,
                    };
                    let items =
                        store.review_queue(&project.id, Some(&state), kind_parsed, limit)?;
                    if json {
                        print_json(&serde_json::to_value(&items)?)?;
                    } else if items.is_empty() {
                        println!("no captures in state '{state}'");
                    } else {
                        println!("{} capture(s) [{}]:", items.len(), state);
                        for it in &items {
                            let n = &it.node;
                            println!(
                                "- [{}] {} {}/{} conf={:.2} — {}",
                                it.state,
                                n.id,
                                n.kind.as_str(),
                                n.status,
                                n.confidence.unwrap_or(0.5),
                                safe_cli_text(&n.title)
                            );
                            if !it.reason.is_empty() {
                                println!("  reason: {}", safe_cli_text(&it.reason));
                            }
                            if !it.evidence_kind.is_empty() {
                                println!(
                                    "  evidence: {} — {}",
                                    safe_cli_text(&it.evidence_kind),
                                    safe_cli_text(&it.evidence_ref)
                                );
                            }
                        }
                    }
                }
                ReviewAction::Show { id, json } => {
                    let item = store.review_item(&project.id, &id)?;
                    let events = store.review_events(&project.id, &id)?;
                    if json {
                        print_json(&json!({ "item": item, "events": events }))?;
                    } else {
                        println!(
                            "[{}] {} {}/{} — {}",
                            item.state,
                            item.node.id,
                            item.node.kind.as_str(),
                            item.node.status,
                            safe_cli_text(&item.node.title)
                        );
                        println!("  content: {}", safe_cli_text(&item.node.content));
                        if !item.reason.is_empty() {
                            println!("  reason: {}", safe_cli_text(&item.reason));
                        }
                        if !item.evidence_kind.is_empty() {
                            println!(
                                "  evidence: {} — {}",
                                safe_cli_text(&item.evidence_kind),
                                safe_cli_text(&item.evidence_ref)
                            );
                        }
                        for e in &events {
                            println!(
                                "  event: {} {} {}",
                                iso_from_ms(e.created_at),
                                safe_cli_text(&e.decision),
                                safe_cli_text(&e.reason)
                            );
                        }
                    }
                }
                ReviewAction::Approve {
                    id,
                    reason,
                    evidence,
                    evidence_ref,
                    json,
                } => {
                    let item = store.review_approve(
                        &project.id,
                        &id,
                        &reason,
                        &evidence,
                        &evidence_ref,
                    )?;
                    if json {
                        print_json(&serde_json::to_value(&item)?)?;
                    } else {
                        println!(
                            "approved [{}] {}/{} — {} (evidence {}: {})",
                            item.node.id,
                            item.node.kind.as_str(),
                            item.node.status,
                            safe_cli_text(&item.node.title),
                            safe_cli_text(&item.evidence_kind),
                            safe_cli_text(&item.evidence_ref)
                        );
                    }
                }
                ReviewAction::Reject { id, reason, json } => {
                    let item = store.review_reject(&project.id, &id, &reason)?;
                    if json {
                        print_json(&serde_json::to_value(&item)?)?;
                    } else {
                        println!(
                            "rejected [{}] {}/{} — {} (hidden from recall; node kept as tombstone)",
                            item.node.id,
                            item.node.kind.as_str(),
                            item.node.status,
                            safe_cli_text(&item.node.title)
                        );
                    }
                }
                ReviewAction::Reopen { id, json } => {
                    let item = store.review_reopen(&project.id, &id)?;
                    if json {
                        print_json(&serde_json::to_value(&item)?)?;
                    } else {
                        println!(
                            "waits for review again [{}] {}",
                            item.node.id,
                            safe_cli_text(&item.node.title)
                        );
                    }
                }
            }
        }
        Command::Export { out, project, json } => {
            let project =
                resolve_export_project(store, cli.project_dir.clone(), project.as_deref())?;
            let report = store.export_markdown(&project.id, &out)?;
            if json {
                print_json(&serde_json::to_value(&report)?)?;
            } else {
                println!("{}", report.text);
            }
        }
        Command::Import {
            path,
            yes,
            approved,
            json,
        } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let report = store.import_notes(&project.id, &path, approved, yes)?;
            if json {
                print_json(&serde_json::to_value(&report)?)?;
                return Ok(());
            }
            let known = report.known;
            let word = if yes { "taken in" } else { "would come in" };
            for title in report.new.iter().take(20) {
                println!("- {}", safe_cli_text(title));
            }
            println!("{} {word}, {known} already there", report.new.len());
            for (file, why) in &report.skipped {
                println!("left out: {}: {}", safe_cli_text(file), safe_cli_text(why));
            }
            if !yes && !report.new.is_empty() {
                println!("Nothing was written yet. Run it again with --yes.");
            } else if yes && !approved && !report.new.is_empty() {
                println!("They wait for you: cortex review list");
            }
        }
        Command::Diagnostics { action } => match action {
            DiagnosticsAction::Export {
                out,
                json,
                include_host_usage,
            } => {
                let outcome = cortex_core::diag::write_export(
                    store,
                    env!("CARGO_PKG_VERSION"),
                    out.as_deref(),
                    cortex_core::diag::ExportOptions {
                        include_host_usage,
                        ..Default::default()
                    },
                )?;
                if json {
                    print_json(&serde_json::to_value(&outcome)?)?;
                } else {
                    println!("Diagnostics bundle written: {}", outcome.path);
                    println!(
                        "  bytes: {} · activity rows: {} · errors: {}",
                        outcome.bytes, outcome.counters, outcome.error_events
                    );
                    println!(
                        "  privacy: local file only; no memory content, paths, queries or error messages. Share it manually if you want to help development."
                    );
                }
            }
            DiagnosticsAction::Show { include_host_usage } => {
                let bundle = cortex_core::diag::build_bundle(
                    store,
                    env!("CARGO_PKG_VERSION"),
                    cortex_core::diag::ExportOptions {
                        include_host_usage,
                        ..Default::default()
                    },
                )?;
                println!("{}", serde_json::to_string_pretty(&bundle)?);
            }
        },
        Command::Ext { action } => {
            let ipaths = IntegrationPaths::from_env();
            match action {
                ExtAction::List { json } => {
                    let list = store.list_extensions()?;
                    if json {
                        print_json(&serde_json::to_value(&list)?)?;
                    } else {
                        for e in &list {
                            let safe_name = cortex_core::redact::strip_control_chars(&e.name);
                            let (safe_name, _) =
                                cortex_core::redact::sanitize_untrusted(&safe_name);
                            println!(
                                "[{}] {} · {} · {} · {}",
                                e.id,
                                safe_name,
                                e.status,
                                if e.enabled { "enabled" } else { "disabled" },
                                if e.builtin { "builtin" } else { "custom" }
                            );
                            if !e.description.is_empty() {
                                let safe_desc =
                                    cortex_core::redact::strip_control_chars(&e.description);
                                let (safe_desc, _) =
                                    cortex_core::redact::sanitize_untrusted(&safe_desc);
                                let (safe_desc, _) =
                                    cortex_core::redact::redact_secrets(&safe_desc);
                                println!("  {}", safe_desc);
                            }
                            if let Some(p) = &e.binary_path {
                                println!("  binary: {p}");
                            }
                        }
                    }
                }
                ExtAction::Show { id, json } => {
                    if json {
                        let e = store
                            .get_extension(&id)?
                            .ok_or_else(|| anyhow::anyhow!("extension '{id}'"))?;
                        print_json(&serde_json::to_value(&e)?)?;
                    } else {
                        println!("{}", store.format_extension_detail(&id)?);
                    }
                }
                ExtAction::Plan { id } => {
                    println!("{}", store.extension_install_plan(&id)?);
                }
                ExtAction::Install { id, yes, json } => {
                    if !yes {
                        bail!(
                            "refusing to run installer without --yes. Plan:\n{}",
                            store.extension_install_plan(&id)?
                        );
                    }
                    let rep = store.extension_install(&id)?;
                    print_ext_report(&rep, json)?;
                }
                ExtAction::Integrate { id, json } => {
                    let rep = store.extension_integrate(&ipaths, &id)?;
                    print_ext_report(&rep, json)?;
                }
                ExtAction::Unintegrate { id, json } => {
                    let rep = store.extension_remove_integration(&ipaths, &id)?;
                    print_ext_report(&rep, json)?;
                }
                ExtAction::Add {
                    id,
                    name,
                    description,
                    source_url,
                    entry,
                    json,
                } => {
                    let entry: Value =
                        serde_json::from_str(&entry).context("--entry must be valid JSON")?;
                    let ext = store.add_custom_extension(
                        &id,
                        &name,
                        &description,
                        &source_url,
                        &entry,
                    )?;
                    if json {
                        print_json(&serde_json::to_value(&ext)?)?;
                    } else {
                        println!(
                            "registered extension [{}] {}",
                            ext.id,
                            safe_cli_text(&ext.name)
                        );
                    }
                }
                ExtAction::Remove { id, json } => {
                    let removed = store.remove_custom_extension(&id)?;
                    if json {
                        print_json(&json!({ "removed": removed }))?;
                    } else {
                        println!("removed extension [{id}]");
                    }
                }
                ExtAction::Enable { id, json } => {
                    let ext = store.set_extension_enabled(&id, true)?;
                    if json {
                        print_json(&serde_json::to_value(&ext)?)?;
                    } else {
                        println!("enabled [{}]", ext.id);
                    }
                }
                ExtAction::Disable { id, json } => {
                    let ext = store.set_extension_enabled(&id, false)?;
                    if json {
                        print_json(&serde_json::to_value(&ext)?)?;
                    } else {
                        println!("disabled [{}]", ext.id);
                    }
                }
            }
        }
        Command::Backup { path, json } => {
            let rep = store.backup_to(&path)?;
            if json {
                print_json(&serde_json::to_value(&rep)?)?;
            } else {
                println!("SQLite database backup written: {}", rep.path);
                println!("  bytes           : {}", rep.bytes);
                println!("  integrity_check : ok (schema v{})", rep.schema_version);
                println!(
                    "  contents        : {} nodes, {} packs, {} roll streams, {} decisions, {} savings events",
                    rep.nodes,
                    rep.context_packs,
                    rep.roll_streams,
                    rep.roll_decisions,
                    rep.savings_events
                );
                println!(
                    "  scope           : database only; checkpoint blobs and managed skill files are not included"
                );
                println!(
                    "  inspect         : copy to <new-dir>/cortex.db and run `cortex --data-dir <new-dir> status`"
                );
            }
        }
        Command::Optimize { json } => {
            let rep = store.optimize_storage()?;
            if json {
                print_json(&serde_json::to_value(&rep)?)?;
            } else {
                println!(
                    "storage optimized: {} embedding(s) total, {} requantized to int8; DB {} → {} bytes (saved {})",
                    rep.embeddings_total,
                    rep.embeddings_requantized,
                    rep.db_bytes_before,
                    rep.db_bytes_after,
                    rep.saved_bytes
                );
                if !rep.vacuumed {
                    println!("the database file was not compacted: another process is using it");
                }
                if rep.search_index_rebuilt {
                    println!("search tables did not match the records; they were rebuilt");
                }
            }
        }
        Command::Roll { action } => {
            let project = resolve_memory_project(store, cli.project_dir.clone())?;
            let pid = &project.id;
            let read_side_text =
                |inline: Option<String>, file: Option<PathBuf>| -> AnyResult<Option<String>> {
                    match (inline, file) {
                        (Some(t), None) => Ok(Some(t)),
                        (None, Some(p)) => {
                            let meta = std::fs::metadata(&p)
                                .with_context(|| format!("cannot stat {}", p.display()))?;
                            if meta.len() > 512 * 1024 {
                                bail!("input file too large (max 512 KB)");
                            }
                            Ok(Some(
                                std::fs::read_to_string(&p)
                                    .with_context(|| format!("cannot read {}", p.display()))?,
                            ))
                        }
                        (Some(_), Some(_)) => bail!(
                            "provide either the inline text or --file/--summary-file, not both"
                        ),
                        (None, None) => Ok(None),
                    }
                };
            match action {
                RollAction::Append {
                    stream,
                    text,
                    file,
                    kind,
                    json,
                } => {
                    let text = read_side_text(text, file)?
                        .ok_or_else(|| anyhow::anyhow!("provide --text or --file"))?;
                    let rep = store.roll_append(
                        pid,
                        &stream,
                        &[cortex_core::rolling::RollChunkInput {
                            kind: Some(kind),
                            text,
                        }],
                    )?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "appended {} chunk(s) seq {}-{} to '{}' (redacted {}{}); tail {} chunk(s) ~{} tok{}",
                            rep.appended,
                            rep.first_seq,
                            rep.last_seq,
                            rep.stream,
                            rep.redacted,
                            if rep.flagged > 0 {
                                format!(", flagged {}", rep.flagged)
                            } else {
                                String::new()
                            },
                            rep.tail_chunks,
                            rep.tail_tokens,
                            if rep.compact_recommended {
                                " — compaction recommended"
                            } else {
                                ""
                            }
                        );
                    }
                }
                RollAction::Compact {
                    stream,
                    summary,
                    summary_file,
                    keep_recent,
                    json,
                } => {
                    let summary = read_side_text(summary, summary_file)?;
                    let rep =
                        store.roll_compact(pid, &stream, summary.as_deref(), keep_recent, &[])?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "compacted {} chunk(s) (seq {}-{}) into block #{} [{}]: {} -> {} tok (saved ~{}); blocks={} tail={} chunk(s) ~{} tok",
                            rep.chunks_compacted,
                            rep.covers_from,
                            rep.covers_to,
                            rep.block_seq,
                            rep.mode,
                            rep.source_tokens,
                            rep.summary_tokens,
                            rep.saved_tokens,
                            rep.blocks,
                            rep.tail_chunks,
                            rep.tail_tokens
                        );
                        println!("{}", rep.cache_note);
                        println!("{}", rep.archive_note);
                        if rep.rebase_suggested {
                            println!(
                                "note: rebase suggested (merges blocks once; invalidates cached prefix)"
                            );
                        }
                    }
                }
                RollAction::Decide {
                    stream,
                    key,
                    text,
                    file,
                    supersedes,
                    expected_active,
                    json,
                } => {
                    let text = read_side_text(text, file)?
                        .ok_or_else(|| anyhow::anyhow!("provide --text or --file"))?;
                    let input = cortex_core::rolling::RollDecisionInput {
                        key,
                        text,
                        supersedes,
                        expected_active,
                    };
                    let d = store.roll_decide_with_attribution(
                        pid,
                        &stream,
                        &input,
                        &cortex_core::rolling::RollAttribution::from_channel("cli"),
                    )?;
                    if json {
                        print_json(&serde_json::to_value(&d)?)?;
                    } else {
                        println!(
                            "recorded decision [{}] on stream '{}'{}: {}",
                            d.id,
                            stream,
                            d.key
                                .as_deref()
                                .map(|k| format!(" key={k}"))
                                .unwrap_or_default(),
                            d.text
                        );
                        if !d.supersedes.is_empty() {
                            println!("supersedes {}", d.supersedes.join(", "));
                        }
                    }
                }
                RollAction::Rebase {
                    stream,
                    summary,
                    summary_file,
                    json,
                } => {
                    let summary = read_side_text(summary, summary_file)?;
                    let rep = store.roll_rebase(pid, &stream, summary.as_deref())?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "rebased {} block(s) into block #{} (~{} tok); prefix={} cache_invalidated={}",
                            rep.blocks_merged,
                            rep.block_seq,
                            rep.summary_tokens,
                            &rep.block_hash[..12.min(rep.block_hash.len())],
                            rep.cache_invalidated
                        );
                        println!("{}", rep.note);
                    }
                }
                RollAction::Render {
                    stream,
                    budget,
                    json,
                } => {
                    let rep = store.roll_render_with_budget(pid, &stream, budget)?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        print!("{}", rep.text);
                    }
                }
                RollAction::Status { stream, json } => {
                    let st = store.roll_status(pid, &stream)?;
                    if json {
                        print_json(&serde_json::to_value(&st)?)?;
                    } else {
                        println!(
                            "stream '{}': blocks={} tail={} chunk(s) ~{} tok; compacted ~{} -> ~{} tok (potential saved ~{}, requires host prefix reuse); archived raw chunks={} ~{} tok; decisions={} active/{} superseded; prefix_hash={} rebase_suggested={}",
                            st.stream,
                            st.blocks,
                            st.tail_chunks,
                            st.tail_tokens,
                            st.compacted_source_tokens,
                            st.compacted_tokens,
                            st.saved_tokens,
                            st.archived_chunks,
                            st.archived_tokens,
                            st.active_decisions,
                            st.superseded_decisions,
                            if st.prefix_hash.is_empty() {
                                "-".into()
                            } else {
                                st.prefix_hash[..12].to_string()
                            },
                            st.rebase_suggested
                        );
                    }
                }
                RollAction::List { json } => {
                    let list = store.roll_list(pid)?;
                    if json {
                        print_json(&serde_json::to_value(&list)?)?;
                    } else if list.is_empty() {
                        println!("no rolling context streams");
                    } else {
                        for st in &list {
                            println!(
                                "{}: blocks={} tail={} chunk(s) ~{} tok saved ~{} decisions={}act/{}sup prefix_hash={} rebase_suggested={}",
                                st.stream,
                                st.blocks,
                                st.tail_chunks,
                                st.tail_tokens,
                                st.saved_tokens,
                                st.active_decisions,
                                st.superseded_decisions,
                                if st.prefix_hash.is_empty() {
                                    "-".into()
                                } else {
                                    st.prefix_hash[..12].to_string()
                                },
                                st.rebase_suggested
                            );
                        }
                    }
                }
                RollAction::Expand {
                    stream,
                    block,
                    generation,
                    after_chunk,
                    limit,
                    json,
                } => {
                    let opts = cortex_core::rolling::RollExpandOptions {
                        generation: generation.as_deref(),
                        after_chunk,
                        limit,
                    };
                    let rep = store.roll_expand_with(pid, &stream, block, &opts)?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "archived raw chunks for '{}' block #{} (seq {}-{}, {} chunk(s) ~{} tok): {}",
                            rep.stream,
                            rep.block_seq,
                            rep.covers_from,
                            rep.covers_to,
                            rep.chunks.len(),
                            rep.tokens,
                            rep.note
                        );
                        for c in &rep.chunks {
                            println!("- [seq {} · {} · ~{} tok]", c.seq, c.kind, c.tokens);
                            println!("{}", c.text);
                        }
                        if let (Some(cursor), Some(generation)) =
                            (rep.next_after_chunk, rep.archive_generation.as_deref())
                        {
                            println!(
                                "more archived chunks: pass --block {} --after-chunk {cursor} --generation {generation}",
                                rep.block_seq
                            );
                        }
                    }
                }
                RollAction::Reset { stream, yes, json } => {
                    if !yes {
                        bail!("refusing to reset rolling stream without --yes");
                    }
                    let rep = store.roll_reset(pid, &stream)?;
                    if json {
                        print_json(&serde_json::to_value(&rep)?)?;
                    } else {
                        println!(
                            "reset stream '{}' ({} blocks, {} tail chunks, {} archived chunks removed)",
                            rep.stream,
                            rep.removed_blocks,
                            rep.removed_chunks,
                            rep.removed_archived
                        );
                    }
                }
            }
        }
        Command::Doctor { json } => {
            let project = resolve_project(store, cli.project_dir.clone())?;
            let stats = store.stats(&project.id)?;
            let integrity: String = store
                .conn()
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .unwrap_or_else(|e| format!("error: {e}"));
            // Probe only a file that this invocation created.
            let probe = store.paths().root.join(cortex_core::ids::new_id("probe")?);
            let data_writable = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&probe)
                .is_ok_and(|mut f| {
                    let ok = f.write_all(b"ok").and_then(|_| f.sync_all()).is_ok();
                    drop(f);
                    std::fs::remove_file(&probe).is_ok() && ok
                });
            let root_ok = project
                .root_path
                .as_deref()
                .map(|p| std::path::Path::new(p).is_dir())
                .unwrap_or(false);
            let ipaths = project_paths(&project);
            let infos = integration_infos(&ipaths);
            let integrations: Vec<Value> = infos
                .iter()
                .map(|i| {
                    json!({
                        "target": i.target,
                        "name": i.name,
                        "configured": i.configured,
                        "configPath": i.config_path,
                        "skillInstalled": i.skill_installed,
                    })
                })
                .collect();
            let open_ok = infos
                .iter()
                .find(|i| i.target == "opencode")
                .map(|i| i.configured && i.skill_installed)
                .unwrap_or(false);
            let (hooks_user, hooks_project, hooks_pi) = hook_states(store, &project);
            let health = store.project_health(&project.id)?;
            let encrypted = cortex_core::disk::is_encrypted(&store.paths().root);
            let desktop = desktop_doctor();
            let plugin_status = installed_plugin_status(&ipaths);
            if json {
                print_json(&json!({
                    "ok": integrity == "ok" && data_writable && root_ok,
                    "sqliteIntegrity": integrity,
                    "dataWritable": data_writable,
                    "workspaceExists": root_ok,
                    "diskEncrypted": encrypted,
                    "databaseBytes": stats.db_bytes,
                    "totalNodes": stats.total_nodes,
                    "opencodeConnected": open_ok,
                    "pluginStatus": plugin_status,
                    "dataDir": store.paths().root,
                    "projectRoot": project.root_path,
                    "desktop": desktop,
                    "integrations": integrations,
                    "hooks": {
                        "user": hooks_user != "missing",
                        "project": hooks_project != "missing",
                        "states": { "user": hooks_user, "project": hooks_project, "pi": hooks_pi },
                    },
                    "healthIssues": &health.issues,
                    "issues": &health.issues,
                }))?;
            } else {
                println!("Cortex doctor");
                println!("  sqlite integrity : {integrity}");
                println!(
                    "  data writable    : {data_writable} ({})",
                    store.paths().root.display()
                );
                println!(
                    "  disk encrypted   : {}",
                    match encrypted {
                        Some(true) => "yes",
                        Some(false) => "no; whoever takes this disk can read the memory",
                        None => "cannot be told here",
                    }
                );
                println!("  workspace exists : {root_ok}");
                println!(
                    "  nodes / edges    : {} / {}",
                    stats.total_nodes, stats.total_edges
                );
                println!(
                    "  DB size          : {:.1} KB",
                    stats.db_bytes as f64 / 1024.0
                );
                println!(
                    "  OpenCode linked  : {}",
                    if open_ok {
                        "yes"
                    } else {
                        "not yet (cortex integrate opencode --apply)"
                    }
                );
                println!("  integrations     :");
                for i in &integrations {
                    println!(
                        "   - {}: configured={}, skillInstalled={}, config={}",
                        i["target"].as_str().unwrap_or("-"),
                        i["configured"],
                        i["skillInstalled"],
                        i["configPath"].as_str().unwrap_or("-")
                    );
                }
                println!("  hooks (Claude)   : user={hooks_user}, project={hooks_project}");
                println!("  hooks (Pi)       : {hooks_pi}");
                if cfg!(target_os = "linux") {
                    println!(
                        "  WebKitGTK        : {}",
                        desktop["webkitGtkVersion"]
                            .as_str()
                            .unwrap_or("not detected")
                    );
                    println!(
                        "  bwrap sandbox    : {} ({})",
                        desktop["bwrapAvailable"],
                        desktop["sandboxNote"].as_str().unwrap_or("")
                    );
                } else {
                    println!(
                        "  desktop          : {}",
                        desktop["sandboxNote"].as_str().unwrap_or("")
                    );
                }
                println!(
                    "  plugin           : {} — {} (dir {})",
                    plugin_status.state, plugin_status.detail, plugin_status.plugin_dir
                );
                if health.issues.is_empty() {
                    println!("  health issues    : none");
                } else {
                    println!("  health issues    :");
                    for issue in &health.issues {
                        println!(
                            "   - [{}] {}: {}",
                            issue.severity, issue.code, issue.message
                        );
                    }
                }
            }
        }
        Command::Eval {
            json,
            ab,
            agent_loop,
            trials,
            bootstrap_resamples,
        } => {
            if agent_loop {
                if trials == 0 {
                    bail!("--trials must be >= 1");
                }
                if bootstrap_resamples == 0 {
                    bail!("--bootstrap-resamples must be >= 1");
                }
                let config = cortex_core::eval::AgentLoopConfig {
                    trials,
                    bootstrap_resamples,
                    ..Default::default()
                };
                let report = cortex_core::eval::run_agent_loop_eval(&config)?;
                if json {
                    print_json(&serde_json::to_value(&report)?)?;
                } else {
                    println!("Cortex agent-loop eval (deterministic, local-only)");
                    println!(
                        "  tasks / trials : {} tasks x {} trial(s), allPassed={}",
                        report.tasks, report.trials, report.all_passed
                    );
                    println!("  successRate    : {:.3}", report.success_rate);
                    let reduction = report
                        .tool_call_reduction
                        .map(|r| format!("{:.1}%", r * 100.0))
                        .unwrap_or_else(|| "n/a".into());
                    println!(
                        "  toolCalls      : {} vs legacy {} (reduction {})",
                        report.total_tool_calls, report.legacy_tool_calls, reduction
                    );
                    let paired = &report.paired_diff;
                    let fmt_opt = |v: Option<f64>| {
                        v.map(|x| format!("{x:.2}")).unwrap_or_else(|| "n/a".into())
                    };
                    println!(
                        "  paired diff    : mean {} CI [{}..{}] (clusters {}, resamples {})",
                        fmt_opt(paired.mean),
                        fmt_opt(paired.ci_low),
                        fmt_opt(paired.ci_high),
                        paired.clusters,
                        paired.resamples
                    );
                    println!("  note           : {}", report.note);
                }
                return Ok(());
            }
            if ab {
                let report = cortex_core::eval::run_builtin_retrieval_ab()?;
                if json {
                    print_json(&serde_json::to_value(&report)?)?;
                } else {
                    println!(
                        "Cortex retrieval eval A/B (fixed weights vs RRF k=60, frozen fixtures)"
                    );
                    println!(
                        "  baseline : {}/{} fixtures, Recall@5 {:.3}, MRR {:.3}",
                        report.baseline.passed,
                        report.baseline.queries,
                        report.baseline.recall_at_5,
                        report.baseline.mrr
                    );
                    println!(
                        "  RRF      : {}/{} fixtures, Recall@5 {:.3}, MRR {:.3}",
                        report.rrf.passed,
                        report.rrf.queries,
                        report.rrf.recall_at_5,
                        report.rrf.mrr
                    );
                    println!("  kept     : {}", report.kept);
                    println!("  note     : {}", report.note);
                }
                return Ok(());
            }
            let report = cortex_core::eval::run_builtin_retrieval_eval()?;
            if json {
                print_json(&serde_json::to_value(&report)?)?;
            } else {
                println!(
                    "Cortex deterministic retrieval eval v{} (fixture {}…, throwaway DB)",
                    report.fixture_version,
                    &report.fixture_hash[..12.min(report.fixture_hash.len())]
                );
                println!(
                    "  fixtures    : {} passed, {} failed, {} total (positive {}; all_passed={})",
                    report.passed,
                    report.failed,
                    report.queries,
                    report.positives,
                    report.all_passed
                );
                println!("  Recall@5    : {:.3}", report.recall_at_5);
                println!("  MRR         : {:.3}", report.mrr);
                println!(
                    "  Pack recall : {:.3} (expected node present in budget-900 context pack)",
                    report.pack_recall
                );
                println!("  duration    : {} ms", report.duration_ms);
                let failed: Vec<_> = report.results.iter().filter(|r| !r.passed).collect();
                if !failed.is_empty() {
                    println!("  failed fixtures:");
                    for m in failed.iter().take(14) {
                        println!(
                            "   - [{}] {} rank={:?} (expected {:?}) pack={} (expected {}) :: {}",
                            m.language,
                            m.id,
                            m.rank,
                            m.expected_rank,
                            m.in_pack,
                            m.expected_in_pack,
                            m.reasons.join("; ")
                        );
                    }
                }
            }
        }
        Command::Demo { json } => {
            let project = seed_demo(store)?;
            let stats = store.stats(&project.id)?;
            if json {
                print_json(&json!({ "project": project, "stats": stats }))?;
            } else {
                println!(
                    "Demo project ready: {} [{}] — {} nodes, {} edges, {} checkpoints",
                    project.name,
                    project.id,
                    stats.total_nodes,
                    stats.total_edges,
                    stats.checkpoints
                );
                println!(
                    "Open the desktop GUI and pick \"{}\" in the project switcher.",
                    project.name
                );
                println!(
                    "Workspace folder: {}",
                    project.root_path.as_deref().unwrap_or("-")
                );
            }
        }
    }
    Ok(())
}

fn print_ext_report(
    rep: &cortex_core::extensions::ExtensionActionReport,
    json: bool,
) -> AnyResult<()> {
    if json {
        print_json(&serde_json::to_value(rep)?)?;
    } else {
        println!("{}", rep.message);
        if let Some(b) = &rep.backup_path {
            println!("  backup: {b}");
        }
        if let Some(o) = &rep.output
            && !o.is_empty()
        {
            println!("  output: {o}");
        }
    }
    Ok(())
}

/// Strip ANSI/control/bidi characters from human-readable CLI output.
fn safe_cli_text(s: &str) -> String {
    cortex_core::redact::strip_control_chars(s)
}

fn print_json(v: &Value) -> AnyResult<()> {
    // Whitespace costs an agent tokens; a person reads it in a terminal.
    if std::io::stdout().is_terminal() {
        println!("{}", serde_json::to_string_pretty(v)?);
    } else {
        println!("{v}");
    }
    Ok(())
}

fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn print_usage_report(report: &UsageReport, source_path: &std::path::Path, quiet: bool) {
    // Claude Code writes token counts only, so there is no cost to compare.
    let has_costs = report.source != "claude-code-transcripts";
    let label = if has_costs {
        "observed billed"
    } else {
        "observed tokens, list-price estimate"
    };
    if quiet {
        let t = &report.totals;
        println!("Cortex usage ({label}): {}", source_path.display());
        println!(
            "  tokens: total {} (input {}; output {}; cache read {})",
            group_digits(t.total_tokens),
            group_digits(t.input_tokens),
            group_digits(t.output_tokens),
            group_digits(t.cache_read_tokens)
        );
        println!(
            "  cost: reported ${:.4} | list-price ${:.4}",
            t.reported_cost_usd, t.computed_cost_usd
        );
        println!(
            "  sessions: {} compared, {} matched",
            report.reconciliation.compared_sessions, report.reconciliation.matched_sessions
        );
        return;
    }
    println!(
        "Cortex usage — {label} (read-only: {})",
        source_path.display()
    );
    println!(
        "  source          : {} (surfaces: {}; filter: {})",
        report.source,
        report.surfaces.join(", "),
        report.project_filter.as_deref().unwrap_or("all projects")
    );
    println!(
        "  price table     : v{} as of {} ({} entries)",
        report.price_table.version,
        if report.price_table.as_of.is_empty() {
            "unknown"
        } else {
            &report.price_table.as_of
        },
        report.price_table.entries
    );
    let s = &report.skips;
    println!(
        "  normalized rows : {} assistant messages | skipped: duplicate={} (conflicts={}), missing_tokens={}, invalid_tokens={}, missing_model={}, missing_cost={}, malformed={}",
        group_digits(report.totals.messages),
        s.duplicate_ids,
        s.duplicate_conflicts,
        s.missing_tokens,
        s.invalid_tokens,
        s.missing_model,
        s.missing_cost,
        s.malformed_rows
    );
    let t = &report.totals;
    println!(
        "  tokens          : total {} (input {}; output {}; reasoning {}; cache read {}; cache write {}) | cache hit ratio {:.1}%",
        group_digits(t.total_tokens),
        group_digits(t.input_tokens),
        group_digits(t.output_tokens),
        group_digits(t.reasoning_tokens),
        group_digits(t.cache_read_tokens),
        group_digits(t.cache_write_tokens),
        t.cache_hit_ratio * 100.0
    );
    println!(
        "  reported cost   : ${:.4} on {} message(s) ({} missing cost)",
        t.reported_cost_usd,
        group_digits(t.reported_cost_messages),
        t.missing_cost_messages
    );
    println!(
        "  list-price est  : ${:.4} on {} priced message(s) ({} unpriced)",
        t.computed_cost_usd,
        group_digits(t.priced_messages),
        t.unpriced_messages
    );
    if has_costs {
        let c = &report.cost_reconciliation;
        println!(
            "  cost reconcile  : {} compared | reported ${:.4} vs computed ${:.4} | delta ${:+.4} | {} priced missing cost | {} unpriced with reported cost",
            c.compared_messages,
            c.reported_cost_usd,
            c.computed_cost_usd,
            c.delta_usd,
            c.priced_messages_missing_cost,
            c.unpriced_messages_with_reported_cost
        );
        let r = &report.reconciliation;
        println!(
            "  session reconcile: {} compared, {} matched, {} mismatched, {} without aggregate | delta cost ${:+.4}, tokens {:+.0}",
            r.compared_sessions,
            r.matched_sessions,
            r.mismatched_sessions,
            r.sessions_without_aggregate,
            r.delta.cost_usd,
            r.delta.total_tokens as f64
        );
        for ex in r.examples.iter().take(3) {
            println!(
                "    - [{}] {}: {} msg, delta cost ${:+.4}, tokens {:+.0} (input {:+.0}, cache_write {:+.0})",
                ex.session_id,
                ex.project_dir.as_deref().unwrap_or("(unknown)"),
                ex.normalized_messages,
                ex.delta.cost_usd,
                ex.delta.total_tokens as f64,
                ex.delta.input_tokens as f64,
                ex.delta.cache_write_tokens as f64
            );
        }
        if r.examples_truncated || r.examples.len() > 3 {
            println!(
                "    ... {} mismatched session(s) total; use --json for bounded examples",
                r.mismatched_sessions
            );
        }
    }
    println!(
        "  projects (top {} by total tokens):",
        report.projects.len().min(10)
    );
    for row in report.projects.iter().take(10) {
        println!(
            "   - {}: {} session(s), {} msg, {} tokens, reported ${:.4}, computed ${:.4}",
            row.project_dir,
            row.sessions,
            group_digits(row.totals.messages),
            group_digits(row.totals.total_tokens),
            row.totals.reported_cost_usd,
            row.totals.computed_cost_usd
        );
    }
    if report.projects.len() > 10 {
        println!(
            "   ... {} more project group(s); use --json",
            report.projects.len() - 10
        );
    }
    println!(
        "  models (top {} by total tokens):",
        report.models.len().min(10)
    );
    for row in report.models.iter().take(10) {
        let variants = if row.variants.is_empty() {
            "-".to_string()
        } else {
            row.variants.join(",")
        };
        println!(
            "   - {}/{} [{}]: {} msg, {} tokens, reported ${:.4}, computed ${:.4}",
            row.provider,
            row.model,
            variants,
            group_digits(row.totals.messages),
            group_digits(row.totals.total_tokens),
            row.totals.reported_cost_usd,
            row.totals.computed_cost_usd
        );
    }
    if report.models.len() > 10 {
        println!(
            "   ... {} more model group(s); use --json",
            report.models.len() - 10
        );
    }
    println!("  note            : {}", report.note);
}

fn indent(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    text.lines()
        .map(|l| format!("{pad}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn print_apply(outcome: &ApplyOutcome, json: bool) -> AnyResult<()> {
    if json {
        print_json(&serde_json::to_value(outcome)?)?;
    } else {
        println!("{}", outcome.message);
        println!("  config : {}", outcome.config_path);
        if let Some(b) = &outcome.backup_path {
            println!("  backup : {b}");
        }
        if let Some(s) = &outcome.skill_path {
            println!("  skill  : {s}");
        }
        if let Some(st) = &outcome.self_test {
            if st.ok {
                println!("  self-test: ok ({} tool(s))", st.tools);
            } else {
                println!(
                    "  self-test: FAILED — {}",
                    st.error.as_deref().unwrap_or("unknown error")
                );
            }
        }
        if let Some(plugin) = &outcome.plugin {
            println!("  plugin : {}", plugin.message);
            println!("           {}", plugin.entry_path);
        }
        for line in &outcome.diff_summary {
            println!("  - {line}");
        }
    }
    Ok(())
}

/// A hit names a memory; `cortex evidence <id>` or `--json` has all of it.
fn excerpt(text: &str) -> String {
    cortex_core::util::truncate_words(&sanitize_line(text).0, 200)
}

fn print_hits(store: &Store, project_id: &str, hits: &[SearchHit]) {
    for (i, hit) in hits.iter().enumerate() {
        let n = &hit.node;
        println!(
            "{}. [{}] {}/{} {:.2}: {} — {}",
            i + 1,
            n.id,
            n.kind.as_str(),
            cortex_core::context::display_status_for_node(store, project_id, n),
            hit.score,
            sanitize_line(&n.title).0,
            excerpt(n.summary.as_deref().unwrap_or(&n.content))
        );
        if let Some(fp) = &n.file_path {
            println!("   file: {}", sanitize_line(fp).0);
        }
        if let Some(url) = &n.source_url {
            println!("   source: {}", sanitize_line(url).0);
        }
        if hit.stale == Some(true) {
            println!("   STALE: linked file changed since saved");
        }
    }
}

fn print_undo(out: &cortex_core::undo::UndoOutcome) {
    println!("command: {}", safe_cli_text(&out.command));
    let section = |title: &str, items: &[String]| {
        if !items.is_empty() {
            println!("{title} ({}):", items.len());
            for item in items.iter().take(40) {
                println!("  {}", safe_cli_text(item));
            }
            if items.len() > 40 {
                println!("  ... {} more", items.len() - 40);
            }
        }
    };
    let (restored, removed) = if out.applied {
        ("restored", "removed")
    } else {
        ("would restore", "would remove, created by the command")
    };
    section(restored, &out.restored);
    section(removed, &out.removed);
    section("left alone", &out.conflicts);
    section("was not saved", &out.not_saved);
    if let Some(id) = &out.recovery_checkpoint_id {
        println!("the state before this undo is checkpoint {id}");
    } else if !out.applied && !(out.restored.is_empty() && out.removed.is_empty()) {
        println!("preview: run again with --yes to apply");
    } else {
        println!("nothing to undo");
    }
}

fn print_sessions(project: &Project, id: Option<&str>, limit: usize, json: bool) -> AnyResult<()> {
    use cortex_core::sessions::{Records, StepKind, session_steps, sessions};
    let root = cortex_core::checkpoint::project_root(project)?;
    let from = Records {
        claude: cortex_core::usage::default_claude_projects_dir(),
        open_code: cortex_core::usage::default_opencode_db_path(),
    };
    let minute = |ms: i64| {
        let time = cortex_core::util::iso_from_ms(ms);
        time.chars().take(16).collect::<String>().replace('T', " ")
    };
    let Some(id) = id else {
        let found = sessions(&from, &root, limit)?;
        if json {
            return print_json(&serde_json::to_value(&found)?);
        }
        if found.is_empty() {
            println!("no session of Claude Code or OpenCode began in this folder");
        }
        for one in found {
            println!(
                "{} UTC  {}  {}\n  {}",
                minute(one.at),
                one.program,
                one.id,
                one.title
            );
        }
        return Ok(());
    };
    let steps = session_steps(&from, &root, id)?;
    if json {
        return print_json(&serde_json::to_value(&steps)?);
    }
    for step in steps {
        let what = match step.kind {
            StepKind::Asked => "you",
            StepKind::Said => "agent",
            StepKind::Ran => "ran",
            StepKind::Changed => "changed",
            StepKind::Read => "read",
            StepKind::Used => "used",
            StepKind::Compacted => "conversation shortened",
        };
        let failed = if step.failed { " (failed)" } else { "" };
        println!("{} UTC  {what}{failed}: {}", minute(step.at), step.text);
    }
    Ok(())
}

fn checks(store: &Store, project: &str, action: ChecksAction) -> AnyResult<()> {
    match action {
        ChecksAction::List { json } => {
            let found = store.allowed_checks(project)?;
            if json {
                return print_json(&serde_json::to_value(&found)?);
            }
            if found.is_empty() {
                println!("no check is allowed; add one: cortex checks allow test \"npm test\"");
            }
            for check in found {
                println!("{}: {}", check.name, safe_cli_text(&check.command));
            }
        }
        ChecksAction::Allow { name, command } => {
            // An agent's shell has no terminal; it must not allow its own.
            if !std::io::stdin().is_terminal() {
                anyhow::bail!("a check is allowed by a person at a terminal, or in the window");
            }
            store.allow_check(project, &name, &command)?;
            println!("allowed: agents can run it as \"{}\"", name.trim());
            println!(
                "It runs with your rights, also for an agent that is locked into a sandbox, and uses the project's files, which agents can change."
            );
        }
        ChecksAction::Forbid { name } => {
            if !store.forbid_check(project, &name)? {
                anyhow::bail!("no allowed check has this name");
            }
            println!("no longer allowed");
        }
        ChecksAction::Run {
            name,
            checkpoint,
            json,
        } => {
            let run = store.run_check(project, &name, checkpoint.as_deref(), None)?;
            let result = &run.outcome.verification;
            if json {
                print_json(&serde_json::to_value(&run)?)?;
            } else {
                if !run.output.is_empty() {
                    println!("{}", safe_cli_text(&run.output));
                }
                print_verify(&run.outcome);
                println!("{}", safe_cli_text(result.notes.as_deref().unwrap_or("")));
            }
            if result.result != "pass" {
                FOUND_FAILURE.store(true, Ordering::Relaxed);
            }
        }
    }
    Ok(())
}

fn print_verify(outcome: &VerifyOutcome) {
    let v = &outcome.verification;
    println!(
        "recorded [{}] name=\"{}\" result={}",
        v.id, v.name, v.result
    );
    if let Some(summary) = &v.rollback_summary {
        println!("{summary}");
    } else if v.result == "no_evidence" {
        println!(
            "not a pass: {}",
            safe_cli_text(v.notes.as_deref().unwrap_or_default())
        );
    } else if v.result != "pass" && v.checkpoint_id.is_none() {
        println!(
            "WARNING: no checkpoint was provided, so nothing was rolled back. Revert the failed edits before retrying."
        );
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// A name given twice in a command is only found by building all of them.
    #[test]
    fn every_command_can_be_built() {
        super::Cli::command().debug_assert();
    }
}
