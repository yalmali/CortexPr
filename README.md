# Cortex — the local-first brain for vibe coders

> **Remember once. Show only what matters. Never build on a failed step.**
>
> Cortex is a local Rust core (MCP server + CLI + skill) and an optional 3D brain-map desktop GUI that plug into OpenCode, Claude Code, Cursor, Codex and any MCP-capable agent — so you can keep code quality, reasoning, research quality and factual accuracy high while aiming to cut wasted tokens, repeated work and cost (savings are local estimates and require A/B validation).

Cortex stores project knowledge in a local SQLite graph with offline embeddings, builds token-budgeted **context packs** for each task, enforces **truth by construction** (a `verified` claim needs evidence), snapshots the workspace with a **checkpoint** before risky edits and **auto-rolls back** failed steps, and keeps an eye on junk files and leaked secrets. No cloud account, no telemetry, no daemon to babysit.

**R16 (22 Dec 2026, working tree, no schema/tool/command change):** **Brain Map Code Atlas usability** — after live feedback that the code nodes collapsed into one bright blob, Code/Both is rebuilt around folder modules, a persistent navigator and a one-hop ego lens (external research note: `../reports/Kod graf görselleştirme pratikleri.md`; design: `docs/superpowers/specs/2026-12-22-code-atlas-usability-design.md`). `codeLayout.ts` partitions files into at most 24 folder groups (`partitionCodeFiles`, splitting folders over 12 files; linked groups drift closer, filtering never moves surviving groups): Code places module neurons in a deterministic 3D cloud inside the brain volume; a module opens its files in a 3D lobe; a file opens an ego lens with users on the left, dependencies on the right, the 28 strongest neighbours shown in `Selected` and every neighbour in `All`, plus linked memories as clickable satellites above the file. Code/module neurons keep soft halos like memory nodes; code links remain solid non-additive lines with no pulses; `Selected` also lights the hovered folder/file's links. The always-visible code navigator lists folders/files with path search, language chips, basename, language · lines · symbols and degree, plus an `Off / Selected / All` link-mode control (default Selected) with counts matching the drawn layer; `/` focuses search and Escape backs out of folder focus. Both keeps memories inside and code modules on a tilted 3D orbit ring, drawing `touches` only while a linked memory is selected (also in `All`; `Off` hides it); selecting a linked memory frames the memory+module pair left of the Inspector. Call links are resolved at read time by name with import/language/package evidence (ambiguous names and common methods stay unlinked). Labels/chips are culled/clamped against the measured navigator/Inspector/dock/header rectangles (including narrow 1024×768 and 800×700 viewports; with the Inspector open at ≤900 px the search box yields the header lane), labels are clickable, and picking uses an 18 px screen-space slop with a depth tie-break. A review-queue race is also fixed: concurrent same-state decisions now serialize on `BEGIN IMMEDIATE` and append exactly one event. Still **67** Tauri commands and no new services or LLM calls.

**R15 (22 Dec 2026, working tree):** **Brain Map code layer + capture reminders** — the Brain Map now shows every indexed source file alongside memories through a persisted **Memory / Code / Both** layer switch (default Both). `graph_data` carries a bounded `code` layer (`files` up to 2,000 with deterministic positions, file-to-file `calls`/`imports` edges aggregated from symbol edges, `symbols`/`lines`/`tokens`/`degree`, explicit `total`/`shown` counts, hard **1.5 MB** combined payload budget (code edges/files first, then memory edges/nodes if needed) with deterministic trimming) with no new Tauri command (still **67**); the `graph` command accepts optional `includeCode=false` so Memory-only views skip code queries. The code layer adds language and path filters (debounced), code list rows, file inspector (symbol outline via existing `code_outline`, callers/dependencies, memories linked by `file_path`, "Open in Code panel"), and memory↔file `touches` bridge edges in Both mode. To make other agents remember to write into Cortex: MCP `initialize` instructions now say to record findings as you work (≤512 chars), the bundled skill says "write as you go", Claude Code's SessionStart brief adds a one-line reminder, the hash-pinned OpenCode plugin (v0.3.4) repeats it in its persistent card, and `cortex integrate <host> --apply` writes an idempotent managed block to the project's `AGENTS.md` and `CLAUDE.md` (backup, 0644 atomic write, symlink/duplicate/dangling-marker refusal, rollback on multi-file failure, removed by `--revoke`; preview shows pending instruction changes, backups and errors accurately). Capture remains ≠ belief (`capture:true` for unverified; secrets redacted). Research: file-level-first code graphs with filters/drill-down (Sourcetrail, obsidian-code-graph, code-context-graph, GitNexus), AGENTS.md + CLAUDE.md standing instructions, MCP server instructions, hooks `additionalContext`, and host skills. See `crates/core/tests/code_graph.rs`, `crates/core/tests/integrations_apply.rs`, `docs/ROADMAP.md` and `docs/INTEGRATIONS.md`.

**Phase 9 (21 Dec 2026, working tree):** **capture ≠ belief** — schema **v13** adds `review_items` + append-only `review_events`. Agent captures (`cortex remember --capture`, MCP `remember` with `capture:true`, or setting `capture.review=true` which forces all MCP writes to pending) are hidden from search, FTS candidates, context packs, graph/overview/session brief, semantic similarity, stats and evidence checks until a human approves them with a reason plus closed-set evidence (`test|commit|file|user` + reference, e.g. the test name). Rejection requires a reason and keeps the node as a tombstone (history preserved, hidden from recall); rejected captures can be re-approved. Agents cannot approve via MCP; review surfaces are CLI `cortex review list|show|approve|reject` and a **Capture review queue** panel in GUI Truth Ledger. Dedupe keeps existing review state; normal/human writes remain approved. Tauri command count is now **67**. No LLM in core, no network, no new crate.

**Phase 8 (21 Dec 2026, working tree):** local, **content-free** product diagnostics for a zero-telemetry product — schema **v12** adds aggregate daily counters (`diag_counters`) + meta (`diag_meta`) covering MCP tools/initialize, CLI commands, GUI commands and Claude Code hooks (outcome, categorical error kind, latency buckets), all-project savings totals in the three honest buckets, optional aggregate host-usage totals, data-profile counts, bool/int feature flags and a random local `installId`. Nothing sends data automatically; Settings → General has a one-click **Export diagnostics file** button that writes a local JSON bundle (mode 0600) to `~/Downloads` (fallback `<data>/exports/`), and the CLI offers `cortex diagnostics export [--out <dir|file>] [--json]` / `cortex diagnostics show`. No memory content, queries, prompts, file paths, project names, error messages or hardware/account identifiers are stored or exported; 90-day retention; recording is best-effort. Tauri command count is now 64. See `CHANGELOG.md`, `docs/ARCHITECTURE.md` §8, `docs/SECURITY.md` §7 and `docs/ROADMAP.md`.

**Phase 7 (20 Dec 2026, working tree):** adoptions from the Cortex ecosystem review — schema **v9** adds local reference provenance (`provenance.grade` `resolved` / `unverifiable` + `deadRefs`, checked against the project root at write/update time), workspace file fingerprints (search and context packs mark `STALE` when a linked file changed after the node was saved; a pure touch with identical bytes stays fresh via the content-hash fallback), and bitemporal `validFrom` / `validTo` windows (superseded, refuted, rejected and missing nodes leave active retrieval while staying queryable by id). Memories tagged `secret` are excluded from auto-built context packs (explicit search still finds them for local callers); a pack with no matching memory carries `abstainReason: "nothing_known"` (`"budget_exhausted"` when candidates existed but none fit the budget). Windows build and hardening: non-Unix skill cache imports `UNIX_EPOCH`, embedded OpenCode plugin hashing/install/doctor normalise CRLF to LF (`.gitattributes` pins plugin files to LF), helper processes run hidden in a kill-on-close Windows Job Object (process-tree timeout), hygiene reads compare handle identity, UTF-16 verbatim-prefix normalisation covers non-UTF-8 paths, and Windows CI runs core+CLI/plugin tests; `windows-sys` is promoted from an existing transitive crate to a direct Windows-only dependency (no new crates). No MCP tool-schema or Tauri-command change, zero egress. See `CHANGELOG.md`, `docs/ARCHITECTURE.md` §6 and `docs/INTEGRATIONS.md` Windows support.

**Phase 6 P2 (20 Dec 2026, trigger-gated):** `cortex usage` implements `usage.v2` — read-only OpenCode SQLite import across both `session_message` (v2) and legacy `message` surfaces with id dedupe/conflict counts, token/cost/cache normalization, embedded local price table (`prices-v1.json`, override with `--prices`), cost reconciliation and session-aggregate reconciliation; 38-row fixture (`usage-v1.json`) plus 3 core tests and 1 CLI test; live snapshot (18.7k rows, 339 MB) read in 0.46 s with host DB untouched. Frozen-eval retrieval gap closed by the semantic noise floor (cosine ≥0.25) + relative BM25 floor (with tiny-corpus IDF guard) and focus-suffix audit follow-up — same fixture hash now **14/14** (`retrieval_precision.rs` 4 tests; RRF still 14/14 and not promoted). Other P2 items remain gated with no trigger (truth model: live DB 0 duplicate active roll keys / 0 contradict edges; CHDP-1: no corruption; MCP 2026-07-28: host auto-probe falls back to legacy 2025-11-25). 167 tests. See [`STATUS.md`](STATUS.md) and `docs/ARCHITECTURE.md` §5.

**Phase 6 P1 (19–20 Dec 2026, done; 159 tests at P1 end):** schema v7 roll attribution (`actor/session/task` from channel/env) + `expected_active` CAS with structured `RollConflict` (8-writer test: 1 winner/7 conflicts); per-session MCP catalog snapshot + deterministic hash; hash-pinned fail-open OpenCode V2 plugin (`--apply --plugin`, read-only local DB, keyed active-decisions/checkpoint card surviving compaction, failing-check hint with valid checkpoint id, no network/shell); schema v8 contentless FTS5 + stable `nodes.seq` (10k nodes: DB −26.87%, search p95 22.1→14.9 ms); frozen deterministic eval v1 (14 exact fixtures; original baseline 5/14 exposed semantic-noise/weak-BM25 leakage, post-P1 precision gates now 14/14 with the same fixture hash and Recall@5/MRR 1.0) and `eval --ab`; RRF behind off-by-default flag rejected by frozen A/B (5/14 vs 0/14; post-fix both 14/14, still not promoted); desktop release gate (AppManifest 67-command allowlist, `freezePrototype`, separate dev CSP, `cortex doctor` WebKitGTK/bwrap report, zero-egress static checks); CI `--locked` + cargo-deny + zizmor + golden DB fixtures + proptest. See [`STATUS.md`](STATUS.md) and [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

**Phase 6 P0 (19 Dec 2026, done):** safety/truth fixes — repo git-hook suppression + fail-closed `hygiene clean` + scan-only MCP hygiene + installer env hardening; docs-truth gate; project-scoped OpenCode onboarding (absolute binary, `--project-dir`, self-test); honest three-bucket savings ledger (selected-item baseline, overhead, potential vs measured, legacy recompute; live-copy baseline 274,959 → measured 93,059); data-only context packs with active rolling decisions and `sourced` vs `verified`; `skills.suggest=false` + margin gate (max 2); precision secret reporter (own repo 0 findings / 51 suppressed, 30/30 corpus recall, release p95 65.6 ms); Turkish `ı/İ` FTS folding; `cortex backup` (`VACUUM INTO` + integrity check). 137 tests, fmt/clippy clean. See [`STATUS.md`](STATUS.md) and [`docs/PHASE6-PLAN.md`](docs/PHASE6-PLAN.md).

**Phase 5 working tree (19 Dec 2026):** adds an **Active Decisions register** to rolling context — decisions are recorded with a topic key or explicit `supersedes` ids, superseded decisions stay only as history, and the renderer appends an authoritative register between the immutable blocks and tail without rewriting old block bytes (schema v6, MCP `roll decide`/`compact decisions[]`, CLI `cortex roll decide`, GUI form, 109 tests). The Brain Map now keeps **multiple project graphs open as persistent tabs** (`cortex.openGraphs`), each backed by its own project-scoped graph; project isolation is covered by a backend test. The Phase 5 design and implementation plan are in [`docs/superpowers/`](docs/superpowers/).

**Phase 4 (previous round, commit `6b9c02a`, 19 Dec 2026):** added **rolling context** — append-only streams where `roll compact` compresses only the new uncompacted tail into an immutable block while earlier blocks stay byte-identical as a cacheable prefix (explicit rebase merges the chain and invalidates the prefix once). Raw chunks are sanitized/escaped, wrapped in a per-stream nonce envelope, kept in a bounded local archive (`roll expand`), and the block hash chain is verified on render. Also: performance and security hardening round after three independent audits (incremental skill sync with ctime/inode + load-time hash verification, raw-blob vector scoring, auto-refresh throttling, rolling aggregates, cheap prewarm, lazy-loaded BrainMap: initial JS ~1.10 MB → 495 kB), 13 adversarial security tests + `scripts/security-check.sh`, and schema v5. See [`STATUS.md`](STATUS.md), [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and [`docs/MEASUREMENTS.md`](docs/MEASUREMENTS.md).

**Phase 3 working tree (19 Dec 2026, unreleased):** Cortex is also an **orchestrator brain** — it indexes installed skills into nested categories with a hidden vault and compact suggestions, indexes source code into a symbol/block graph for low-token reads and hash-guarded edits, records every token-saving operation against a documented baseline, hides disabled feature tools from MCP, compacts its own storage (int8 embeddings), and adds an Extension Hub with a guided, user-confirmed, checksum-verified **DeskDive** install and one-click OpenCode entry integration. See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#phase-3--orchestrator-brain-working-tree-19-dec-2026), [`docs/MEASUREMENTS.md`](docs/MEASUREMENTS.md), and [`STATUS.md`](STATUS.md).

<p align="center">
  <em>Core only: <code>cortex</code> CLI + <code>cortex mcp</code> + the compact <code>cortex</code> skill — works with OpenCode today.<br/>
  Optional GUI: a Tauri 2 desktop app that reads the same local core and renders a living brain map, context lab, truth ledger, checkpoints and hygiene.</em>
</p>

---

## Screenshots (demo data)

| Overview | Brain Map |
|---|---|
| ![Overview](docs/screenshots/overview.png) | ![Brain Map](docs/screenshots/brain-map.png) |
| **Context Lab** | **Truth Ledger** |
| ![Context Lab](docs/screenshots/context-lab.png) | ![Truth Ledger](docs/screenshots/truth-ledger.png) |

| **Settings → Features** | **Settings → Skills** |
| ![Features](docs/screenshots/p3-settings-features.png) | ![Skills](docs/screenshots/p3-settings-skills.png) |
| **Settings → Code Brain** | **Settings → Extensions** |
| ![Code Brain](docs/screenshots/p3-settings-code.png) | ![Extensions](docs/screenshots/p3-ext-integrated.png) |
| **Settings → Rolling Context** | **Overview savings** |
| ![Rolling Context](docs/screenshots/p3-settings-rolling.png) | ![Savings](docs/screenshots/p3-overview-savings.png) |

*Captured from the desktop frontend's browser-development mode with the built-in demo workspace (mock bridge); the same views call the local Rust core inside Tauri. Phase 3 saves the new Settings tabs, Overview Token savings card and extension screenshots as `p3-*.png`.*

---

## Why Cortex?

AI coding agents forget what they learned yesterday, re-read the same files, confidently assert unverified things, pile fixes on top of broken attempts and leave junk behind. Existing skills often try to fix one symptom with a long prompt that costs tokens on every request. Cortex takes the opposite approach: **a small local engine + up to fourteen terse tools (disabled modules are hidden) + one lazily-loaded skill**.

| Problem | What Cortex does |
|---|---|
| Repeats work, forgets decisions and dead ends | Persistent local knowledge graph (`fact`, `decision`, `dead_end`, `file`, `source`, `claim`, `idea`, `task`, `note`) with hybrid FTS5 + offline vector search and explicit edges (`supports`, `contradicts`, `derived_from`, `supersedes`, `dead_end_for`, …). |
| Repeated text in agent calls | Packs use compact rows in every language. MCP omits the task echo and duplicate title prefixes. Structured packs keep the original metadata. Consecutive code search results from one file revision share the path and hash. |
| Sends everything to the model "just in case" | `context_pack` builds a budgeted, provenance-tagged data-only pack for the current task: facts & verified claims (URL-only evidence is labelled `sourced`; `verified` needs a trusted evidence link), decisions, active rolling decisions (superseded ones are never shown), dead ends, relevant files/symbols, hypotheses, ideas. Each item keeps its node id and source. |
| Hallucinations presented as facts | Truth by construction: `verified` / `derived` nodes require a `source_url` or `evidence_ids`; the write is rejected otherwise. Claims default to `hypothesis`; unverified items are labelled in packs; contradictions are explicit edges. |
| Failed attempts compound | `checkpoint` snapshots the workspace into zstd-compressed, content-addressed blobs under the app data dir (nothing is written into your repo). `verify` records checks and, on `fail`/`error` with a `checkpoint_id`, **auto-restores** the checkpoint and removes files created after it. Rollback itself creates a recovery snapshot first, so it is reversible. |
| Junk files & leaked secrets | `hygiene` scans for swap/temp/OS-metadata files, suspected secrets (dedicated entropy/context reporter grouped per file, test/fixture allowlist + `cortex:allow` inline suppression counted in `suppressedCount`, compact output capped), sensitive files that are not git-ignored and untracked files. MCP hygiene is scan-only; CLI `clean --yes` / GUI confirm deletes only high-confidence junk files and fails closed if `.git` is untrusted or git fails. Secrets are redacted before anything is stored. |
| Token-heavy skills and tool catalogs | Up to 14 compact MCP tools: 7 core + `task` loop + guarded `workspace` + optional `code`, `skill`, `ext`, `roll` + always-available read-only `settings`; disabled modules are hidden from `tools/list` (default 14-tool payload = 12,171 bytes JSON ≈3,043 chars/4 tokens; `roll` off = 13 tools / 10,518 bytes; disabling code/skills/extensions/rolling gives 10 tools = 7,753 bytes ≈1,939 tokens). In OpenCode Code Mode the marginal per-request cost is a tiny namespace row (~2–9 tokens for the 7-tool v0.1 catalog per independent R17). |
| Hundreds of skills crowding the host prefix | **Skill router & vault:** scans OpenCode / Claude Code / Agent Skills folders read-only, classifies skills into nested categories (`coding/backend`, `coding/security`, `research/web`, …), suggests compact cards inside `context_pack` by default (max 2 cards with an absolute + top1−top2 margin gate; set `skills.suggest=false` to disable), and loads bodies only when useful via the `skill` tool. Optional **Adopt to vault** moves skills out of the host prefix into `CORTEX_HOME/skills/` with reversible restore. |
| Agents reading whole files | **Code brain:** tree-sitter index for Rust, TypeScript/TSX, JavaScript and Python; `code search` returns symbol cards `[id] file:range (sha …)`, `code read` loads one block, `code edit` is hash-guarded with an automatic checkpoint. `context_pack` includes budgeted code snippets for focus files/task terms. On this repo: 61 files → 1,000 symbols / 6,712 edges in 242 ms. |
| Unclear token savings | **Savings ledger (P0-4):** three buckets never summed — `measured-in-process` (context packs: selected-items baseline, returned content + scaffolding overhead, same `chars/4-tr-script@v3` estimator both sides (chars/4 English/ASCII, chars/3 detected Turkish, script-aware weights for CJK/Indic/Arabic/Cyrillic)), `potential` (code search/read, roll, skill cards, hidden tools: what an agent would have read instead is a guess), `observed-billed` (only from host hooks/exports; absent = unknown). Signed net keeps negatives visible; pack row `naive_tokens_est` equals ledger baseline; no-op = 0; `cortex savings` and GUI Overview show buckets/labels + disclaimer. `context_pack(preview=true)` never logs. |
| Tool sprawl and one-off integrations | **Extension hub + Settings:** feature toggles in GUI/CLI change real core/MCP behaviour; optional **DeskDive v0.4.0** install is pinned to the official GitHub release, verifies size + SHA-256, extracts privately and probes `--version`; **Integrate in OpenCode** then merges one `mcp.servers.deskdive` entry (backup, no-clobber, no shell script). Custom MCP entries can be registered the same way. |
| Context compaction rewrites / invalidates the cache every time | **Rolling context (`roll` tool + CLI + Settings → Rolling Context):** append raw chunks to a stream; `compact` summarizes **only the uncompacted tail** into a new immutable block while earlier blocks stay byte-identical (stable prefix cache). Deterministic extractive fallback keeps recent tokens raw; `rebase` is explicit and reports `cache_invalidated=true`. No hidden LLM call in the core. Evidence and caveats: R28 (`APEC/CompactionBench`, OpenCode compaction, Better Compact, billion-context, Union-Find, context-mode). |
| Early decisions become stale after compaction | **Active Decisions register (Phase 5):** record a decision with `roll decide` or `decisions[]` on `compact`; reusing an active key or listing a `supersedes` id marks older decisions superseded (history stays in immutable blocks). `render` adds an authoritative Active Decisions register between compacted blocks and the raw tail, so stale blocks are not followed and earlier block bytes remain unchanged. |
| Running several projects at once | Every project already has its own SQLite-scoped graph, nodes, edges, checkpoints and rolling streams. The Brain Map now keeps **multiple project graph tabs** open (persisted in `localStorage`, close/add controls, independent data fetch); MCP/CLI remain project-scoped by design (`--project-dir` / cwd). |
| GUI hunting | The desktop app puts the brain map first — with persistent **multi-project graph tabs** — plus global search, click-to-explain inspector, context lab, truth ledger, one-click OpenCode connect, and Settings tabs for Features, Skills, Code Brain, Extensions and Rolling Context (gated by `rolling.enabled`). Rolling streams can be appended, compacted, expanded back to archived raw chunks, rebased or reset; a decision form records keyed/superseding decisions into the authoritative register, with clear potential-vs-real savings caveats. Three.js/BrainMap is lazy-loaded so other views start on a ~500 kB initial JS chunk. |

---

## Architecture at a glance

```
┌──────────────────────────── Core layer (Rust, local) ─────────────────────────────┐
│  cortex CLI          cortex mcp (stdio JSON-RPC)        cortex-core library        │
│  init / integrate    context_pack remember search      SQLite WAL + FTS5          │
│  status / pack       link checkpoint verify hygiene    384-d offline embeddings     │
│  checkpoint / ...    MCP resources: cortex://protocol   content-addressed blobs     │
│                              │                          truth ledger + snapshots   │
│                              ▼                                                      │
│         OpenCode / Claude Code / Cursor / Codex  ◄── MCP + skill + AGENTS.md       │
└────────────────────────────────────────────────────────────────────────────────────┘
                                     ▲
                                     │ same library + local SQLite (WAL, multi-process)
┌────────────────────────── Optional GUI layer (Tauri 2) ────────────────────────────┐
│  React + TypeScript + Three.js: Brain Map (3D neurons & synapses), Overview,       │
│  Context Lab, Truth Ledger, Checkpoints & Verifications, Workspace, Connect,      │
│  Settings — strict CSP, minimal capabilities, no shell/fs/http plugins.            │
└────────────────────────────────────────────────────────────────────────────────────┘
```

- **Core only** is a first-class install. OpenCode spawns `cortex mcp` as a local MCP server; the bundled skill teaches the agent the protocol. Works with any MCP-capable host.
- **GUI is optional.** It links the same `cortex-core` crate and opens the same local database; no server port, no cloud sync.
- **Data stays in the OS data dir** (`$CORTEX_HOME`, else `$XDG_DATA_HOME/cortex`, else `~/.local/share/cortex`). Projects are never polluted with database or attachment files.

---

## Quick start (from source)

### Prerequisites
- Rust **1.92+** (install via [rustup](https://rustup.rs): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`)
- Node.js 22+ and npm (only for the optional desktop GUI)
- Linux GUI build needs WebKitGTK 4.1 + GTK 3 dev packages (Ubuntu: `libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`; the core works without them)

### 1. Build and install the core CLI
```bash
git clone https://github.com/<you>/cortex.git && cd cortex
cargo install --path crates/cli --locked
cortex --version
```
`cargo install` puts `cortex` in `~/.cargo/bin`; make sure that is on your `PATH`.

### 2. Initialise inside your project
```bash
cd ~/projects/my-app
cortex init
```
This creates the local database under your OS data dir and registers the current directory as a project. Nothing is written into the repo.

On Windows, the default data directory is `%APPDATA%\cortex`. Keep the same
`CORTEX_HOME` when switching builds. Cortex reuses the previous project ID
when the database contains a workspace stored with a Windows long-path prefix.
Use `cortex status --json` to check the project root and database location.

### Language-aware context packs

For tasks detected as Turkish, the text returned by `context_pack` uses short
Turkish headings and skips the repeated prompt and duplicate status labels.
The structured pack retains the task, node IDs, provenance and confidence.
Detected English, Turkish, Spanish, German, French, Portuguese, Italian,
Russian and Arabic queries use language-gated stopword filtering; code search
keeps identifiers and stopword-like symbol names.
To inspect a pack without recording usage, run
`cortex pack "Kullanıcı tercihleri nasıl saklanır?" --budget 600 --preview --json`.
The final rendered text must fit the estimated budget. The estimate uses
three characters per token for detected Turkish, four for English/ASCII, and
conservative per-character weights for denser scripts (CJK, Indic, Arabic,
Cyrillic). Check the model session's usage for actual counts, including cached
input.

### 3. Connect OpenCode (one command, with backup)
```bash
cortex integrate opencode            # preview the diff
cortex integrate opencode --apply    # merge MCP server + install skill (backup first)
cortex integrate opencode --apply --plugin   # optional explicit opt-in: also install hash-pinned OpenCode plugin v0.3.4
```
- Writes **project-scoped** OpenCode config (`<repo>/.opencode/opencode.jsonc`, or merges an existing project `opencode.json(c)`) with `mcp.servers.cortex` = `{ "type": "local", "command": ["/absolute/path/to/cortex", "mcp", "--project-dir", "<canonical repo>"] }` via a comment-preserving CST edit. Two repos therefore keep separate bindings instead of fighting over one global entry. The running CLI binary is resolved to an absolute path (`CORTEX_BIN` overrides it); `CORTEX_MCP_ARGS` is no longer read.
- An invalid `CORTEX_BIN` override is refused at apply (it must be an existing, canonical, user-owned executable); a valid override prints an explicit warning.
- Installs the compact skill at `<repo>/.opencode/skills/cortex/SKILL.md` (global `~/.config/opencode/skills/cortex/SKILL.md` only when no project root is bound).
- Runs a spawn self-test (`initialize` + `tools/list`) against the configured command and reports the tool count. Binding `$HOME` or applying from a different cwd prints a warning (never refused); the MCP `initialize` instructions also warn when the host cwd differs from the bound project root.
- If the config changes, a timestamped `.bak-cortex-*` backup is written first; other settings and comments are untouched, and an existing customised `cortex` entry is left untouched.
- Restart OpenCode or open a new session. Make sure the OpenCode agent you use allows the `cortex` skill (e.g. add `{ "action": "skill", "resource": "cortex", "effect": "allow" }` to its `permissions`).

Run `cortex doctor --json` in the project directory to check the local
integration. The `opencodeConnected` field checks the server entry and skill
on disk. To confirm a live connection, ask OpenCode to run `context_pack`
with `preview=true` in a fresh session.

**Other hosts:** `cortex integrate <claude-code|cursor|codex> --apply` writes their config/skill and project `AGENTS.md`/`CLAUDE.md` reminder block (`--revoke` removes them); run `cortex integrate <host>` to preview first, or `cortex integrate list` for copy-ready commands/snippets.

### 3b. Harness helper for Claude Code: skill routing hooks

Hosts list every installed skill's description in the system prompt, and with hundreds of skills the model still forgets to load them. Cortex can name the right skill per prompt instead:

```bash
cortex skills scan                        # index ~/.claude/skills, ~/.agents/skills, OpenCode skills
cortex skills route "excel tablosundaki formülleri düzelt" --explain   # try the router
cortex hook install                       # preview the ~/.claude/settings.json change
cortex hook install --yes                 # write it (backup first; other hooks kept)
cortex hook install --scope project --yes # or only this repo (.claude/settings.local.json)
cortex hook uninstall --yes               # remove only the Cortex hooks
```
- **UserPromptSubmit** (`cortex hook user-prompt-submit`): names at most two installed skills with real evidence (BM25 over name, tags, description and body headings/"use when" lines, light stemming, a Turkish→English glossary and format aliases such as excel→xlsx). Silent when unsure, on slash commands and on chit-chat; a skill already named in the session is not repeated. When no card is certain, or runners-up are close, it adds a names-only shortlist (≤4 names in total, ~10 tokens each) and lets the model choose. Measured on 834 public skills and `evals/skill_routing.jsonl`: an expected skill among the cards for 46/50 prompts and among cards+shortlist for 49/50 with no wrong-only answers (the old `context_pack` gate: 19/50); 2 of 6 chit-chat prompts got a line; ~40 ms per hook run.
- **PreToolUse** (`cortex hook pre-tool-use`, shell commands): before a command that can lose files (`rm`, `git reset --hard`, `git clean`, overwriting redirects and similar) it saves what the command may touch. `cortex undo` previews and `cortex undo --yes` reverts that one command. It never blocks. It recognises commands by their text, so a script that deletes files on its own is not covered.
- **PostToolUse / PostToolUseFailure** after shell commands and edits: records what a test, build or lint run really printed, and adds a short note when an edit imports an unknown package, weakens a test, copies an existing function or leaves out a file that usually changes with it. An agent gets at most five notes, each once.
- **PostToolUse** also learns skill use: when the agent loads a skill, the prompt that led to it is added to that skill's learned terms (usage-driven matching, like Tool2Vec), so the router gets better at the user's own phrasing. Turkish words also match by their first five letters, so other suffixes of a learned word still count.
- **SessionStart** (`cortex hook session-start`, on startup/resume/clear/compact/fork): a ≤1.8 KB brief with git branch, changes and last commits plus recent Cortex dead ends, decisions and open tasks, so the first turns are not spent rediscovering the repo. A memory whose file changed is marked `STALE`. After a compaction the brief also repeats the goal of the session, the changed files and the last recorded check. When you resume a session of 50,000 tokens or more whose prompt cache has probably expired, one line tells you what continuing costs.
- **PreCompact** (`cortex hook pre-compact`): asks the compaction summary to keep the goal, uncommitted files, last check, dead ends and decisions.
- After an update, run `cortex hook install --yes` again: new events are only active once they are in your Claude Code settings. `cortex status` says when the installed hooks are outdated.
- **Pi coding agent:** `cortex hook install --pi --yes` writes one extension file and an MCP entry for Pi (`uninstall --pi` removes them). Everything above works there except the PreCompact text, which Pi has no place for.
- Hooks fail open (any error prints nothing) and never register a project. `cortex skills adopt --yes` can then hide the skills from the host's own listing (saving their catalog tokens every session) while the router still names them with a Cortex `skill` load hint.
- `cortex skills route-eval <file.jsonl> --verbose` scores the router on your own labelled prompts. MCP hosts without hooks can call `skill` with `action=route`.

### 4. Optional: desktop GUI
```bash
# from the repo root
npm --prefix apps/desktop install
npm --prefix apps/desktop run build
cargo build --release -p cortex-gui --features tauri/custom-protocol   # binary: target/release/cortex-desktop
./target/release/cortex-desktop
```
On first launch choose **Load demo workspace** to explore a populated brain, or **Open project folder** and point it at your project (the same project you ran `cortex init` in). Use **Connect → OpenCode** in the GUI if you prefer clicking to preview/apply the config change with backup.

Set `CORTEX_HOME` before launching the GUI if you use a custom data directory, so it finds the same database as the CLI/MCP.

---

## MCP tools (up to 14, terse on purpose; optional tools hidden when disabled)

| Tool | Purpose |
|---|---|
| `context_pack` | Build a token-budgeted, source-tagged pack for a task: facts & verified claims, decisions, dead ends, relevant files/symbols, hypotheses, ideas, plus budgeted **code snippets** and **suggested skill cards** when those modules are enabled. `preview=true` skips analytics/savings. Start every task here. |
| `remember` | Save durable knowledge (`fact`, `decision`, `dead_end`, `file`, `symbol`, `source`, `claim`, `idea`, `task`, `note`). Accepts a single item or `items[]` (up to 50) for one-call batch saves. Deduplicates; redacts secrets; links evidence/contradictions; adds semantic similarity edges. `verified`/`derived` requires a `source_url` or `evidence_ids`. |
| `search` | Hybrid FTS5 BM25 + offline 384-d signed feature-hash vector search; compact hits with ids, file paths and sources. `kind=message` searches the messages of the current host session, also from before a compaction. |
| `link` | Explicit edges: `supports`, `contradicts`, `derived_from`, `supersedes`, `references`, `relates_to`, `part_of`, `blocks`, `fixes`, `dead_end_for`, `touches`, `similar_to`. |
| `checkpoint` | `create` / `list` / `rollback` workspace snapshots (respects `.gitignore`; skips symlinks, VCS/build dirs and files > 2 MiB; stores zstd blobs in the data dir). Rollback restores modified/deleted files, removes files created after the checkpoint, and first creates a recovery snapshot so it is reversible. Rollback previews by default (`policy.rollback_dry_run`) and applies only with `confirm:true` (or when the policy is off); explicit `dry_run:true`/`confirm:false` preview without changing anything. |
| `verify` | Record `pass` / `fail` / `error` for a check (`name`, optional `command`, `notes`, `checkpoint_id`). On fail/error with a checkpoint id, auto-rolls back the checkpoint. |
| `task` | Composite task loop: `start` builds a briefing (git status, budgeted context pack, latest checkpoint/verification, pending review count, optional code stats); `finish` records verification (auto-rollback on fail/error), saves `items[]` (max 20; capture/pending-review aware) and runs read-only hygiene. |
| `hygiene` | `scan` for junk, suspected secrets, sensitive un-ignored files and untracked files; `clean` deletes only high-confidence junk (swap/temp/OS metadata/patch rejects). |
| `code` | Unified code brain: `index`, `stats`, `search`, `read` (symbol block `id` or validated line range), `outline`, `refs` (lexical callers/importers), `edit` (batched, hash-guarded, auto-checkpoint, reindex). `edit` supports `preview:true` returning a `preview_token` (required when `policy.require_preview=true`) and respects `policy.write_globs`. Hidden when `code.enabled=false`. |
| `skill` | Hierarchical skill router: `search`, `tree`, `list`, `load` (body on demand), `stats`, `sync`. Adopt/restore/category/enable/disable are CLI/GUI only. Hidden when `skills.enabled=false`. |
| `settings` | Read-only flags/settings and local health: `list`, `get`, `status`, `doctor`. Changes happen in GUI/CLI. |
| `ext` | Read-only extension hub: `list`, `describe`. Install/integrate/remove happen only in GUI/CLI after explicit user confirmation. Hidden when `extensions.enabled=false`. |
| `roll` | Append-only rolling context: `append` raw chunks, `compact` only the uncompacted tail (caller summary of that tail, or deterministic extractive), `render` stable prefix + tail, `status`, `rebase` (explicit cache-invalidating block merge), `list`. Hidden when `rolling.enabled=false`; reset is CLI/GUI-only. |

The full agent protocol ships as a lazily-loaded skill (`skills/cortex/SKILL.md`) and is also available as an MCP resource at `cortex://protocol`.

### How the skill tells the agent to work
1. **Context first** — call `context_pack` for the task; read only what it returns and cite node ids.
2. **Truth rules** — never present unverified/hypothesis nodes as facts; verified/derived needs evidence; record contradictions instead of overwriting.
3. **Remember once** — store facts, decisions, dead ends, file summaries, sources, claims and ideas as you learn; never retry a confirmed dead end without new evidence.
4. **Checkpoint → change → verify** — snapshot before risky edits; after checks call `verify`; on failure the checkpoint auto-rolls back, so the next attempt starts from clean state. Run `hygiene` at the end.
5. **Research & ideation** — store sources first, then claims linked to them; for ideas, check dead ends and constraints, score novelty/impact/feasibility in `meta`, and record rejected ideas.

---

## CLI cheat sheet

```bash
cortex init                              # init DB + register current dir as project
cortex integrate opencode [--apply|--revoke]  # preview / apply / revoke any supported host (opencode, claude-code, cursor, codex)
cortex integrate list                    # status + per-target apply hints for all four hosts
cortex hook install [--scope project] [--yes]  # Claude Code skill-routing + session-brief hooks
cortex hook install --pi --yes           # the same helpers for the Pi coding agent
cortex undo [ID] [--list] [--yes]        # revert one destructive shell command (preview by default)
cortex lint                              # stale, unproven and duplicate memories
cortex code reasons [PATH] [--save]      # WHY/NOTE/HACK/FIXME comments; --save proposes them for review
cortex skills packages [--allow P]       # guides shipped inside installed npm packages
cortex skills self-test                  # test the router with the skills' own evaluation prompts
cortex skills route "prompt" [--explain] # which skill would the hook name?
cortex status                            # project, graph, truth, context savings, safety, DB size
cortex remember --kind fact --title "..." --content "..." --status verified --source-url https://...
cortex update n_... --content "updated text" --status verified   # explicit re-verify required for verified edits
cortex forget n_... --yes                # delete a node (irreversible)
cortex search "wal timeout" --limit 5
cortex pack "fix WAL busy timeout in src/db.rs" --budget 800 --file src/db.rs
cortex pack "fix WAL busy timeout" --preview --json --explain
cortex check-quote n_... "exact source text" --before "optional prefix" --after "optional suffix"
cortex checkpoint create "before auth fix"
cortex checkpoint list
cortex checkpoint rollback c_...         # dry run: lists files to restore/remove
cortex checkpoint rollback c_... --yes   # apply; creates recovery checkpoint first
cortex verify "unit tests" --result fail --checkpoint c_... --command "cargo test"   # exits 2 on fail/error
cortex hygiene scan                      # exits 2 when suspected secrets are found
cortex hygiene clean --yes               # only high-confidence junk files (skips git-tracked files)
cortex mcp                               # MCP stdio server (auto-detects project from cwd)
cortex task start "fix WAL busy timeout" [--budget 1200] [--file src/db.rs] [--preview] [--json]
cortex task finish --result pass --name "cargo test" --memory '{"kind":"fact","title":"...","content":"..."}' --capture --json
cortex workspace tree | grep "<pattern>" # ignore-aware bounded workspace inspection
cortex workspace apply --op '{"action":"create","path":"notes.md","content":"..."}' --json  # preview + previewToken
cortex workspace apply --op '{"action":"create","path":"notes.md","content":"..."}' --yes --token <token>
cortex evidence <node-id> [--json]        # approved support/contradiction/pin trail (no status change)
cortex integrate claude-code|cursor|codex [--apply|--revoke]  # preview default; comment-preserving merge, backup
cortex doctor                            # sqlite integrity, writable data dir, workspace, links, hooks and health issues
cortex backup ~/cortex-backup.db         # verified, private SQLite copy; excludes blobs/ and managed skill files
cortex skill show                        # print the bundled protocol skill
cortex eval                              # deterministic v1 frozen fixtures (exact rank/pack/negative assertions + Recall@5/MRR)
cortex eval --agent-loop [--trials 3] [--bootstrap-resamples 10000] [--json]  # local agent-loop tool-call eval
cortex demo                              # create/reuse the safe demo project for the GUI
cortex diagnostics export [--out DIR]    # content-free local JSON bundle for development feedback
cortex usage --claude                    # tokens and list-price estimate from Claude Code transcripts (read-only)
cortex diagnostics show                  # all Cortex projects; host usage excluded unless --include-host-usage
cortex remember --kind fact --title "..." --content "..." --capture  # store a pending capture (hidden until reviewed)
cortex review list [--state pending|approved|rejected|all] [--kind fact] [--json]
cortex review show <id> --json           # review metadata + append-only event history
cortex review approve <id> --reason "verified" --evidence test --ref "cargo test review_queue"
cortex review reject <id> --reason "not useful"   # tombstone: kept in history, hidden from recall

# Phase 3
cortex settings list [--category code]    # inspect flags; set <key> <value>, reset <key>, get <key>
cortex settings status | doctor [--json]  # compact health status / coded diagnostic issues + hints
cortex skills scan                        # read-only index of installed SKILL.md files
cortex skills stats | tree | search "<task>" | list --category coding/backend | load <id>
cortex skills adopt --scope global --yes  # move host skills into Cortex's hidden vault (restore reverses)
cortex skills restore [ids...] | category <id> <path> | enable|disable <id>
cortex code index | stats | search "<symbol>" | read --id <id> | outline <path> | refs <symbol>
cortex code edit --id <symbol-id> --text-file fix.txt   # checkpoint + hash guard + reindex
cortex savings [--json] [--reset]         # token savings ledger with labels + disclaimer
cortex ext list | show deskdive | plan deskdive
cortex ext install deskdive --yes         # pinned GitHub asset, SHA-256 verified, no shell script
cortex ext integrate deskdive             # merge mcp.servers.deskdive into OpenCode (backup, no-clobber)
cortex ext unintegrate deskdive           # remove that entry only
cortex ext add --id my-mcp --name "My MCP" --entry '{"type":"local","command":["my-mcp","serve"]}'
cortex optimize                           # requantize legacy embeddings + VACUUM, report bytes before/after

# Phase 4 — rolling context (append-only incremental compaction)
cortex roll append main --kind tool --text "cargo test output ..."
cortex roll compact main --summary "Only the uncompacted tail: tests fail at parser.rs:44 ..."
cortex roll render main                   # stable prefix blocks + raw tail
cortex roll render main --budget 800 --json             # separate view with archive references
cortex roll expand main --block 3 --generation <generation> --limit 8
cortex roll status main | list            # counts, saved tokens, prefix hash, rebase hint
cortex roll decide main --key storage --text "Use WAL" --expected-active d1   # CAS; mismatch = structured conflict
cortex roll rebase main --summary "Merged summary"   # explicit; invalidates cached prefix once
cortex roll reset main --yes              # destructive stream reset
```
Global flags: `--data-dir <dir>` (or `CORTEX_HOME`), `--project-dir <dir>` (or `CORTEX_PROJECT_DIR`). Some commands accept `--json`.

An applied rollback exits nonzero when files could not all be restored or safely removed. With `--json`, the process still prints the outcome and recovery checkpoint before exiting. To inspect a database-only backup, copy it as `cortex.db` into a fresh profile and pass that directory as `--data-dir`. Restoring changed checkpoint files also requires the matching `blobs/` directory. Take backups beneath directories controlled by you or the system.

The budgeted rolling view leaves active decisions and the uncompacted tail intact. It keeps summaries when their archive is incomplete and reports an error if the required material does not fit. Use the `archiveGeneration` shown in JSON together with the project, stream and block number. References survive a subsequent rebase; reset invalidates that generation. For sequential pages, pass `nextAfterChunk` as `--after-chunk` with the same generation. Legacy expansions by block number alone are unpaged and cannot distinguish a reset.

`check-quote` reports whether a unique exact match exists in the source file currently associated with the memory. The optional prefix and suffix disambiguate repeated text, following the [W3C Text Quote Selector](https://www.w3.org/TR/annotation-model/#text-quote-selector) pattern. The check does not change the memory's status.

---

## Security & privacy posture (summary)

- **Local-only by design**: no network calls at runtime except the explicit, user-confirmed Extension Hub install (fixed pinned HTTPS URL, size + SHA-256 verified, no shell script). The GUI has no shell/filesystem/HTTP plugins and only narrow, validated Tauri commands via `core:default` capabilities. Skills are scanned read-only until you adopt them; the AI's `settings`/`ext` tools are read-only; code edits are hash-guarded and checkpointed by default.
- **Capture ≠ belief**: agent captures can be held as pending candidates (`--capture` / MCP `capture:true` / `capture.review=true`); they are hidden from recall and evidence until a human approves with a reason and closed-set evidence. Rejections are tombstones with append-only events; the MCP tool catalog has no approve/reject tool, so agents cannot self-approve.
- **Local diagnostics (opt-in export, zero telemetry)**: aggregate counters (tools/commands/hooks outcomes, latency buckets, categorical error kinds, savings/usage totals, data-profile counts, bool/int settings) stay in SQLite with 90-day retention; no content, queries, paths, project names, error messages or hardware ids. Export is a manual local JSON file (0600) with a `privacy` declaration; nothing is uploaded automatically and there is no analytics SDK.
- **Secrets**: private keys, provider tokens (`sk-…`), GitHub/AWS/Slack/Google tokens, bearer tokens and generic credential assignments are redacted before persisting memory or printing scan previews. `.env` and other git-ignored files are not scanned/flagged by default; un-ignored sensitive files are flagged high severity.
- **Filesystem**: checkpoint/restore validates relative manifest paths, rejects `..`, absolute paths and symlink-swapped chains, skips symlinks, never follows links outside the workspace, checks blob hashes and bounds decompression. New-file removal on rollback skips files above the snapshot size limit and is disabled when a snapshot was truncated.
- **SQL**: every query is parameterized; FTS5 queries are built only from sanitized alphanumeric tokens and are project-scoped in SQL. `remember` writes the node, FTS row, embedding and all edges in one transaction. Deduplicated re-remembers can promote a hypothesis with evidence and never silently downgrade a verified node.
- **Tauri**: strict production CSP (`script-src 'self'`, `object-src 'none'`, only local IPC/custom-protocol origins in `connect-src`; `style-src` currently allows inline style attributes because React/Three use them), no `dangerouslySetInnerHTML`, external links use `rel="noopener noreferrer"`, error messages do not include file contents or secrets.
- **Config edits**: JSONC edits preserve comments with a CST parser, refuse non-object roots, validate the result, write atomically and back up existing files (mode 0600 on Unix).
- **Open source transparency**: MIT license, reproducible build instructions, `cargo audit` in CI (0 known vulnerabilities in the lockfile at audit time; remaining warnings are transitive Tauri/GTK unmaintained/unsound notices), threat model and independent audit reports linked in [`docs/SECURITY.md`](docs/SECURITY.md).

See [`docs/SECURITY.md`](docs/SECURITY.md) for the full threat model and hardening roadmap, and report vulnerabilities via GitHub Security Advisories (do not open a public issue for an exploit).

---

## Measured in this workspace (see docs/MEASUREMENTS.md)

| Metric | Result |
|---|---|
| MCP `tools/list` payload | Default 14-tool, `rolling.enabled=false` 13-tool and 10-tool payloads: the gated figures in the "Token-heavy skills" row above (`docs_truth.rs`). v0.1's 7 tools were 4,170 bytes (~952 o200k). |
| Phase 2 v0.1 smoke checks | `initialize` ~3.4 ms; warm `remember` ~1 ms; `context_pack` ~1.3 ms on small DB; checkpoint create <1 ms for demo files; failed `verify` auto-rolled back and removed new files |
| Skill scan (this machine, temp DB) | 54 `SKILL.md` files, 16 categories, ~4,366 catalog tokens, ~105,705 body tokens, 14–103 ms; 0 files modified |
| Code index (this repo) | 61 files, 36,553 lines, ~336,350 full-file baseline tokens, 1,000 symbols, 6,712 edges, 242 ms |
| Context pack + savings (demo DB) | budget 1200 pack: 4,406 bytes / 4,370 chars ≈1,093 tokens vs ~2,575 naive memory baseline → ~1,482 estimated tokens saved for the call; labelled estimate |
| Storage optimizer | int8 embedding blob 389 vs 1,536 bytes (−74.7%); test with 120 legacy embeddings reclaimed >50 KB after requantize + VACUUM |
| Rolling context | Prefix bytes verified byte-identical across append + compact of the new increment; summary compaction 405 → 12 tok in CLI demo; rebase reports `cache_invalidated=true`; decision register auto-supersedes by key / explicit ids, old blocks stay byte-identical, bad refs roll back atomically |
| Demo graph | 44 nodes, 66 edges across 7 brain regions, 1 checkpoint; demo seeding remains idempotent (existing demo assertions pass) |
| Rust tests | all workspace tests pass (`cargo test --locked --workspace`; counts change per round, see CHANGELOG); `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo audit`: 0 known vulnerabilities (8 transitive warnings); `npm audit --omit=dev`: 0; `scripts/security-check.sh`: PASS |
| Desktop GUI | `npm run build` clean: initial JS **499.50 kB** (gzip 141.60 kB) + lazy BrainMap chunk 621.99 kB (gzip 154.36 kB), CSS 97.44 kB (gzip 18.34 kB); Tauri release binary **17,583,720 bytes** (CLI `cortex` 14,074,856 bytes); Playwright walkthrough of project graph tabs, Rolling decisions/supersession/error handling, 6 Settings tabs and lazy BrainMap load, 0 console errors |
| Performance pass | 400 synthetic skills: first sync 27.7 ms (reported 22 ms), incremental sync 6.9 ms (reported 4 ms), MCP start+init 5.9 ms, skill search median 2.0 ms; repo `context_pack` 3.8 ms (auto-index overhead 0.2 ms), code search 0.5 ms; 4,000-node synthetic `search` 14.3 ms / `context_pack` 19.8 ms (still O(N) scan); rolling render 0.18 ms / compact 0.36 ms; initial JS bundle 1,103 → 499.5 kB after lazy BrainMap; decision decide 0.31 ms / render 0.24 ms |

Larger-scale benchmarks are tracked in `docs/MEASUREMENTS.md` and the roadmap.

---

## Repository layout

```
cortex/
├─ crates/core/        cortex-core: SQLite graph, int8 embeddings, context packs, truth ledger,
│                      checkpoints, hygiene, integrations, MCP stdio, skills router/vault,
│                      tree-sitter code brain, savings ledger, extension hub, settings,
│                      rolling context, demo seed
├─ crates/cli/         `cortex` binary (init, integrate, mcp, remember, pack, checkpoint, verify, hygiene, doctor, settings, skills, code, savings, ext, optimize)
├─ crates/gui/         Tauri 2 backend (thin validated commands over cortex-core)
├─ apps/desktop/       React 19 + TypeScript + Three.js frontend
├─ skills/cortex/      Compact agent protocol skill (installed by `cortex integrate`)
├─ docs/               Architecture, security/threat model, integrations, measurements, roadmap, screenshots
├─ CHANGELOG.md        v0.1.0 feature and security changelog
└─ .github/workflows/  CI: fmt, clippy, tests, frontend build, cargo-audit, npm audit
```

Research notes, audits and design studies are maintained separately from the application codebase.

---

## Roadmap highlights

- **v0.1 (tag/commit `28745e0`)**: core + CLI + MCP server + skill + OpenCode one-click connect + Tauri brain GUI + truth ledger + checkpoints/auto-rollback + hygiene.
- **Phase 3 (working tree, unreleased)**: feature flags + dynamic tool catalog, skill router/vault, tree-sitter code brain, token savings ledger, Extension Hub with checksum-verified DeskDive, int8 storage optimizer, local-only prewarm (no provider cache ping), GUI Settings tabs + savings card. See [`STATUS.md`](STATUS.md).
- **Phase 4 (commit `6b9c02a`, 19 Dec 2026)**: rolling context (append-only incremental compaction, sanitized nonce envelope, hash verification, raw archive + expand, per-project quotas), schema v5, skill sync with ctime/inode + BLAKE3 load verification + `--verify`, raw-blob vector scoring, auto-refresh throttling, rolling aggregates, cheap prewarm, lazy BrainMap, reconciled savings ledger, adversarial security suite + `scripts/security-check.sh`. Independent P4-A/B/C audits completed; remaining roadmap items (host hook/A-B cache measurement, MCP 2026-07-28 dual-stack, ANN search) are listed in `STATUS.md`/`docs/ROADMAP.md`. See [`STATUS.md`](STATUS.md).
- **Phase 5 (working tree, 19 Dec 2026)**: rolling Active Decisions register (key/explicit supersession, schema v6, MCP/CLI/GUI, atomic transactions, quotas) and persistent multi-project graph tabs in the Brain Map + project isolation test. See `docs/superpowers/specs/2026-12-19-phase5-decision-register-multigraph-design.md`.
- **Phase 10 (working tree)**: generation-bound rolling archive references, context selection explanations, local exact quote checks and safer backup, rollback and diagnostics. See [`docs/ROADMAP.md`](docs/ROADMAP.md).
- **R19 features measured against their purpose (24 Dec 2026, working tree, schema v16)**: tool answers reach Claude Code as text again; honest savings ledger; better code search; quieter notes; wider redaction and bounded reads. Details: [CHANGELOG.md](CHANGELOG.md).
- **R18 honest checks, undo and quieter help (24 Dec 2026, working tree, schema v16)**: `cortex undo` for destructive shell commands; checks judged by their own output; at most five short notes per agent after edits; code names found from Turkish prompts; session brief with working commands and changes; `cortex lint`, `cortex code reasons`, `cortex skills packages|self-test`; Pi extension. Details: [CHANGELOG.md](CHANGELOG.md).
- **R17 fixes and harness helpers (24 Dec 2026, working tree, schema v16)**: rollback also restores ignored and large files Cortex changed; write tools refuse `.git`; memories bound to the functions they name; one memory for all git worktrees of a repository; PreCompact hook and resume cost warning; `cortex usage --claude`; MCP 2026-07-28 next to the older revisions; Rust links between workspace crates in the Brain Map. See [`CHANGELOG.md`](CHANGELOG.md).
- **R15 Brain Map code layer + capture reminders (22 Dec 2026, working tree, schema v16)**: Brain Map Memory/Code/Both layers over every indexed file with aggregated file edges, language/path filters, file inspector (outline, dependencies, linked memories) and memory↔file bridges; agent capture reminders via MCP initialize instructions, bundled skill, Claude Code SessionStart brief, OpenCode plugin v0.3.4 card and idempotent managed `AGENTS.md`/`CLAUDE.md` blocks written/removed by `cortex integrate <host> --apply|--revoke` (project-scoped, backed up, symlink-safe; GUI passes the active project). 14 compact MCP tools unchanged (default payload **12,911 B ≈3,228 tokens**).
- **R11–R13 local agent workbench (22 Dec 2026, working tree, schema v16)**: query-aware fence-aware snippets, evidence trail/contradiction visibility, structured MCP errors, `code action=plan`, hardened hook writes; `task start|finish`, action policy flags with preview tokens, `settings action=status|doctor`, Claude Code/Cursor/Codex `integrate --apply|--revoke` and a 24-task agent-loop eval harness; guarded `workspace` (`tree|grep|apply`, preview default, one atomic checkpoint, content-free `workspace_ops` journal), digest pins for review/evidence (`unpinned`/`stale`), eval coverage ledger + paired cluster bootstrap, and the trigram side-index experiment (`retrieval.trigram` default-off; fixture Recall@5 0.906→1.000, MRR 0.760→0.839, frozen 14/14, but p95/DB growth gates failed so `kept=false`). 14 compact MCP tools: default payload **12,911 B ≈3,228 tokens**, `roll` off 13 tools **11,258 B**, modules off 10 tools **8,488 B ≈2,122 tokens**. See [`STATUS.md`](STATUS.md) and [`docs/ROADMAP.md`](docs/ROADMAP.md).
- **v0.2**: optional OpenCode plugin v0.3.4 (real two-host model-session automation still open), export/import, GUI cost/token receipt dashboard on top of the read-only `cortex usage` importer, richer ideation/research flows and accessibility improvements.
- **v0.5**: team/audit mode (independent review boards, handoff packs), CI truth bot, plugin/MCP packaging, cross-platform installers, signed auto-updates.
- **v1.0**: stable MCP tool contract + DB migrations, community skill/plugin registry with signing, optional team sync via git (no mandatory cloud).

Detailed architecture and security decisions: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), [`docs/SECURITY.md`](docs/SECURITY.md), [`docs/INTEGRATIONS.md`](docs/INTEGRATIONS.md), [`docs/ROADMAP.md`](docs/ROADMAP.md).

---

## Contributing

Issues and PRs are welcome — especially adversarial tests, path-safety edge cases, retrieval quality evaluations, accessibility improvements and integrations. Please run `cargo fmt --all -- --check`, `cargo clippy -p cortex-core -p cortex-cli --all-targets -- -D warnings`, `cargo test -p cortex-core -p cortex-cli`, `npm --prefix apps/desktop run build`, and (after building the frontend) `cargo clippy -p cortex-gui -- -D warnings` before opening a PR. By contributing you agree to license your work under MIT.

## License

MIT © Cortex contributors. Cortex is an independent open-source project; **"Cortex" is only a working name** with heavy name collision (e.g. cortex.io). A rename (and trademark check) remains an open launch decision.
