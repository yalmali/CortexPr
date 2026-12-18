//! Deterministic demo workspace so new users (and screenshots/tests) can see a
//! populated brain, context pack, truth ledger, checkpoint and hygiene report
//! without touching any real project.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::json;

use crate::config::restrict_file;
use crate::error::Result;
use crate::model::{Project, RememberInput};
use crate::store::Store;

struct Seeder<'a> {
    store: &'a Store,
    pid: String,
    ids: HashMap<&'static str, String>,
}

impl<'a> Seeder<'a> {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        key: &'static str,
        kind: &str,
        title: &str,
        content: &str,
        status: Option<&str>,
        confidence: Option<f64>,
        source_url: Option<&str>,
        file_path: Option<&str>,
        tags: &[&str],
        evidence: &[&'static str],
        contradicts: &[&'static str],
        meta: Option<serde_json::Value>,
    ) -> Result<String> {
        let evidence_ids: Vec<String> = evidence
            .iter()
            .filter_map(|k| self.ids.get(k).cloned())
            .collect();
        let contradicts_ids: Vec<String> = contradicts
            .iter()
            .filter_map(|k| self.ids.get(k).cloned())
            .collect();
        let outcome = self.store.remember(
            &self.pid,
            RememberInput {
                kind: Some(kind.to_string()),
                title: title.to_string(),
                content: content.to_string(),
                status: status.map(|s| s.to_string()),
                confidence,
                source_url: source_url.map(|s| s.to_string()),
                file_path: file_path.map(|s| s.to_string()),
                tags: tags.iter().map(|s| s.to_string()).collect(),
                evidence_ids,
                contradicts_ids,
                meta,
                ..Default::default()
            },
        )?;
        let id = outcome.node.id.clone();
        self.ids.insert(key, id.clone());
        Ok(id)
    }

    fn link(
        &self,
        from: &'static str,
        to: &'static str,
        relation: &str,
        note: Option<&str>,
    ) -> Result<()> {
        if let (Some(f), Some(t)) = (self.ids.get(from), self.ids.get(to)) {
            self.store.link(&self.pid, f, t, relation, note)?;
        }
        Ok(())
    }
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

pub fn seed_demo(store: &Store) -> Result<Project> {
    let ws = store.paths().root.join("demo-workspace");
    write_file(
        &ws.join("README.md"),
        "# Cortex demo workspace\n\nThis folder is a safe sandbox created for the Cortex demo project.\n",
    )?;
    write_file(
        &ws.join("src/lib.rs"),
        "pub fn estimate_tokens(text: &str) -> usize {\n    (text.chars().count() + 3) / 4\n}\n",
    )?;
    write_file(
        &ws.join("src/main.rs"),
        "fn main() {\n    println!(\"Cortex demo workspace\");\n}\n",
    )?;
    write_file(&ws.join(".gitignore"), ".env\nnode_modules/\ntarget/\n")?;
    let mut project = store.ensure_project_at(&ws)?;
    store.conn.execute(
        "UPDATE projects SET name = 'Cortex Demo' WHERE id = ?1",
        [&project.id],
    )?;
    if store.stats(&project.id)?.total_nodes > 0 {
        return store.require_project(&project.id);
    }
    let _ = restrict_file(&ws.join("README.md"));

    let mut s = Seeder {
        store,
        pid: project.id.clone(),
        ids: HashMap::new(),
    };

    // ---- Sources (evidence base) ----
    s.add(
        "s_wal",
        "source",
        "SQLite WAL documentation",
        "Official SQLite write-ahead logging documentation. WAL mode enables concurrent readers with one writer and requires shared-memory files on a local filesystem.",
        Some("retrieved"),
        Some(0.95),
        Some("https://sqlite.org/wal.html"),
        None,
        &["sqlite", "docs"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "s_fts5",
        "source",
        "SQLite FTS5 documentation",
        "FTS5 full-text search: BM25 ranking, unicode61 tokenizer, external content tables and prefix queries.",
        Some("retrieved"),
        Some(0.95),
        Some("https://sqlite.org/fts5.html"),
        None,
        &["sqlite", "search", "docs"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "s_mcp",
        "source",
        "MCP specification (2025-06-18)",
        "Model Context Protocol stdio transport: JSON-RPC 2.0 messages over stdin/stdout, initialize lifecycle, tools/list schemas and tools/call results.",
        Some("retrieved"),
        Some(0.95),
        Some("https://modelcontextprotocol.io/specification/2025-06-18"),
        None,
        &["mcp", "spec"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "s_opencode",
        "source",
        "OpenCode MCP servers documentation",
        "OpenCode V2 configures local MCP servers under mcp.servers with type=\"local\" and a command array; Code Mode keeps MCP tools in a compact catalog.",
        Some("retrieved"),
        Some(0.9),
        Some("https://opencode.ai/docs/mcp-servers/"),
        None,
        &["opencode", "mcp", "docs"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "s_context",
        "source",
        "Anthropic: effective context engineering for AI agents",
        "Context is a finite resource. Use just-in-time retrieval, compaction, structured notes and subagent isolation to keep the smallest high-signal token set.",
        Some("retrieved"),
        Some(0.9),
        Some("https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents"),
        None,
        &["context", "research"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "s_tauri",
        "source",
        "Tauri 2 security documentation",
        "Tauri capabilities restrict which commands a webview may call. Keep IPC commands narrow, validate inputs and never expose arbitrary shell execution.",
        Some("retrieved"),
        Some(0.9),
        Some("https://v2.tauri.app/security/"),
        None,
        &["tauri", "security", "docs"],
        &[],
        &[],
        None,
    )?;

    // ---- Verified facts ----
    s.add(
        "f_wal",
        "fact",
        "WAL enables concurrent readers with one writer",
        "In WAL mode readers do not block the writer and the writer does not block readers. Set busy_timeout to absorb bursts of concurrent writers. WAL needs shared memory, so keep the database on a local filesystem.",
        Some("verified"),
        Some(0.95),
        Some("https://sqlite.org/wal.html"),
        None,
        &["sqlite", "wal", "architecture"],
        &["s_wal"],
        &[],
        None,
    )?;
    s.add(
        "f_fts",
        "fact",
        "FTS5 BM25 ranks lexical matches",
        "SQLite FTS5 exposes bm25() for ranking and a unicode61 tokenizer with diacritic removal. It is bundled with rusqlite's bundled SQLite, so no extension is required.",
        Some("verified"),
        Some(0.92),
        Some("https://sqlite.org/fts5.html"),
        None,
        &["sqlite", "search"],
        &["s_fts5"],
        &[],
        None,
    )?;
    s.add(
        "f_mcp_stdio",
        "fact",
        "MCP stdio is newline-delimited JSON-RPC 2.0",
        "Each JSON-RPC message is one line on stdin/stdout. Notifications have no id and receive no reply. Logs must go to stderr so stdout stays valid protocol traffic.",
        Some("verified"),
        Some(0.95),
        Some("https://modelcontextprotocol.io/specification/2025-06-18"),
        None,
        &["mcp", "protocol"],
        &["s_mcp"],
        &[],
        None,
    )?;
    s.add(
        "f_opencode_mcp",
        "fact",
        "OpenCode V2 configures local MCP servers in mcp.servers",
        "The V2 entry shape is type:\"local\" plus command:[...], with optional environment, cwd and disabled. A project-level server with the same name replaces the global entry entirely.",
        Some("verified"),
        Some(0.93),
        Some("https://opencode.ai/docs/mcp-servers/"),
        None,
        &["opencode", "mcp"],
        &["s_opencode"],
        &[],
        None,
    )?;
    s.add(
        "f_tauri",
        "fact",
        "Tauri IPC commands are the GUI attack surface",
        "The webview can only call commands allowed by capabilities. Every command must validate inputs, avoid path escapes and never expose arbitrary shell execution or secrets.",
        Some("verified"),
        Some(0.9),
        Some("https://v2.tauri.app/security/"),
        None,
        &["tauri", "security"],
        &["s_tauri"],
        &[],
        None,
    )?;
    s.add(
        "f_context",
        "fact",
        "Small high-signal context beats dumping history",
        "Context engineering guidance favours just-in-time retrieval, compaction and structured scratchpads over loading full conversation history or every available document.",
        Some("verified"),
        Some(0.88),
        Some("https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents"),
        None,
        &["context", "tokens"],
        &["s_context"],
        &[],
        None,
    )?;

    // ---- Claims & hypotheses ----
    s.add(
        "c_wal",
        "claim",
        "WAL readers never block the single writer",
        "Verified against SQLite documentation: readers and writer do not block each other in WAL mode, provided shared memory is available. busy_timeout handles writer-writer contention at commit time.",
        Some("verified"),
        Some(0.95),
        Some("https://sqlite.org/wal.html"),
        None,
        &["sqlite", "wal"],
        &["s_wal", "f_wal"],
        &[],
        None,
    )?;
    s.add(
        "c_pack_saves",
        "claim",
        "Context packs reduce tokens versus dumping all memory",
        "Derived from context-engineering guidance and pack logs: packs include only ranked, budgeted nodes with truncated snippets, while the naive baseline loads every stored title and content. Expected savings grow with memory size.",
        Some("derived"),
        Some(0.72),
        None,
        None,
        &["context", "tokens", "hypothesis"],
        &["s_context", "f_context"],
        &[],
        Some(json!({ "measure": "compare pack tokens_est with naive_tokens_est per task" })),
    )?;
    s.add(
        "c_rollback",
        "claim",
        "Auto-rollback stops compounding failed edits",
        "Hypothesis to validate with A/B runs: restoring the checkpoint and removing files created during a failed attempt prevents the next attempt from building on broken state. The recovery snapshot keeps rollback itself reversible.",
        Some("hypothesis"),
        Some(0.62),
        None,
        None,
        &["safety", "checkpoints"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "c_hash_risk",
        "claim",
        "Hash embeddings may miss paraphrase recall",
        "Signed feature hashing captures lexical overlap and character 4-grams but not deep paraphrase. Hybrid BM25 mitigates this; a small local ONNX/model2vec embedder is a candidate upgrade (graph expansion is still on the roadmap).",
        Some("hypothesis"),
        Some(0.48),
        None,
        None,
        &["embeddings", "search"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "c_hash_ok",
        "claim",
        "Hash embeddings are sufficient for v0.1 recall",
        "Hypothesis: zero-download deterministic embeddings are fast and private, and hybrid lexical scores cover most recall needs for a single developer's project memory. Validate with a labelled retrieval set before switching models.",
        Some("hypothesis"),
        Some(0.45),
        None,
        None,
        &["embeddings", "search"],
        &[],
        &["c_hash_risk"],
        None,
    )?;
    s.add(
        "c_caveman",
        "claim",
        "Long style prompts always save tokens",
        "Refuted: long brevity manuals add input tokens on every request while independent A/B evidence shows only modest output reductions. A ~60-token conciseness rule plus deterministic output trimming is cheaper.",
        Some("refuted"),
        Some(0.82),
        None,
        None,
        &["tokens", "prompting"],
        &[],
        &[],
        None,
    )?;

    // ---- Decisions ----
    s.add(
        "d_sqlite",
        "decision",
        "Use SQLite WAL + content-addressed blobs for the core",
        "Accepted: a single bundled SQLite file gives zero-config local-first storage, FTS5 search and multi-process access from MCP children plus the GUI. Checkpoints store zstd-compressed blobs keyed by BLAKE3 hash; no junk files are written into the user's repo.",
        Some("accepted"),
        Some(0.9),
        None,
        None,
        &["architecture", "sqlite", "safety"],
        &["s_wal"],
        &[],
        None,
    )?;
    s.add(
        "d_tools",
        "decision",
        "Expose seven compact MCP tools instead of dozens",
        "Accepted: context_pack, remember, search, link, checkpoint, verify and hygiene cover the whole workflow. Terse descriptions keep the Code Mode catalog small; the protocol details live in one lazily-loaded skill.",
        Some("accepted"),
        Some(0.88),
        None,
        None,
        &["mcp", "tokens", "design"],
        &["f_mcp_stdio"],
        &[],
        None,
    )?;
    s.add(
        "d_truth",
        "decision",
        "Enforce truth by construction in remember",
        "Accepted: verified or derived requires a source_url or evidence_ids; otherwise the write is rejected with an actionable error. Claims default to hypothesis, facts to unverified, and contradictions are explicit edges.",
        Some("accepted"),
        Some(0.92),
        None,
        None,
        &["truth", "memory", "design"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "d_embed",
        "decision",
        "Start with local hash embeddings, keep a provider seam",
        "Accepted: 384-dimensional signed feature hashing of words and character 4-grams is deterministic, offline and fast enough for brute-force cosine over personal memory graphs. A remote/ONNX provider can implement the same interface later.",
        Some("accepted"),
        Some(0.8),
        None,
        None,
        &["embeddings", "privacy"],
        &["f_fts"],
        &[],
        None,
    )?;
    s.add(
        "d_gui",
        "decision",
        "Build the GUI with Tauri 2 + React + Three.js",
        "Accepted: Tauri keeps the shell small and Rust-native, exposes only narrow validated commands, and lets the webview render a modern 3D brain with instanced neurons, additive synapses and bloom.",
        Some("accepted"),
        Some(0.86),
        None,
        None,
        &["gui", "tauri", "ux"],
        &["f_tauri"],
        &[],
        None,
    )?;
    s.add(
        "d_data_dir",
        "decision",
        "Keep Cortex data outside project folders",
        "Accepted: the database, blobs and skill files live under the OS data/config directory. Projects stay clean, snapshots never pollute git status, and backups are a single directory copy.",
        Some("accepted"),
        Some(0.82),
        None,
        None,
        &["architecture", "privacy"],
        &[],
        &[],
        None,
    )?;

    // ---- Dead ends ----
    s.add(
        "x_llm_pack",
        "dead_end",
        "Do not call an LLM inside context_pack",
        "Tried during design: a summarizer model inside the pack builder duplicates the host model, adds latency and cost, and creates a second source of hallucination. Deterministic ranking with explicit node content is predictable and auditable.",
        Some("confirmed"),
        Some(0.9),
        None,
        None,
        &["context", "cost", "design"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "x_delete",
        "dead_end",
        "Do not delete workspace files without a recovery snapshot",
        "Tried rollback without a pre-rollback snapshot in a prototype: a mistaken target destroyed new work with no undo. Always snapshot current state first; new files removed by rollback remain recoverable from the recovery checkpoint.",
        Some("confirmed"),
        Some(0.93),
        None,
        None,
        &["safety", "checkpoints"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "x_lexical",
        "dead_end",
        "Do not rely on lexical-only search",
        "Pure BM25 missed paraphrased memories and dead ends phrased with different words. Hybrid lexical plus signed-hash cosine fixed recall without an external service; graph expansion in context packs remains a v0.2 idea.",
        Some("confirmed"),
        Some(0.86),
        None,
        None,
        &["search", "embeddings"],
        &["f_fts"],
        &[],
        None,
    )?;
    s.add(
        "x_raw_outputs",
        "dead_end",
        "Do not store raw tool outputs as memory nodes",
        "Confirmed: dumping logs and command output into the graph bloats search, leaks secrets and buries durable facts. Store concise summaries with file paths or source URLs; file state belongs in checkpoints.",
        Some("confirmed"),
        Some(0.88),
        None,
        None,
        &["memory", "tokens"],
        &[],
        &[],
        None,
    )?;

    // ---- Files & symbols ----
    s.add(
        "file_store",
        "file",
        "store.rs — SQLite memory store",
        "Owns schema migration, projects, remember validation, secret redaction, deduplication, FTS5 + vector search and pack logging. Database opens with WAL, busy_timeout 5s, foreign keys ON and prepared statements only.",
        Some("current"),
        Some(0.85),
        None,
        Some("crates/core/src/store.rs"),
        &["code", "sqlite"],
        &[],
        &[],
        Some(json!({ "language": "rust", "lines": "~1100" })),
    )?;
    s.add(
        "file_context",
        "file",
        "context.rs — Context Pack Builder",
        "Ranks project nodes with hybrid lexical + semantic signals, kind and status priors and focus-file boosts, then fills six budgeted sections (facts, decisions, dead ends, files, claims, ideas) with provenance and truth warnings.",
        Some("current"),
        Some(0.85),
        None,
        Some("crates/core/src/context.rs"),
        &["code", "context", "tokens"],
        &[],
        &[],
        Some(json!({ "language": "rust" })),
    )?;
    s.add(
        "file_checkpoint",
        "file",
        "checkpoint.rs — snapshots and rollback",
        "Walks the workspace ignoring VCS/build dirs and symlinks, stores zstd blobs by hash, writes a recovery snapshot before rollback, restores modified/deleted files and removes files created after the checkpoint.",
        Some("current"),
        Some(0.88),
        None,
        Some("crates/core/src/checkpoint.rs"),
        &["code", "safety", "checkpoints"],
        &[],
        &[],
        Some(json!({ "language": "rust" })),
    )?;
    s.add(
        "file_redact",
        "file",
        "redact.rs — secret redaction",
        "Redacts private key blocks, sk-/ghp_/AWS/Slack/Google tokens, bearer tokens and generic credential assignments before persisting memory or printing scan previews; keeps obvious placeholders untouched.",
        Some("current"),
        Some(0.9),
        None,
        Some("crates/core/src/redact.rs"),
        &["code", "security"],
        &[],
        &[],
        Some(json!({ "language": "rust" })),
    )?;
    s.add(
        "file_mcp",
        "file",
        "mcp.rs — seven-tool MCP stdio server",
        "Implements newline-delimited JSON-RPC 2.0 for initialize, ping, tools/list, tools/call, resources and prompts; advertises terse tool schemas and never writes logs to stdout.",
        Some("current"),
        Some(0.86),
        None,
        Some("crates/core/src/mcp.rs"),
        &["code", "mcp"],
        &[],
        &[],
        Some(json!({ "language": "rust" })),
    )?;
    s.add(
        "file_workspace",
        "file",
        "src/lib.rs — demo workspace token helper",
        "Sample source file in the demo workspace. Shown in the brain map so file nodes, checkpoints and hygiene results have a concrete workspace to reference.",
        Some("current"),
        Some(0.8),
        None,
        Some("src/lib.rs"),
        &["demo", "code"],
        &[],
        &[],
        None,
    )?;

    // ---- Ideas ----
    s.add(
        "idea_read_gate",
        "idea",
        "Read-gate plugin for OpenCode",
        "Intercept broad read calls in a plugin: serve a cached file summary plus hashes and line hints unless the file changed, and nudge the agent to call context_pack first. This is the most direct way to prevent redundant reads.",
        Some("exploring"),
        Some(0.65),
        None,
        None,
        &["plugin", "opencode", "context"],
        &[],
        &[],
        Some(json!({ "novelty": 0.76, "impact": 0.9, "feasibility": 0.65, "effort": "M" })),
    )?;
    s.add(
        "idea_packs",
        "idea",
        "Speculative context packs per subagent role",
        "Precompute small role-specific packs (explorer, reviewer, tester) so parallel subagents start with 400–600 token packs instead of exploring the same files independently.",
        Some("proposed"),
        Some(0.5),
        None,
        None,
        &["context", "subagents"],
        &[],
        &[],
        Some(json!({ "novelty": 0.66, "impact": 0.72, "feasibility": 0.58, "effort": "M" })),
    )?;
    s.add(
        "idea_contradiction",
        "idea",
        "Contradiction radar on new claims",
        "When a new claim is stored, automatically surface high-similarity existing claims with opposing status or refuting evidence and suggest a contradiction link for the agent to resolve.",
        Some("proposed"),
        Some(0.55),
        None,
        None,
        &["truth", "memory"],
        &[],
        &[],
        Some(json!({ "novelty": 0.72, "impact": 0.8, "feasibility": 0.76, "effort": "S" })),
    )?;
    s.add(
        "idea_tour",
        "idea",
        "Guided brain-region onboarding tour",
        "An optional 20-second camera tour explaining each brain region and colour, with a skip button, so first-time vibe coders understand the graph without reading documentation.",
        Some("proposed"),
        Some(0.6),
        None,
        None,
        &["gui", "onboarding"],
        &[],
        &[],
        Some(json!({ "novelty": 0.48, "impact": 0.62, "feasibility": 0.9, "effort": "S" })),
    )?;
    s.add(
        "idea_bench",
        "idea",
        "Shareable anonymized pack benchmarks",
        "Export only aggregate token and success metrics from context packs and checkpoint runs so users can compare configurations without sharing code or memory content.",
        Some("parked"),
        Some(0.4),
        None,
        None,
        &["benchmark", "privacy"],
        &[],
        &[],
        Some(json!({ "novelty": 0.8, "impact": 0.58, "feasibility": 0.32, "effort": "L" })),
    )?;

    // ---- Tasks & notes ----
    s.add(
        "task_ab",
        "task",
        "Design A/B test: context packs vs baseline",
        "Pick 8–12 representative tasks from the user's own session log, run each with and without context packs, and compare tokens per successful task, repeated reads, time and quality score.",
        Some("in_progress"),
        Some(0.7),
        None,
        None,
        &["experiment", "tokens"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "task_plugin",
        "task",
        "Prototype OpenCode read-gate plugin",
        "Use V2 plugin hooks to observe read calls and store file summaries; keep the plugin opt-in and fail-open so it never blocks the host agent.",
        Some("open"),
        Some(0.6),
        None,
        None,
        &["plugin", "opencode"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "task_threat",
        "task",
        "Threat-model MCP server and Tauri IPC",
        "Review path traversal, symlink swaps, secret leakage, prompt injection through stored content, dependency supply chain and config merge safety; record findings in docs/SECURITY.md.",
        Some("open"),
        Some(0.65),
        None,
        None,
        &["security"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "note_budget",
        "note",
        "Default pack budget 1200 tokens works for focused tasks",
        "Observation from manual runs: 600–1200 tokens covers a focused bug fix with facts, one or two decisions, dead ends and the relevant file summaries. Reserve 2500–4000 for architecture work across several modules.",
        Some("unverified"),
        Some(0.55),
        None,
        None,
        &["context", "tokens"],
        &[],
        &[],
        None,
    )?;
    s.add(
        "note_skill",
        "note",
        "One lazily-loaded skill keeps prefix overhead tiny",
        "OpenCode lists skills in the system prefix but only loads SKILL.md when invoked. Keeping one cortex skill (~35-token description) and moving details into tool descriptions keeps the always-on cost low.",
        Some("unverified"),
        Some(0.6),
        None,
        None,
        &["opencode", "tokens"],
        &[],
        &[],
        None,
    )?;

    // ---- Explicit semantic relations ----
    s.link(
        "x_llm_pack",
        "d_tools",
        "dead_end_for",
        Some("Pack building stays deterministic"),
    )?;
    s.link(
        "x_delete",
        "d_sqlite",
        "dead_end_for",
        Some("Recovery snapshot is mandatory"),
    )?;
    s.link(
        "x_raw_outputs",
        "d_truth",
        "dead_end_for",
        Some("Store facts, not logs"),
    )?;
    s.link(
        "x_lexical",
        "d_embed",
        "dead_end_for",
        Some("Hybrid retrieval avoids lexical-only trap"),
    )?;
    s.link(
        "c_pack_saves",
        "d_tools",
        "relates_to",
        Some("Pack savings motivate the context_pack tool"),
    )?;
    s.link(
        "c_rollback",
        "file_checkpoint",
        "derived_from",
        Some("Auto-rollback is implemented by verify + checkpoint"),
    )?;
    s.link(
        "c_rollback",
        "task_ab",
        "relates_to",
        Some("Needs A/B evidence"),
    )?;
    s.link(
        "idea_read_gate",
        "task_plugin",
        "part_of",
        Some("First plugin prototype"),
    )?;
    s.link("idea_packs", "task_ab", "relates_to", None)?;
    s.link("idea_contradiction", "d_truth", "relates_to", None)?;
    s.link(
        "idea_bench",
        "c_pack_saves",
        "relates_to",
        Some("Measurement depends on pack metrics"),
    )?;
    s.link("file_store", "d_sqlite", "part_of", None)?;
    s.link("file_context", "d_tools", "part_of", None)?;
    s.link(
        "file_checkpoint",
        "d_sqlite",
        "part_of",
        Some("Content-addressed blobs live beside the DB"),
    )?;
    s.link("file_redact", "d_truth", "part_of", None)?;
    s.link("file_mcp", "d_tools", "part_of", None)?;
    s.link(
        "task_threat",
        "d_gui",
        "relates_to",
        Some("Audit the GUI IPC surface"),
    )?;
    s.link("note_budget", "file_context", "relates_to", None)?;
    s.link("note_skill", "d_tools", "relates_to", None)?;
    s.link(
        "f_context",
        "c_pack_saves",
        "supports",
        Some("Just-in-time context supports pack design"),
    )?;
    s.link("f_mcp_stdio", "d_tools", "supports", None)?;
    s.link("f_wal", "d_sqlite", "supports", None)?;
    s.link("f_wal", "c_wal", "supports", None)?;
    s.link("f_tauri", "d_gui", "supports", None)?;
    s.link("f_context", "d_tools", "supports", None)?;
    s.link(
        "c_hash_risk",
        "d_embed",
        "relates_to",
        Some("Risk that motivates the provider seam"),
    )?;
    s.link(
        "c_hash_ok",
        "d_embed",
        "relates_to",
        Some("Alternative position under evaluation"),
    )?;
    s.link(
        "c_caveman",
        "note_skill",
        "relates_to",
        Some("Terse skill beats long style prompts"),
    )?;
    s.link("d_truth", "d_tools", "relates_to", None)?;
    s.link("d_data_dir", "d_sqlite", "relates_to", None)?;
    s.link("idea_packs", "d_tools", "relates_to", None)?;
    s.link("idea_tour", "d_gui", "relates_to", None)?;
    s.link(
        "idea_read_gate",
        "x_raw_outputs",
        "relates_to",
        Some("Serve summaries, not raw outputs"),
    )?;
    s.link(
        "task_ab",
        "c_pack_saves",
        "relates_to",
        Some("Validate the pack savings claim"),
    )?;
    s.link(
        "task_threat",
        "s_tauri",
        "references",
        Some("Security baseline"),
    )?;
    s.link("task_threat", "d_truth", "relates_to", None)?;
    s.link("note_budget", "c_pack_saves", "relates_to", None)?;
    s.link(
        "file_redact",
        "file_store",
        "part_of",
        Some("Redaction runs inside remember"),
    )?;
    s.link(
        "file_workspace",
        "d_data_dir",
        "relates_to",
        Some("Sample project file"),
    )?;
    s.link("idea_bench", "note_budget", "relates_to", None)?;

    // ---- Demo workspace checkpoint, verification, junk ----
    let cp = store.create_checkpoint(&project.id, Some("demo baseline"), "manual")?;
    store.record_verification(
        &project.id,
        Some(&cp.id),
        "Demo check: unit tests",
        Some("cargo test"),
        "pass",
        Some("Sample verification record to preview the checkpoints view."),
        None,
    )?;
    // A harmless junk file so the Workspace view has something real to find/clean.
    write_file(
        &ws.join("notes.tmp"),
        "temporary scratch notes from a failed attempt\n",
    )?;

    project = store.require_project(&project.id)?;
    Ok(project)
}
