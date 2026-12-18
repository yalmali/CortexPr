# Cortex Architecture

**Status:** v0.1 working prototype (18 Dec 2026) · **License:** MIT · **Core:** Rust 2024 edition (MSRV 1.92) · **GUI:** Tauri 2 + React 19 + Three.js

Cortex is a two-layer local application for vibe coders:

1. **Core layer** — a Rust library + CLI + MCP stdio server + compact agent skill. It owns persistent memory, context packing, the truth ledger, workspace checkpoints/rollback and hygiene. It runs on demand: OpenCode (or any MCP host) launches `cortex mcp` as a local child process, so the core is always available while the agent works.
2. **GUI layer (optional)** — a Tauri 2 desktop app whose Rust backend calls the same `cortex-core` library and SQLite database, and whose React/Three.js frontend visualises the knowledge graph as a brain. There is no daemon, no open port and no cloud dependency.

The design is deliberately "small engine, thin shell": every feature must be useful to an agent with only MCP + a skill, and visualisable in the GUI without duplicating logic.

---

## 1. Design principles

| Principle | Consequence in code |
|---|---|
| **Local-first, zero-config** | One bundled SQLite database (WAL) + content-addressed blob directory under the OS data dir. No server to install, no network calls in core/CLI/GUI. `CORTEX_HOME` overrides the location. |
| **Truth by construction** | `remember` rejects `verified`/`derived` without a `source_url` or existing `evidence_ids`; defaults claims to `hypothesis` and facts to `unverified`; contradictions are explicit edges; context packs label unverified/hypothesis/refuted items. |
| **Budgeted context, not context dumps** | `context_pack` ranks nodes with hybrid lexical + semantic relevance, kind/status priors and focus-file boosts, then fills six weighted sections under a token estimate and records the pack for savings analytics. |
| **Reversible safety** | Checkpoints snapshot files into zstd blobs keyed by BLAKE3. Rollback first snapshots current state (recovery checkpoint), then restores modified/deleted files and removes files created after the checkpoint. `verify` auto-rolls back failed checks. |
| **Terse by default** | Seven MCP tools with short descriptions; one lazily-loaded skill; one short protocol resource. Core knowledge lives in a small database, not in always-on prompts. |
| **Least privilege shell** | Tauri capabilities contain only `core:default`; no shell/fs/http plugins; all state changes go through narrow, validated commands; strict production CSP. |
| **Fail closed on paths, fail open on UX** | Path escapes, symlinks and manifest tampering are refused. Rollback/recovery, config merge backups and idempotent edits avoid destructive surprises. Agent-facing tools return actionable errors instead of crashing. |
| **No junk in user repos** | DB, blobs, checkpoints and skill files live under the data/config dirs. Project folders only ever contain user source files; hygiene cleans only high-confidence junk. |

---

## 2. Workspace crates

```
crates/core/   cortex-core (lib)
crates/cli/    cortex (bin)
crates/gui/    cortex-gui (Tauri Rust backend, bin cortex-desktop)
apps/desktop/  React/TS/Three.js frontend (Vite)
skills/cortex/ SKILL.md bundled protocol
```

### `cortex-core` modules

| Module | Responsibility |
|---|---|
| `config.rs` | Data dir resolution (`CORTEX_HOME` → `XDG_DATA_HOME/cortex` → `APPDATA/cortex` → `~/.local/share/cortex` / macOS Application Support), private dir/file permissions, workspace canonicalisation. |
| `store.rs` | SQLite schema + pragmas (WAL, `synchronous=NORMAL`, foreign keys, `busy_timeout=5s`, `temp_store=MEMORY`), projects, node CRUD, `remember` pipeline (validation → redaction → dedupe → evidence/semantic edges → embedding), hybrid search, stats, pack logging. |
| `embed.rs` | Offline 384-d signed feature hashing over word unigrams + character 4-grams, L2 normalised; cosine similarity; compact f32 BLOB encoding. No model download. |
| `model.rs` | `NodeKind` (10 kinds), kind-specific statuses, confidence defaults, relations, DTOs. |
| `context.rs` | Context Pack Builder: candidate scoring, section classification, budgeted selection, rendering with provenance/truth warnings, analytics recording. |
| `redact.rs` | Secret redaction for stored memory/verification/task text and safe scan previews, plus best-effort neutralisation of instruction-like text in stored data before it is rendered into agent context. |
| `checkpoint.rs` | Git-ignore-aware workspace walking, blob storage (zstd + BLAKE3), snapshot manifests, rollback/recovery, verification records, auto-rollback. |
| `hygiene.rs` | Read-only junk/secret/untracked/sensitive-file scan; safe clean of high-confidence junk. |
| `integrations.rs` | OpenCode JSONC CST merge + backup + skill install, revoke, status/preview for OpenCode/Claude Code/Cursor/Codex. |
| `mcp.rs` | Dependency-free MCP stdio server (JSON-RPC 2.0, newline-delimited, 4 MiB line bound) with 7 tools, 1 resource (`cortex://protocol`), protocol revision allowlist (2025-11-25 default + 2025-06-18/2025-03-26/2024-11-05) and tool-call dispatch. |
| `api.rs` | GUI-facing DTOs and read helpers: `boot`, `graph_data`, deterministic brain positions, `node_detail`, `search_lite`, `overview`. |
| `demo.rs` | Idempotent demo workspace + populated knowledge graph for onboarding/screenshots/tests. |
| `eval.rs` | Built-in bilingual (EN+TR) retrieval golden-set sanity check (`cortex eval`: Recall@5, MRR, pack recall). |
| `ids.rs`, `util.rs`, `error.rs` | Short random ids, token estimation, time helpers, typed errors. |

### CLI (`cortex`)

Clap-based commands: `init`, `integrate` (`--apply`, `--revoke`, `list`), `mcp`, `status`, `remember`, `update`, `forget` (requires `--yes`), `search`, `pack`, `checkpoint {create,list,rollback}`, `verify`, `hygiene {scan,clean --yes}`, `skill {show,export}`, `doctor`, `eval`, `demo`. Global flags `--data-dir` (`CORTEX_HOME`) and `--project-dir` (`CORTEX_PROJECT_DIR`). Logs go to stderr; MCP stdout carries only protocol JSON.

### GUI (`cortex-gui` + `apps/desktop`)

- The Tauri backend opens the same database (`Store::open`) and exposes 24 validated commands (including `update_node`/`delete_node`). All store/file commands are `async` and run on Tauri's blocking thread pool via `spawn_blocking` with an `Arc<Mutex<Store>>`, so large checkpoints, scans or graph loads do not freeze the UI. It has no arbitrary file/shell/network commands.
- The frontend uses Vite + React 19 + TypeScript (strict) + raw Three.js + `lucide-react`. In plain-browser development (`npm run dev`) it lazily imports a mock API; production builds exclude the mock and reject calls outside Tauri, so a misconfigured shell can never show fake data.
- Tauri config: `bundle.active=false` for now; strict production CSP; `core:default` capability only; no Windows console in release.

---

## 3. Data model

SQLite schema (v1, `PRAGMA user_version = 1`):

- **`projects`** — `id` (`p_<12 hex>` derived from canonical path), name, `root_path` (nullable for demo-like projects), timestamps.
- **`nodes`** — `id` (`n_<16 hex>`), project, `kind`, title, content, summary, `status`, `confidence`, `source_url`, `file_path`, `content_hash`, `tags` JSON, `meta` JSON, `importance`, `access_count`, timestamps.
- **`node_fts`** — FTS5 external table `(node_id UNINDEXED, title, content, summary)` with `unicode61 remove_diacritics 2`.
- **`embeddings`** — `node_id`, `model = cortex-hash-v1`, `dim = 384`, vector f32 LE BLOB.
- **`edges`** — unique `(from_id, to_id, relation)` with weight, optional note; explicit relations + semantic `similar_to`.
- **`checkpoints`** / **`checkpoint_files`** — snapshot metadata + manifest `(rel_path, blob_hash, size, mode)`. **`checkpoint_skipped_files`** records files skipped for exceeding the 2 MiB snapshot limit so rollback never treats them as newly created files. Schema version 2 (auto-migration from v1 adds `mode`).
- **`verifications`** — check records linked optionally to a checkpoint, with `auto_reverted` and `rollback_summary`.
- **`context_packs`** / **`pack_items`** — analytics for token estimates, naive baseline, chosen nodes/sections/scores.

### Node kinds and brain regions

| Kind | Default status | Allowed statuses | Brain region | Colour |
|---|---|---|---|---|
| `fact` | `unverified` | verified, unverified, derived, refuted | temporal | `#22d3ee` |
| `decision` | `accepted` | proposed, accepted, superseded | prefrontal | `#8b5cf6` |
| `dead_end` | `confirmed` | confirmed, suspected | limbic | `#f43f5e` |
| `file`, `symbol` | `current` | current, stale, missing | parietal | `#3b82f6` |
| `source` | `retrieved` | retrieved, unreachable, paywalled, suspicious | temporal | `#22d3ee` |
| `claim` | `hypothesis` | verified, derived, hypothesis, refuted | occipital | `#f59e0b` |
| `idea` | `proposed` | proposed, exploring, validated, parked, rejected | frontal | `#f472b6` |
| `task` | `open` | open, in_progress, done, blocked | prefrontal | `#8b5cf6` |
| `note` | `unverified` | unverified, verified, hypothesis | cerebellum | `#10b981` |

**Evidence rule:** any node whose status is `verified` or `derived` must supply a valid `http(s)` `source_url` or at least one existing `evidence_ids` node in the same project whose status is trusted evidence (`verified`, `derived`, `accepted`, `confirmed`, `retrieved`, `current`). Hypotheses, unverified notes and refuted/rejected/stale/suspicious nodes cannot verify another claim. `update_node` applies the same rule (source or incoming `supports` edge from a trusted node) and rejects in-place title/content changes of `verified`/`derived` nodes even if the status is repeated: first downgrade to a non-verified status, edit, then re-verify (or create a new node with fresh evidence). `contradicts_ids` creates directed `contradicts` edges. Limits: title ≤300 chars, content ≤32,000 chars, summary ≤1,000 chars, ≤16 tags (≤40 chars), meta ≤16 KB object, confidence finite 0..1, source URL ≤2,048 chars.

**Dedupe:** `content_hash = BLAKE3(kind + normalised lowercase title + normalised lowercase content)`. A duplicate adds any missing evidence/contradiction edges and returns the existing node instead of duplicating memory. If the caller explicitly supplies a new status (e.g. promoting a hypothesis to `verified` after adding evidence), the lifecycle fields are updated under the same validation rules; a re-save without an explicit status never downgrades a verified node. Insert node + FTS + embedding + all edges happen in a single SQLite transaction.

**Similarity edges:** after insert, cosine similarity to existing embeddings is computed via brute force; top 6 neighbours with cosine ≥ 0.34 get `similar_to` edges (undirected, `from < to` lexicographically). This gives the brain map useful connections without a vector server (graph expansion in context packs is a v0.2 idea, not implemented). At 10k nodes the scan is ~3.8M multiply-adds per insert, acceptable; a switch to an ANN index is a planned seam.

**Project scoping:** every query filters by `project_id`. MCP tools operate on the project auto-registered from the process working directory (`CORTEX_PROJECT_DIR` overrides). IDs are validated against the project before linking/rolling back.

---

## 4. Context Pack Builder

Input: `task` (≤1000 chars), `budget_tokens` (300–8000, default 1200), optional focus files.

1. Load project nodes, FTS candidates (`query_tokens`: Unicode alphanumeric tokens, stopwords removed, deduped, capped at 24; quoted and OR-ed in a safe FTS5 expression), and embeddings.
2. Score every node:
   - `lexical` = FTS rank normalised best→1, worst→0.3.
   - `semantic` = cosine(query embedding, node embedding) clamped ≥0.
   - `score = 0.42·lexical + 0.58·semantic + kind prior + status bonus + file boost + importance·0.025`.
   - Kind priors: dead end +0.12, decision +0.055, claim +0.035, fact +0.03, task +0.02, files/symbols +0.015; confirmed/verified/accepted +0.035; dead ends +0.02 extra.
   - File nodes whose `file_path` matches a focus file, or is mentioned in the task (full path or basename ≥4 chars), get +0.22 / +0.14. File nodes matching focus files are admitted even below the score threshold.
   - Completed/blocked tasks are skipped unless their title matches a query token.
3. Keep candidates with score ≥0.075 (or dead ends with semantic ≥0.10), sort deterministic by score then id, take top 60; up to 8 relevant dead ends beyond the top 60 are carried into the candidate pool so a global cut can never silently drop all dead ends.
4. Classify into six sections with char-capped snippets:
   - Facts & Verified Claims (facts + verified/derived claims) — 24%, 460 chars
   - Decisions — 16%, 320 chars
   - Dead Ends (do not retry without new evidence) — 18%, 260 chars
   - Relevant Files & Symbols (open only needed lines) — 16%, 240 chars
   - Claims & Hypotheses — 13%, 260 chars
   - Ideas, Tasks & Notes (incl. sources) — 13%, 220 chars
5. Budget selection: reserve estimated header/footer tokens; compute content budget; per-section soft caps = weight × content budget. Pass 1 admits items within caps, but always admits the first item of a non-empty section if global budget remains (so safety-critical sections like Dead Ends are not silently dropped). Pass 2 spends leftover budget on the best remaining candidates by score. Header includes budget, item count and omitted low-relevance count.
6. Render each item as `- [id] Title — {warning?}content (status; conf; source; file)`. Warnings: `UNVERIFIED — treat as unproven:`, `HYPOTHESIS — not established:`, `REFUTED — do not rely on:`. Footer rules remind the agent to cite ids, not treat hypotheses as facts, not retry confirmed dead ends and save durable discoveries.
7. Record pack + items (`tokens_est`, `naive_tokens_est` = sum of title+content tokens across all project nodes, items count). Return full structured pack + rendered text for GUI/CLI/MCP.

**Token estimation** is `ceil(chars / 4)`, labelled as an estimate everywhere. It is used only for relative budgeting; exact tokenizer counts are model-specific.

---

## 5. Search

`hybrid_search(project, query, kind?, limit)`:
- FTS5 BM25 over project nodes only (the FTS query joins `nodes` and filters by `project_id` in SQL before `LIMIT 200`), so other projects cannot starve results; lexical score normalised by rank position.
- Query embedding (same hash features) vs all project embeddings; cosine clamped ≥0.
- Score = `0.45·lexical + 0.55·semantic`; candidates with no lexical hit and semantic < 0.12 dropped.
- Sort, limit 1–50. Returns full nodes + scores.

Search is intentionally simple, deterministic and dependency-free. It is evaluated as a hybrid of lexical and vector signals; neural embeddings are a future opt-in provider behind the same interface.

---

## 6. Checkpoints, rollback and verification

### Snapshot
- Requires a project with an existing `root_path` directory.
- Walks the workspace with `ignore::WalkBuilder`: includes hidden files (so `.env` can be restored if not ignored), respects `.gitignore`/`.git/info/exclude` even outside a git repo (`require_git(false)`), does not follow symlinks, and skips excluded directories (`EXCLUDED_DIRS`: `.git`, `.hg`, `.svn`, `node_modules`, `target`, `dist`, `build`, `.next`, `.nuxt`, `.svelte-kit`, `.turbo`, `.parcel-cache`, `.cache`, `.venv`, `venv`, `.tox`, `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.gradle`, `.terraform`, `coverage`).
- Limits: 50,000 files, 2 MiB per file. Larger files and symlinks are skipped; snapshot meta records `skippedLarge` and `truncated`.
- For each file: relative slash path validated (no `..`, no absolute, no NUL, no backslashes), path-chain symlink check, read bytes, BLAKE3 hash, zstd level 3 compress if new, atomic write to `blobs/<hash>.zst` (0600). Manifest rows inserted in a transaction; checkpoint metadata stores counts and meta JSON.

### Rollback
1. Validate target checkpoint belongs to project and load manifest.
2. Create a **recovery snapshot** of current state automatically (`kind = rollback-recovery`).
3. For each manifest entry: validate path, refuse symlink/directory destinations, read/decompress blob (hash format validated; decompress bounded to 64 MiB), skip write if bytes unchanged, otherwise write temp file in destination parent and atomically rename. Warnings recorded up to 10.
4. If `remove_created`: walk current workspace files not in manifest and remove regular files ≤ snapshot size limit only. This step is skipped when the target snapshot was truncated (file-count limit hit) and skips files > 2 MiB (they might have been skipped during snapshot). Removed paths recorded (first 50).
5. Return counts, removed paths, skipped, errors and recovery checkpoint id. Rolling back the recovery checkpoint undoes the rollback.

### Verification
`record_verification(name, result ∈ pass|fail|error, checkpoint_id?, command?, notes?, auto_revert?)`:
- Validates name/result; redacts/limits command (1,000 chars) and notes (4,000 chars); confirms checkpoint belongs to project.
- If result is fail/error, a checkpoint is given and `auto_revert` is true (default): runs rollback with `remove_created=true`; stores `auto_reverted` and a human summary (or failure reason). Failures without a checkpoint are stored with no rollback and the tool warns the agent.
- Stored in `verifications`; surfaced in `verify` output, CLI and GUI.

---

## 7. Hygiene

`hygiene_scan` walks workspace files (same ignore/exclusion rules) read-only:
- **Junk** (`cleanable=true`): `.DS_Store`, `Thumbs.db`, `desktop.ini`, `ehthumbs.db`, `.swp`, `.swo`, `*~`, `.~lock.*`, `~$*`, `.orig`, `.rej`, `.tmp`, `.temp`. (`.bak` intentionally not flagged.)
- **Sensitive filenames** not git-ignored: `.env`, `.env.*`, `id_rsa`, `id_ed25519`, `id_dsa`, `.npmrc`, `.pypirc`, `credentials.json`, `secrets.json`, `*.pem`, `*.key`, `*.p12`, `*.pfx`.
- **Suspected secrets** in non-binary files ≤1 MB (cap 3,000 files): private key headers, AWS access keys, GitHub tokens, `sk-` API keys, Slack tokens, Google API keys, hardcoded credential assignments with ≥20-char quoted values, bearer tokens; skips lines containing obvious placeholders (`example`, `placeholder`, `your_`, `xxxx`); reports redacted preview only; max 5 hits per file.
- **Untracked files** in git repos (via `git status -c core.fsmonitor=false -c core.untrackedCache=false --porcelain=v1 -z --untracked-files=normal`, fixed args, no shell), low severity, cap 100 (sets `truncated` if more). `hygiene_clean_junk` runs `git ls-files -z` to skip git-tracked files.
- Issue cap 200 with `truncated` flag; sorted high→low severity then path.

`hygiene_clean_junk` deletes only files matching cleanable junk patterns, after path-chain symlink checks and regular-file checks; never touches source files, untracked files, secrets or `.env`.

---

## 8. MCP server & skill

- **Transport:** newline-delimited JSON-RPC 2.0 on stdin/stdout with a 4 MiB single-line bound (oversized lines are drained and rejected with `-32600` without terminating the stream). `initialize` echoes only allowlisted protocol revisions (`2025-11-25` default, `2025-06-18`, `2025-03-26`, `2024-11-05`; unknown → default), advertises tools/resources/prompts capabilities, `serverInfo` and a 170-char instruction line. `server/discover` is not implemented and returns `-32601`, which OpenCode 2.5 handles by falling back to `initialize` in the same process (verified live); full 2026-07-28 / `rmcp` support is a v0.2 item. Notifications get no reply. Unknown methods return `-32601`; malformed/oversized input `-32600`/`-32700` id null; unknown tool names `-32602`. Logging goes to stderr only.
- **Tools:** `context_pack`, `remember`, `search`, `link`, `checkpoint`, `verify`, `hygiene` with `additionalProperties:false` schemas, per-field size limits (e.g. each focus file ≤512 chars), validation and `isError` result text (not protocol crashes). Tool annotations mark read-only vs destructive hints. Stored text returned by `search`/`remember` is run through the untrusted-content sanitiser, which neutralises common instruction-like phrases and adds a `⚠` marker.
- **Resource:** `cortex://protocol` returns the bundled skill markdown; `prompts/list` and `resources/templates/list` return empty lists.
- **Skill:** `skills/cortex/SKILL.md` (~3.6 KB, ~35-token description) describes the 5-step protocol, truth rules, checkpoint/verify flow, research and ideation guidance and budgets. OpenCode loads the body only when invoked. `cortex integrate opencode --apply` installs it to `~/.config/opencode/skills/cortex/SKILL.md` and merges the MCP entry via comment-preserving CST edit with backup.

---

## 9. GUI data flow

Tauri commands → `cortex-core` → SQLite (WAL) / workspace. Commands: `bootstrap`, `open_project`, `seed_demo`, `overview`, `graph`, `node_detail`, `search`, `search_hits`, `remember`, `update_node`, `delete_node`, `context_preview`, `context_history`, `checkpoints`, `create_checkpoint`, `rollback_checkpoint`, `verifications`, `hygiene_scan`, `hygiene_clean`, `integrations`, `integration_preview`, `integration_apply`, `integration_revoke`, `skill_text`. All return `Result<T, String>` with short error strings; store/file commands are `async` and run on `spawn_blocking` with an `Arc<Mutex<Store>>` (single SQLite connection, UI thread never blocked).

**Brain layout:** deterministic 3D positions from `kind.region()` anchors + mirrored hemisphere chosen by hash, with a unit-ball offset from `BLAKE3("cortex-pos-v1|kind|id")` scaled by per-region spreads. Regions stay inside a stylised two-hemisphere + cerebellum brain volume; the frontend renders a matching procedural point-cloud silhouette, instanced glowing neurons sized by importance/degree, semantic and explicit edges, bloom post-processing and orbit controls.

The GUI is optional: if only the core is installed, every MCP/CLI capability works. If the GUI is installed, it opens the same DB; SQLite WAL + busy timeout + foreign keys make multi-process access (several MCP children + GUI) safe for small writes.

---

## 10. Security, privacy and performance notes

See [`SECURITY.md`](SECURITY.md) for the threat model and audit findings. Key architectural choices:

- **No network code** in core/CLI/GUI. Dependency graph is small (rusqlite, serde, blake3, chrono, zstd, ignore, walkdir, url, regex, getrandom, jsonc-parser, tracing + clap for CLI; Tauri for GUI).
- **No arbitrary command execution** in core or GUI. Git is invoked only for read-only `git status -c core.fsmonitor=false -c core.untrackedCache=false --porcelain=v1 -z --untracked-files=normal` and `git ls-files -z` with fixed args (untracked list / tracked-file protection for `hygiene clean`) when `.git` exists.
- **Path safety** at every filesystem boundary: canonical workspace root, validated relative manifest paths, chain symlink checks, atomic writes, no symlink following, size/count limits.
- **Secret redaction** before storage (memory fields, task text, verification name/command/notes, checkpoint labels), logging or scan previews — covering PEM blocks, provider tokens (`sk-`, `sk_live_`, `gsk_`, `hf_`, `npm_`, `glpat-`, …), GitHub/AWS/Slack/Google tokens, JWTs, URL-embedded passwords, environment-style secret assignments and generic credential assignments.
- **Config edits** via CST with validation, atomic 0600 write and timestamped backup; existing customised `cortex` entries are never overwritten; symlinked config/skill targets are refused; a lock file prevents concurrent edits; config discovery handles `opencode.json` as well as `opencode.jsonc`, `OPENCODE_CONFIG` and `OPENCODE_CONFIG_DIR`.
- **Tauri hardening**: `core:default` only, strict production CSP (`style-src` currently allows inline style attributes), `dangerouslySetInnerHTML` forbidden, external links `noopener noreferrer`, release build without console, mock API lazily imported only in dev/explicit preview build and excluded from production bundles.
- **Performance**: core operations are milliseconds on small DBs; potential bottlenecks for scale are loading all nodes/content for search/packs, brute-force vector scans, and full workspace walks for snapshots/hygiene. Mitigations (column-projected queries, batch statements, optional ANN, incremental snapshots, async command offloading) are tracked in the roadmap and audit.

---

## 11. Testing

- 20 unit tests in `cortex-core` (embeddings, redaction + PGP/JWT/URL/ENV + prompt-injection neutralisation, bilingual retrieval eval, MCP protocol/tools/bounded stdio line, integrations CST merge/apply/no-clobber, hygiene patterns).
- 27 integration tests in `crates/core/tests/integration.rs` (truth ledger + dedupe promotion + trusted-evidence + verified-edit downgrade/reverify, validation/security/redaction, path-prefix/dotdot checks, data-dir symlink/root/blob/checkpoint subdir refusals, context pack budget/sections + prompt-injection neutralisation, rollback + recovery reversibility, skippedLarge protection including legacy v1 manifests, partial/warnings-only rollback reporting, Unix mode preservation incl. unchanged-content mode restore, blob integrity tamper test, symlink safety, verify auto-rollback, hygiene safety + git `core.fsmonitor`/tracked-junk protections, multi-project FTS scoping, persistence/project scoping, data-dir-inside-workspace exclusion, ISO time).
- 2 API/demo tests (`tests/api_demo.rs`): brain positions, demo seed idempotence, graph/detail/search/context/hygiene/boot.
- **Total: 49 tests** (20 unit + 27 integration + 2 API/demo); A2 Phase 2 snapshot verified 45/45 before the final four integrity regression tests were added.
- CLI + MCP end-to-end smoke checks performed manually (documented in [`MEASUREMENTS.md`](MEASUREMENTS.md)): init, JSONC integrate preview/apply with comment preservation, MCP initialize/tools/list/call flow, checkpoint→verify fail→auto-rollback.
- CI: `cargo fmt --all -- --check`, `cargo clippy -p cortex-core -p cortex-cli --all-targets -- -D warnings`, `cargo test -p cortex-core -p cortex-cli`, frontend `npm run build`, `cargo check -p cortex-gui --features tauri/custom-protocol`, `cargo clippy -p cortex-gui -- -D warnings`, `cargo audit`, `npm audit --audit-level=high`; GitHub Actions pinned by commit SHA; `cargo deny` + fuzzing planned for v0.2.
