# Cortex — the local-first brain for vibe coders

> **Remember once. Show only what matters. Never build on a failed step.**
>
> Cortex is a local Rust core (MCP server + CLI + skill) and an optional 3D brain-map desktop GUI that plug into OpenCode, Claude Code, Cursor, Codex and any MCP-capable agent — so you can keep code quality, reasoning, research quality and factual accuracy high while cutting wasted tokens, repeated work and cost.

Cortex stores project knowledge in a local SQLite graph with offline embeddings, builds token-budgeted **context packs** for each task, enforces **truth by construction** (a `verified` claim needs evidence), snapshots the workspace with a **checkpoint** before risky edits and **auto-rolls back** failed steps, and keeps an eye on junk files and leaked secrets. No cloud account, no telemetry, no daemon to babysit.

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

*Captured from the desktop frontend's browser-development mode with the built-in demo workspace (mock bridge); the same views call the local Rust core inside Tauri.*

---

## Why Cortex?

AI coding agents forget what they learned yesterday, re-read the same files, confidently assert unverified things, pile fixes on top of broken attempts and leave junk behind. Existing skills often try to fix one symptom with a long prompt that costs tokens on every request. Cortex takes the opposite approach: **a small local engine + seven terse tools + one lazily-loaded skill**.

| Problem | What Cortex does |
|---|---|
| Repeats work, forgets decisions and dead ends | Persistent local knowledge graph (`fact`, `decision`, `dead_end`, `file`, `source`, `claim`, `idea`, `task`, `note`) with hybrid FTS5 + offline vector search and explicit edges (`supports`, `contradicts`, `derived_from`, `supersedes`, `dead_end_for`, …). |
| Sends everything to the model "just in case" | `context_pack` builds a budgeted, provenance-tagged pack for the current task: facts & verified claims, decisions, dead ends, relevant files/symbols, hypotheses, ideas. Each item keeps its node id and source. |
| Hallucinations presented as facts | Truth by construction: `verified` / `derived` nodes require a `source_url` or `evidence_ids`; the write is rejected otherwise. Claims default to `hypothesis`; unverified items are labelled in packs; contradictions are explicit edges. |
| Failed attempts compound | `checkpoint` snapshots the workspace into zstd-compressed, content-addressed blobs under the app data dir (nothing is written into your repo). `verify` records checks and, on `fail`/`error` with a `checkpoint_id`, **auto-restores** the checkpoint and removes files created after it. Rollback itself creates a recovery snapshot first, so it is reversible. |
| Junk files & leaked secrets | `hygiene` scans for swap/temp/OS-metadata files, suspected secrets, sensitive files that are not git-ignored and untracked files. `clean` deletes only high-confidence junk files. Secrets are redacted before anything is stored. |
| Token-heavy skills and tool catalogs | 7 compact MCP tools (tools/list = 4,170 bytes JSON; ~952 o200k tokens / ~1.04K chars/4 estimate; marginal ~2–9 tokens per request in OpenCode's Code Mode catalog per independent R17 live check) + one skill with a ~35–50-token description. No bloated rules injected on every request. |
| GUI hunting | The desktop app puts the brain map first, with a global search, click-to-explain inspector, context lab, truth ledger and one-click OpenCode connect. |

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

### 3. Connect OpenCode (one command, with backup)
```bash
cortex integrate opencode            # preview the diff
cortex integrate opencode --apply    # merge MCP server + install skill (backup first)
```
- Finds your OpenCode config (`OPENCODE_CONFIG`, `OPENCODE_CONFIG_DIR`, then `opencode.jsonc` or `opencode.json` in `~/.config/opencode`) and adds `mcp.servers.cortex` = `{ "type": "local", "command": ["cortex", "mcp"] }` with a comment-preserving CST edit. If the config changes, a timestamped `.bak-cortex-*` backup is written first; other settings and comments are untouched, and an existing customised `cortex` entry is left untouched.
- Installs the compact skill at `~/.config/opencode/skills/cortex/SKILL.md`.
- Restart OpenCode or open a new session. Make sure the OpenCode agent you use allows the `cortex` skill (e.g. add `{ "action": "skill", "resource": "cortex", "effect": "allow" }` to its `permissions`).
- If `cortex` is not on OpenCode's `PATH`, set `CORTEX_BIN=/absolute/path/to/cortex` before `cortex integrate opencode --apply`, or edit the `command` array in the config.

**Other hosts:** run `cortex integrate list` for copy-ready commands/snippets for Claude Code, Cursor and Codex CLI. `cortex integrate opencode --revoke` removes the entry and skill safely.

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

## MCP tools (7, terse on purpose)

| Tool | Purpose |
|---|---|
| `context_pack` | Build a token-budgeted, source-tagged pack for a task: facts & verified claims, decisions, dead ends, relevant files/symbols, hypotheses, ideas. Start every task here. |
| `remember` | Save durable knowledge (`fact`, `decision`, `dead_end`, `file`, `symbol`, `source`, `claim`, `idea`, `task`, `note`). Deduplicates; redacts secrets; links evidence/contradictions; adds semantic similarity edges. `verified`/`derived` requires a `source_url` or `evidence_ids`. |
| `search` | Hybrid FTS5 BM25 + offline 384-d signed feature-hash vector search; compact hits with ids, file paths and sources. |
| `link` | Explicit edges: `supports`, `contradicts`, `derived_from`, `supersedes`, `references`, `relates_to`, `part_of`, `blocks`, `fixes`, `dead_end_for`, `touches`, `similar_to`. |
| `checkpoint` | `create` / `list` / `rollback` workspace snapshots (respects `.gitignore`; skips symlinks, VCS/build dirs and files > 2 MiB; stores zstd blobs in the data dir). Rollback restores modified/deleted files, removes files created after the checkpoint, and first creates a recovery snapshot so it is reversible. |
| `verify` | Record `pass` / `fail` / `error` for a check (`name`, optional `command`, `notes`, `checkpoint_id`). On fail/error with a checkpoint id, auto-rolls back the checkpoint. |
| `hygiene` | `scan` for junk, suspected secrets, sensitive un-ignored files and untracked files; `clean` deletes only high-confidence junk (swap/temp/OS metadata/patch rejects). |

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
cortex integrate opencode [--apply]      # preview / apply OpenCode MCP + skill
cortex integrate list                    # status + snippets for Claude Code, Cursor, Codex
cortex status                            # project, graph, truth, context savings, safety, DB size
cortex remember --kind fact --title "..." --content "..." --status verified --source-url https://...
cortex update n_... --content "updated text" --status verified   # explicit re-verify required for verified edits
cortex forget n_... --yes                # delete a node (irreversible)
cortex search "wal timeout" --limit 5
cortex pack "fix WAL busy timeout in src/db.rs" --budget 800 --file src/db.rs
cortex checkpoint create "before auth fix"
cortex checkpoint list
cortex checkpoint rollback c_...         # recoverable: creates recovery checkpoint first
cortex verify "unit tests" --result fail --checkpoint c_... --command "cargo test"   # exits 2 on fail/error
cortex hygiene scan                      # exits 2 when suspected secrets are found
cortex hygiene clean --yes               # only high-confidence junk files (skips git-tracked files)
cortex mcp                               # MCP stdio server (auto-detects project from cwd)
cortex doctor                            # sqlite integrity, writable data dir, workspace, link status
cortex skill show                        # print the bundled protocol skill
cortex eval                              # built-in EN+TR retrieval sanity evaluation
cortex demo                              # create/reuse the safe demo project for the GUI
```
Global flags: `--data-dir <dir>` (or `CORTEX_HOME`), `--project-dir <dir>` (or `CORTEX_PROJECT_DIR`). Some commands accept `--json`.

---

## Security & privacy posture (summary)

- **Local-only by design**: no network calls in the core, CLI or GUI; the GUI has no shell/filesystem/HTTP plugins and only narrow, validated Tauri commands via `core:default` capabilities.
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
| MCP `initialize` round-trip | ~3.4 ms |
| MCP `tools/list` payload | 7 tools, 4,170 bytes JSON (~950–1,050 tokens depending on tokenizer; marginal ~2–9 tokens in OpenCode Code Mode catalog per independent R17 live check) |
| `remember` latency (warm) | ~1 ms; `context_pack` ~1.3 ms on small DB |
| Checkpoint create (demo workspace) | <1 ms for 4 tiny files |
| Auto-rollback on failed verify | restored modified/deleted files and removed new files; recovery snapshot created |
| Demo graph | 44 nodes, 66 edges across all 7 brain regions, 1 checkpoint, 7 tools, truth ratio > 0.5 |
| Rust test suite | 49 tests (20 unit + 27 integration + 2 API/demo) + CLI/MCP e2e smoke checks; clippy `-D warnings` clean; `cargo-audit`: 0 known vulnerabilities |
| Desktop GUI | `npm run build` clean; production JS 1.03 MB (gzip 270 KB); Tauri release binary **11 MB** (`--features tauri/custom-protocol`); launched with demo profile, no stderr |

Larger-scale benchmarks and the user's OpenCode A/B plan are tracked in the research folder and `docs/MEASUREMENTS.md`.

---

## Repository layout

```
cortex/
├─ crates/core/        cortex-core: SQLite graph, embeddings, context packs, truth ledger,
│                      checkpoints, hygiene, integrations, MCP stdio, demo seed
├─ crates/cli/         `cortex` binary (init, integrate, mcp, remember, pack, checkpoint, verify, hygiene, doctor)
├─ crates/gui/         Tauri 2 backend (thin validated commands over cortex-core)
├─ apps/desktop/       React 19 + TypeScript + Three.js frontend
├─ skills/cortex/      Compact agent protocol skill (installed by `cortex integrate`)
├─ docs/               Architecture, security/threat model, integrations, measurements, roadmap, screenshots
├─ CHANGELOG.md        v0.1.0 feature and security changelog
└─ .github/workflows/  CI: fmt, clippy, tests, frontend build, cargo-audit, npm audit
```

Research notes, audits and design studies live outside the app repo in `` and `` so code and research never mix.

---

## Roadmap highlights

- **v0.1 (this repo)**: core + CLI + MCP server + skill + OpenCode one-click connect + Tauri brain GUI + truth ledger + checkpoints/auto-rollback + hygiene.
- **v0.2**: optional OpenCode plugin for automatic read ledger/checkpoints, embedding-provider setting (local ONNX / OpenAI-compatible), export/import & encrypted backup, cost/token receipt dashboard from OpenCode's local usage DB (read-only), richer ideation/research flows, 2D accessibility graph fallback, more tests/fuzzing/Kani on path logic.
- **v0.5**: team/audit mode (independent review boards, handoff packs), CI truth bot, plugin/MCP packaging, cross-platform installers, signed auto-updates.
- **v1.0**: stable MCP tool contract + DB migrations, community skill/plugin registry with signing, optional team sync via git (no mandatory cloud).

Detailed architecture and security decisions: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), [`docs/SECURITY.md`](docs/SECURITY.md), [`docs/INTEGRATIONS.md`](docs/INTEGRATIONS.md), [`docs/ROADMAP.md`](docs/ROADMAP.md).

---

## Contributing

Issues and PRs are welcome — especially adversarial tests, path-safety edge cases, retrieval quality evaluations, accessibility improvements and integrations. Please run `cargo fmt --all -- --check`, `cargo clippy -p cortex-core -p cortex-cli --all-targets -- -D warnings`, `cargo test -p cortex-core -p cortex-cli`, `npm --prefix apps/desktop run build`, and (after building the frontend) `cargo clippy -p cortex-gui -- -D warnings` before opening a PR. By contributing you agree to license your work under MIT.

## License

MIT © Cortex contributors. Cortex is an independent open-source project; **"Cortex" is only a working name** with heavy name collision (e.g. cortex.io). Rename before a public launch — shortlisted candidates from the naming research are Mnemlo, Engramloom and Gliara (not legal advice; run a trademark check first).
