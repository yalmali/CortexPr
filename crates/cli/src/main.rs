use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result as AnyResult, bail};
use clap::{Args, Parser, Subcommand};
use cortex_core::checkpoint::VerifyOutcome;
use cortex_core::config::CorePaths;
use cortex_core::demo::seed_demo;
use cortex_core::hygiene::format_report_compact;
use cortex_core::integrations::{
    ApplyOutcome, IntegrationPaths, bundled_skill_md, integration_apply, integration_infos,
    integration_preview, integration_revoke_opencode,
};
use cortex_core::mcp::serve_stdio;
use cortex_core::model::{NodeKind, Project, RememberInput, SearchHit};
use cortex_core::store::Store;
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
    /// Connect OpenCode (auto) or print setup for Claude Code, Cursor, Codex
    Integrate {
        /// opencode | claude-code | cursor | codex | list
        #[arg(default_value = "opencode")]
        target: String,
        /// Write the OpenCode config + skill (creates a backup)
        #[arg(long)]
        apply: bool,
        /// Remove the Cortex MCP entry and skill from OpenCode
        #[arg(long)]
        revoke: bool,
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
    /// Hybrid search over saved knowledge
    Search {
        query: String,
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
    },
    /// Workspace checkpoints: create, list, rollback
    Checkpoint {
        #[command(subcommand)]
        action: CheckpointAction,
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
    /// Run the built-in bilingual retrieval evaluation (Recall@5, MRR, pack recall)
    Eval {
        #[arg(long)]
        json: bool,
    },
    /// Create (or reuse) the safe demo workspace + populated brain for exploring the GUI
    Demo {
        #[arg(long)]
        json: bool,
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
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum HygieneAction {
    Scan {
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

fn main() {
    let cli = Cli::parse();
    init_tracing();
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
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

fn resolve_project(store: &Store, project_dir: Option<PathBuf>) -> AnyResult<Project> {
    let dir = match project_dir {
        Some(d) => d,
        None => std::env::current_dir().context("cannot determine current directory")?,
    };
    store
        .ensure_project_at(&dir)
        .with_context(|| format!("cannot register project at {}", dir.display()))
}

fn run(cli: Cli) -> AnyResult<()> {
    let store = open_store(cli.data_dir.clone())?;
    match cli.command {
        Command::Init { json } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let stats = store.stats(&project.id)?;
            let ipaths = IntegrationPaths::from_env();
            let integrations = integration_infos(&ipaths);
            if json {
                print_json(&json!({
                    "project": project,
                    "stats": stats,
                    "dataDir": store.paths().root,
                    "dbPath": store.paths().db_path,
                    "integrations": integrations,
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
                    "  cortex integrate opencode --apply  # add MCP server + skill (backup created)"
                );
                println!("  cortex status");
            }
        }
        Command::Integrate {
            target,
            apply,
            revoke,
            json,
        } => {
            let ipaths = IntegrationPaths::from_env();
            if target == "list" || target == "status" {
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
                            println!("  apply  : cortex integrate opencode --apply");
                        } else {
                            println!("  setup  :\n{}", indent(&info.snippet, 4));
                        }
                        println!();
                    }
                }
            } else if revoke {
                if target != "opencode" {
                    bail!("--revoke currently supports only opencode");
                }
                let outcome = integration_revoke_opencode(&ipaths)?;
                print_apply(&outcome, json)?;
            } else if apply {
                let outcome = integration_apply(&ipaths, &target)?;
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
                    if preview.target == "opencode" {
                        println!("Apply with: cortex integrate opencode --apply");
                    } else {
                        println!("Setup command/snippet:\n{}", preview.snippet);
                    }
                }
            }
        }
        Command::Mcp => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            serve_stdio(
                store,
                project.id,
                env!("CARGO_PKG_VERSION"),
                stdin.lock(),
                stdout.lock(),
            )?;
        }
        Command::Status { json } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let stats = store.stats(&project.id)?;
            let ipaths = IntegrationPaths::from_env();
            let integrations = integration_infos(&ipaths);
            if json {
                print_json(&json!({
                    "project": project,
                    "stats": stats,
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
            let project = resolve_project(&store, cli.project_dir.clone())?;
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
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let tags_opt = if tags.is_empty() { None } else { Some(tags) };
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
        Command::Forget { id, yes, json } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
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
                println!("deleted [{}] {}", node.id, node.title);
            }
        }
        Command::Search {
            query,
            kind,
            limit,
            json,
        } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let kind = match kind {
                Some(k) => Some(NodeKind::parse(&k)?),
                None => None,
            };
            let hits = store.hybrid_search(&project.id, &query, kind, limit)?;
            if json {
                print_json(&serde_json::to_value(&hits)?)?;
            } else if hits.is_empty() {
                println!("no matches");
            } else {
                print_hits(&hits);
            }
        }
        Command::Pack {
            task,
            budget,
            files,
            json,
        } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let pack = store.build_context_pack(&project.id, &task, budget, &files)?;
            if json {
                print_json(&serde_json::to_value(&pack)?)?;
            } else {
                print!("{}", pack.text);
            }
        }
        Command::Checkpoint { action } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            match action {
                CheckpointAction::Create { label, json } => {
                    let cp = store.create_checkpoint(&project.id, Some(&label), "manual")?;
                    if json {
                        print_json(&serde_json::to_value(&cp)?)?;
                    } else {
                        println!(
                            "checkpoint [{}] created: {} files, {:.1} KB — {}",
                            cp.id,
                            cp.file_count,
                            cp.byte_count as f64 / 1024.0,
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
                    json,
                } => {
                    let outcome =
                        store.rollback_checkpoint(&project.id, &checkpoint_id, !keep_created)?;
                    if json {
                        print_json(&serde_json::to_value(&outcome)?)?;
                    } else {
                        println!(
                            "rolled back to [{}]: restored {}, unchanged {}, removed {} new file(s), skipped {}; recovery [{}]",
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
                }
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
            let project = resolve_project(&store, cli.project_dir.clone())?;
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
                std::process::exit(2);
            }
        }
        Command::Hygiene { action } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            match action {
                HygieneAction::Scan { json } => {
                    let report = store.hygiene_scan(&project.id)?;
                    if json {
                        print_json(&serde_json::to_value(&report)?)?;
                    } else {
                        print!("{}", format_report_compact(&report));
                    }
                    if report.secret_count > 0 {
                        // High-severity findings signal failure for CI/scripts.
                        std::process::exit(2);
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
                        std::process::exit(2);
                    }
                }
            }
        }
        Command::Skill { action } => match action {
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
                std::fs::write(&dest, bundled_skill_md())?;
                println!("skill written to {}", dest.display());
            }
        },
        Command::Doctor { json } => {
            let project = resolve_project(&store, cli.project_dir.clone())?;
            let stats = store.stats(&project.id)?;
            let integrity: String = store
                .conn()
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .unwrap_or_else(|e| format!("error: {e}"));
            let data_writable = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(store.paths().root.join(".write-test"))
                .and_then(|mut f| f.write_all(b""))
                .is_ok();
            let _ = std::fs::remove_file(store.paths().root.join(".write-test"));
            let root_ok = project
                .root_path
                .as_deref()
                .map(|p| std::path::Path::new(p).is_dir())
                .unwrap_or(false);
            let ipaths = IntegrationPaths::from_env();
            let infos = integration_infos(&ipaths);
            let open_ok = infos
                .iter()
                .find(|i| i.target == "opencode")
                .map(|i| i.configured && i.skill_installed)
                .unwrap_or(false);
            if json {
                print_json(&json!({
                    "ok": integrity == "ok" && data_writable && root_ok,
                    "sqliteIntegrity": integrity,
                    "dataWritable": data_writable,
                    "workspaceExists": root_ok,
                    "databaseBytes": stats.db_bytes,
                    "totalNodes": stats.total_nodes,
                    "opencodeConnected": open_ok,
                    "dataDir": store.paths().root,
                    "projectRoot": project.root_path,
                }))?;
            } else {
                println!("Cortex doctor");
                println!("  sqlite integrity : {integrity}");
                println!(
                    "  data writable    : {data_writable} ({})",
                    store.paths().root.display()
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
            }
        }
        Command::Eval { json } => {
            let report = cortex_core::eval::run_builtin_retrieval_eval()?;
            if json {
                print_json(&serde_json::to_value(&report)?)?;
            } else {
                println!("Cortex retrieval eval (built-in EN+TR golden set, throwaway DB)");
                println!("  queries     : {}", report.queries);
                println!("  Recall@5    : {:.3}", report.recall_at_5);
                println!("  MRR         : {:.3}", report.mrr);
                println!(
                    "  Pack recall : {:.3} (expected node present in budget-900 context pack)",
                    report.pack_recall
                );
                println!("  duration    : {} ms", report.duration_ms);
                if !report.misses.is_empty() {
                    println!("  non-top-1 or pack misses:");
                    for m in report.misses.iter().take(10) {
                        println!(
                            "   - [{}] rank={:?} pack={} -> {} :: {}",
                            m.language, m.rank, m.in_pack, m.expected_title, m.query
                        );
                    }
                }
            }
        }
        Command::Demo { json } => {
            let project = seed_demo(&store)?;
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

fn print_json(v: &Value) -> AnyResult<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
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
        for line in &outcome.diff_summary {
            println!("  - {line}");
        }
    }
    Ok(())
}

fn print_hits(hits: &[SearchHit]) {
    for (i, hit) in hits.iter().enumerate() {
        let n = &hit.node;
        println!(
            "{}. [{}] {}/{} {:.2}: {} — {}",
            i + 1,
            n.id,
            n.kind.as_str(),
            n.status,
            hit.score,
            n.title,
            n.summary.clone().unwrap_or_else(|| n.content.clone())
        );
        if let Some(fp) = &n.file_path {
            println!("   file: {fp}");
        }
        if let Some(url) = &n.source_url {
            println!("   source: {url}");
        }
    }
}

fn print_verify(outcome: &VerifyOutcome) {
    let v = &outcome.verification;
    println!(
        "recorded [{}] name=\"{}\" result={}",
        v.id, v.name, v.result
    );
    if let Some(summary) = &v.rollback_summary {
        println!("{summary}");
    } else if v.result != "pass" && v.checkpoint_id.is_none() {
        println!(
            "WARNING: no checkpoint was provided, so nothing was rolled back. Revert the failed edits before retrying."
        );
    }
}
