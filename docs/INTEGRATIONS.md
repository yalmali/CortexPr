# Integrations

Cortex speaks two universal languages: **MCP (stdio)** and **Agent Skills** (`SKILL.md`), plus managed capture-reminder blocks in the project's `AGENTS.md` and `CLAUDE.md` (written by `cortex integrate <host> --apply`). OpenCode is the primary target, and the CLI also supports `--apply`/`--revoke` for Claude Code, Cursor and Codex CLI (preview first with `cortex integrate <host>`); copy-ready commands/snippets remain available as the manual alternative.

> **Version note:** sections above the "Phase 3 — MCP surface changes & Extension Hub" section describe v0.1 (7 tools, 24 Tauri commands, 49 tests). Phase 3 added the dynamic 11-tool catalog, Extension Hub and 79 tests; Phase 4 added `roll` (up to 12 tools), rolling context/CLI/GUI, schema v5, 104 tests and the security gate (13 adversarial security tests). Phase 5 adds the rolling Active Decisions register (`roll decide`, `compact decisions[]`), schema v6, persistent multi-project Brain Map tabs and 109 tests (15 security). Use the Phase 5 section at the end and `ARCHITECTURE.md` for current behaviour.

## How Cortex attaches to a host

```
Host agent (OpenCode / Claude Code / Cursor / Codex / ...)
   │  spawns stdio child (declared in host MCP config)
   ▼
cortex mcp   ── auto-registers cwd as project (or CORTEX_PROJECT_DIR) ──▶ Cortex core
   │                                                                      │
   │  JSON-RPC 2.0 over stdin/stdout (newline-delimited)                  ├─ SQLite DB
   │  7 tools + resource cortex://protocol                                ├─ blobs/checkpoints
   ▼                                                                      └─ demo/diagnostics
Host model follows the lazily-loaded `cortex` skill protocol
```

- `cortex integrate opencode --apply` writes a project-scoped config and passes `--project-dir <canonical repo root>`, so the active project stays bound to the repo even if the host starts in another cwd; the MCP `initialize` instructions carry a warning when host cwd differs from that bound root. Without `--project-dir`, the active project is the host's working directory (or `CORTEX_PROJECT_DIR`).
- If you use a non-default data directory (`CORTEX_HOME`), set it in the host MCP entry's `environment` so the child process opens the same database. `cortex integrate opencode --apply` does this automatically when `CORTEX_HOME` is set at apply time.
- The integration records the absolute path of the running `cortex` binary (falling back to `cortex` only when no binary can be resolved); override with `CORTEX_BIN=/absolute/path/to/cortex` (validated: must be an existing, regular, non-symlink executable file; apply refuses an invalid value and preview shows the override) or edit the `command` array. `CORTEX_MCP_ARGS` is no longer read.

## Token footprint in the host

_Current R15 footprint, mirroring the current figures gated by `docs_truth` in README/ARCHITECTURE. The v0.1 baseline had 7 tools and 170-byte `instructions`._

| Item | Size | When paid |
|---|---|---|
| MCP `tools/list` (all 14 tools; default 13 with `roll` off, 10 with modules off) | 12,791 bytes JSON ≈ 3,198 tokens (chars/4); 11,191 B with `roll` off; 8,448 B with modules off | Directly only if the host exposes full tool schemas. OpenCode Code Mode instead catalogs MCP tools compactly: R17's live OpenCode 2.5.0/2.6.3 measurement showed only ~9 / ~2 marginal tokens per request. |
| `initialize.instructions` | 458 chars (~115 tokens at chars/4) | Once per MCP session if the host includes it in the system prompt. |
| Skill entry in system prefix | `description` 117 chars (~30 tokens at chars/4; 30–50 in provider tokenizers) | Always (per installed skill; only when `cortex` skill is allowed/visible). |
| Skill body `SKILL.md` | 1,983 bytes (~499 tokens; see `ARCHITECTURE.md` for the gated figure) | Only when the agent loads the skill (progressive disclosure). |
| `cortex://protocol` resource | same as skill body | Only if a client reads the resource explicitly. |
| `context_pack` call | 300–8000 tokens, default 1200; typical focused pack 300–800 | Per task start. Replaces broad exploration reads and repeated memory questions. |

Design choices behind the low footprint: 14 compact tools (7 in the v0.1 baseline) instead of dozens; terse descriptions and schemas; no per-request rule injection; `status` allowed values documented via actionable validation errors rather than a long schema description; one skill with references only if needed.

## Windows support

- Default data dir: `%APPDATA%\cortex` (set `CORTEX_HOME` to override and keep CLI/MCP/GUI on the same database).
- Long-path canonicalisation strips `\\?\` / `\\?\UNC\` prefixes in UTF-16 units, so persisted project paths match ordinary Windows paths; re-opening a project remains stable.
- Directory junctions and symlinks are refused as data roots, skill/config targets, archive members and workspace traversal points; checkpoints/hygiene never descend into them.
- `cortex integrate opencode --apply --revoke` works from PowerShell; use `--plugin` for the pinned OpenCode plugin. New skills/plugin files are written LF so Git `core.autocrlf` checkouts keep the pinned SHA-256.
- `cortex integrate codex` emits TOML-safe escaped strings, so Windows paths with backslashes and spaces can be pasted into `%USERPROFILE%\.codex\config.toml` without breaking TOML escapes. Claude Code commands/snippets use PowerShell quoting and `New-Item` on Windows.
- `cortex doctor` reports a Windows WebView2 note instead of Linux WebKitGTK/bwrap guidance on Windows; Windows mtime fast paths re-verify recent or same-tick edits for provenance staleness and code reindexing.
- The optional OpenCode plugin (v0.4.0) normalizes Windows project paths (case-insensitive, slash/verbatim prefix) so project lookup succeeds regardless of drive-letter casing or separator style.
- Extension-hub helpers (`curl`/`tar`/probe) run hidden (`CREATE_NO_WINDOW`) inside a Windows Job Object that kills the whole process tree on timeout or exit, matching Unix process-group cleanup.
- `cargo test --locked -p cortex-core -p cortex-cli` runs on `windows-latest` in CI in addition to Linux.

## OpenCode

### One-command apply (recommended)

```bash
cortex integrate opencode            # dry-run preview + diff
cortex integrate opencode --apply    # writes config + skill, with backup
cortex integrate opencode --revoke   # removes the cortex entry, skill and project instruction block
```

What `--apply` does:
0. Writes the managed `<!-- cortex:instructions:start --> … <!-- cortex:instructions:end -->` capture-reminder block to the bound project's `AGENTS.md` and `CLAUDE.md` (creating them if missing; existing user content is preserved and backed up as `*.bak-cortex-*`; atomic 0644; symlinked, duplicate, reversed or dangling markers abort before any host config is touched; apply/revoke roll back config/skill/instructions on failure). `--revoke` removes the block (or deletes the file when it only held that block). Preview reports pending instruction changes, backups and marker/symlink errors.
1. Resolves the config path in this order: `$OPENCODE_CONFIG` → project-scoped `<repo>/.opencode/opencode.jsonc|json` or `<repo>/opencode.jsonc|json` (existing file wins; otherwise creates `<repo>/.opencode/opencode.jsonc` with the `$schema` line). Global `$OPENCODE_CONFIG_DIR/opencode.jsonc|json` → `$XDG_CONFIG_HOME/opencode/...` is used only when no project root is bound (e.g. GUI/legacy callers).
2. Parses JSONC with a CST parser, refuses non-object roots, `mcp` or `mcp.servers` that are not objects.
3. Sets `mcp.servers.cortex` to:
   ```jsonc
   "cortex": {
     "type": "local",
     "command": ["/absolute/path/to/cortex", "mcp", "--project-dir", "/canonical/repo/root"]
     // "environment": { "CORTEX_HOME": "/your/custom/data/dir" }  // only when CORTEX_HOME is set
   }
   ```
   It preserves existing comments and other servers (e.g. `headroom`). If `mcp.servers.cortex` already exists (for example disabled, with a custom absolute command path or custom environment), it is **left untouched**; the second apply is a no-op. A warning (never a refusal) is added when the project root is `$HOME` or the host cwd differs from the bound root.
4. If the config changes, creates a timestamped backup `<config>.bak-cortex-<timestamp>` (unique suffix if needed) before writing via an atomic temp file + rename. Files are written with `0600` permissions; symlinked config/skill targets are refused; a lock file prevents concurrent integrate edits.
5. Validates the merged text parses and contains the entry.
6. Installs/refreshes the bundled skill at `<repo>/.opencode/skills/cortex/SKILL.md` (or the global skill path when no project root is bound) only when its content differs (atomic, `0600`). Status and preview text reflect whether the config/skill actually need changes.
7. Spawns the configured command and runs `initialize` + `tools/list` as a self-test; the result (tool count or failure reason) is included in `ApplyOutcome.selfTest` and printed by the CLI.

**Skill visibility:** OpenCode only advertises skills allowed by the active agent's `permissions`. Add the skill to your agent if your config uses an allowlist, for example:
```jsonc
{ "action": "skill", "resource": "cortex", "effect": "allow" }
```
Do not use `cortex integrate` to rewrite agent permissions; keep that decision explicit in your own config.

**MCP 2026-07-28 (R17, 24 Dec 2026):** Cortex answers `server/discover` and requests that carry the revision in `_meta`, next to `initialize` for older clients. The check below was made before that change; it has not been repeated with a live host.

**Live compatibility check (independent R17, OpenCode v2.5.0, isolated HOME):** OpenCode's MCP client probes `server/discover` (2026-07-28); Cortex returns `-32601` and OpenCode immediately falls back to `initialize` with protocol `2025-11-25` **in the same process**, then `tools/list` (7 tools) and `prompts/list` succeed. Optional hardening against future probe changes: add `"protocol": "legacy"` to the `cortex` MCP entry to skip the probe entirely (still supported by OpenCode's config schema).

**Restart / new session:** OpenCode reads MCP servers and skills at startup. Open a new session after applying. Existing sessions keep their cached system prefix (which is good for prompt caching).

**Code Mode:** Keep `codemode` enabled (default). In OpenCode 2.5+ MCP tools appear in the Code Mode catalog; setting `codemode:false` exposes full schemas directly and costs more tokens. `execute` must not be denied on your agent, otherwise MCP/Code Mode tools may be listed directly with their schemas (and cost far more).

**Manual config:** if you prefer editing by hand, merge into `<repo>/.opencode/opencode.jsonc`:
```jsonc
{
  "mcp": {
    "servers": {
      "cortex": { "type": "local", "command": ["/absolute/path/to/cortex", "mcp", "--project-dir", "/absolute/path/to/repo"] }
    }
  }
}
```
and copy `skills/cortex/SKILL.md` (`cortex skill show`) to `<repo>/.opencode/skills/cortex/SKILL.md`.

**Project-level override:** OpenCode project config replaces a server entry of the same name entirely. `cortex integrate opencode --apply` now writes the project config by default so each repo has its own `--project-dir` binding; a project-level entry does not inherit a global one.

**Plugin roadmap:** v0.1 uses MCP + skill so it is host-version resilient. A small optional V2 plugin (v0.2) can add automatic read-ledger hints, pre-edit checkpoints and session summaries without changing the MCP contract. The plugin should be fail-open, no shell/network access, and opt-in.

### Optional hash-pinned plugin (explicit opt-in, P1-3)

```bash
cortex integrate opencode --apply --plugin    # installs config + skill + plugin v0.4.0
cortex integrate opencode --revoke --plugin   # removes all three
```

The plugin is written to `~/.config/opencode/plugins/cortex/` (`index.js` + `manifest.json`, `0600`) only after the embedded source SHA-256 matches the pinned constant. It is fail-open, local-only, read-only against the Cortex SQLite DB (`bun:sqlite`, with a `node:sqlite` fallback for Node harnesses), with **no network and no shell/subprocess**. It resolves the Cortex DB with the same platform rules as `CorePaths` (`CORTEX_HOME`, then `XDG_DATA_HOME/cortex`, Windows `APPDATA\cortex`, macOS `~/Library/Application Support/cortex`, else `~/.local/share/cortex`), and on Windows matches project roots case-insensitively with slash/verbatim-prefix normalization. It maintains a keyed persistent instruction entry `cortex.state` (one-line `remember` reminder + active decisions + latest checkpoint id, ≤100 tokens at chars/4, updated rarely, re-asserted after compaction), and appends one factual failing-check hint with the latest valid checkpoint id in `execute.after` (30s cooldown, never auto-rollback or block). Requires OpenCode 2.6.x V2 plugin API (`@opencode/plugin`); without the flag nothing changes.

### Troubleshooting OpenCode
| Symptom | Likely cause / fix |
|---|---|
| Tools not shown in new session | The entry should contain an absolute `command[0]`; set a validated `CORTEX_BIN` then re-apply, or edit the `command` array. Check `cortex integrate opencode` shows "configured" and its self-test reports tools. |
| Skill missing | Agent permission allowlist hides skills; add `{ "action": "skill", "resource": "cortex", "effect": "allow" }`. Check `<repo>/.opencode/skills/cortex/SKILL.md` (project-scoped applies) exists. |
| Tools are missing after adding a project config | A project-level `cortex` MCP entry replaces the global entry entirely and must repeat all required fields (`type`, `command`). |
| Database not shared with GUI | Both must use the same `CORTEX_HOME` (or default data dir). Because `cortex integrate` leaves an existing `cortex` entry untouched, run `cortex integrate opencode --revoke` then `cortex integrate opencode --apply` with `CORTEX_HOME` exported, or edit the entry's `environment` manually. |
| `cortex` command not found | `cargo install --path crates/cli` installs to `~/.cargo/bin`; ensure it is on PATH or set `CORTEX_BIN`. |
| Config syntax error after manual edit | Restore the `.bak-cortex-*` backup; `--apply` refuses non-object roots and validates the merged result before replacing the file. |

## Capture reminders across hosts (R15)

Cortex repeats one short instruction through every channel an agent actually reads, without adding a tool or telemetry:

- **MCP `initialize` instructions** (server-supplied, host support varies): start with `task`/`context_pack`, record durable findings with `remember` as you work, `capture != belief` (`capture:true` for unverified; verified needs evidence), never store secrets, checkpoint/verify, finish with `task action=finish`, saving only what the code and git do not show.
- **Bundled skill** (`skills/cortex/SKILL.md`): says to write memories as you go, include `file_path`/evidence, and not wait to be asked.
- **Project instruction block**: `cortex integrate <host> --apply` (CLI or GUI Connect, bound project) writes the same reminder into `AGENTS.md` and `CLAUDE.md` with idempotent managed markers, a backup when editing existing content, symlink/dangling-marker refusal and `--revoke` cleanup. Files are 0644 atomic; the block costs ~125 tokens.
- **Claude Code hooks (R17, R18)**: run `cortex hook install --yes` again after an update. R17 added `PreCompact` and the `fork` event; R18 added `PreToolUse`, `PostToolUseFailure` and a wider `PostToolUse`. `cortex status` and `cortex doctor` name outdated entries.
- **Claude Code hooks**: `cortex hook session-start` appends a one-line `remember` reminder to the project brief (existing `hook install` / `--scope project`).
- **OpenCode plugin v0.4.0**: the persistent instruction card (already re-asserted after compaction) always keeps the `Record findings with Cortex remember as you work (capture != belief); finish task.` line and latest checkpoint id while truncating long decisions to the 380-char budget; install with `cortex integrate opencode --apply --plugin`.

## Claude Code

`cortex integrate claude-code --apply` writes `mcpServers.cortex` to `~/.claude.json` (with a backup) and names no project: Claude Code starts the server in the folder it was opened in, and Cortex uses the repository around it. With the official CLI instead:
```bash
claude mcp add --scope user cortex -- cortex mcp
# optional skill for Claude Code:
cortex skill export --target claude-code   # writes ~/.claude/skills/cortex/SKILL.md
```
If you prefer JSON, add under `mcpServers` in `~/.claude.json` (or project `.mcp.json`):
```json
{ "mcpServers": { "cortex": { "command": "cortex", "args": ["mcp"] } } }
```
Set `CORTEX_PROJECT_DIR` in the server env if Claude Code launches MCP outside the project root.

## Cursor

Add to the project's `.cursor/mcp.json`:
```json
{ "mcpServers": { "cortex": { "command": "cortex", "args": ["mcp"] } } }
```
`cortex integrate cursor --apply` writes the project's own `.cursor/mcp.json`; run it once in every project. Cursor runs a server of the user-wide file once for all its windows, so such a server cannot know which project asks ([Cursor forum](https://forum.cursor.com/t/mcp-roots-list-from-a-shared-user-level-stdio-server-returns-another-windows-workspace-folder/179537)). An entry that an older version left in `~/.cursor/mcp.json` is named in the preview, and `--revoke` removes it. The project file holds paths of this computer: keep it out of git if others use the repository.

## Codex CLI

Append to `~/.codex/config.toml`:
```toml
[mcp_servers.cortex]
command = "cortex"
args = ["mcp"]
```
Codex starts the server in the folder of the session, so this one entry serves every project (read in the Codex source on 30 Dec 2026, not tried with Codex itself).

Optional: mention in `AGENTS.md` that the agent should follow the Cortex protocol (one `task` start, one `task` finish that carries the findings and the check result, a checkpoint only before risky edits). Keep that file short — large instruction files cost tokens and research shows mixed benefit.

## Pi coding agent (R18)

```bash
cortex hook install --pi          # preview
cortex hook install --pi --yes    # write (backup first)
cortex hook uninstall --pi --yes
```

This writes `extensions/cortex.js` and an entry in `mcp.json` under `~/.pi/agent` (or `PI_CODING_AGENT_DIR`). The entry uses `exposure: deferred`, so Pi loads the tool descriptions only when they are needed. Checked with Pi 1.11.0 and a local mock model: brief, backup before `rm`, notes and `cortex undo`. Pi offers no place for the PreCompact text.

## Any other MCP host

Configure a local stdio server named `cortex` with command `cortex`, args `["mcp"]`, working directory = project root, env `CORTEX_HOME` only if non-default. Then either install the skill where the host discovers skills, or paste the short protocol (`cortex skill show`) into the host's custom instructions.

Example for Gemini CLI, in `~/.gemini/settings.json` (from its documentation, not tried here):

```json
{ "mcpServers": { "cortex": { "command": "cortex", "args": ["mcp"] } } }
```

## Your own text model

Optional. Cortex contains no model; without one everything works as before. With one, `search`, `code action=search` and the search of the app also find texts that say the same in other words.

1. Start your model program and get a text embedding model in it. Examples: Ollama (`http://localhost:11434`), LM Studio (`http://localhost:1234`), a llama.cpp server started for embeddings (`http://localhost:8080`). Any program with `POST /v1/embeddings` fits.
2. `cortex model connect http://localhost:11434 embeddinggemma`, or Settings → "Your own text model" in the app. Cortex tests the model first and refuses it when it cannot tell related texts from unrelated ones.
3. `cortex model status` shows how much is prepared. The MCP server and the app prepare the rest in the background.

`cortex model off` disconnects it and deletes what was prepared. Without a graphics card, a large project takes some minutes to prepare, once; searches work meanwhile. For a model on another machine of yours, open a tunnel, for example `ssh -L 11434:localhost:11434 that-machine`.

### A model of a provider

Any provider with the common requests of OpenAI (`POST /v1/embeddings`) fits, over `https://` only:

1. `cortex model key https://api.openai.com/v1` asks for your key and does not show it. In the app, enter the address in Settings first; then a field for the key appears below it.
2. `cortex model connect https://api.openai.com/v1 text-embedding-3-small`

The provider then gets the texts of your memories and code, except those marked as secret, and may charge for them. The key is kept in `model-keys.json` in Cortex's data folder, readable by you only, and is sent to that provider only. `cortex model key ADDRESS --remove` forgets it. `CORTEX_MODEL_KEY` in the environment is used when no key is kept.

The chat of the Cortex server has a model of its own, chosen on its page under Server or with `cortex-server model`. From a computer that is connected to the server, `cortex server key` changes the key of its provider.

## Uninstall / cleanup

1. **OpenCode / Claude Code / Cursor / Codex:** `cortex integrate <host> --revoke` (removes the host MCP entry, unmodified bundled skill where applicable, and the project `AGENTS.md`/`CLAUDE.md` managed block, with backups). Preview first with `cortex integrate <host>`.
2. **Delete local data (optional):** remove the data dir (default `~/.local/share/cortex` on Linux; `$CORTEX_HOME` if set; macOS `~/Library/Application Support/cortex`; Windows `%APPDATA%\cortex`). This erases the database, embeddings, memories, checkpoint blobs and demo workspace.
3. **Uninstall binaries:** `cargo uninstall cortex-cli`; delete the GUI binary/Tauri bundle.
4. Nothing is left in your project folders; checkpoints never wrote into your repositories.

---

## Phase 3 — MCP surface changes & Extension Hub

### MCP tool catalog

Cortex Phase 3 served up to **11 tools** (the seven core tools plus `code`, `skill`, `ext` and read-only `settings`); **Phase 4 adds optional `roll`, so the current default is up to 12 tools** (see the Phase 4 section below). With default settings, `code`, `skill` and `ext` are visible when their modules are enabled (all three default on); disabling `code.enabled`, `skills.enabled` or `extensions.enabled` removes the corresponding tool from `tools/list` and makes `tools/call` return JSON-RPC `-32602 "tool not available in current settings"`. Set `tools.dynamic_catalog=false` to always advertise all 12 tools (disabled-module calls still fail validation). In OpenCode Code Mode the marginal per-request cost of Cortex remains tiny; direct-mode hosts pay for the visible schemas only.

- `context_pack` accepts `preview` (no pack/savings rows). With default flags it can return budgeted `## Code Snippets` blocks from focus files / lexical hits, `## Active Decisions` from active rolling decisions and `## Suggested Skills` cards (≤2, margin-gated). Disable suggestions with `skills.suggest=false` or `context.include_skills=false`, and snippets with `context.include_code=false`.
- `remember` accepts `items[]` (up to 50) for one-call batch saves.
- `code` = index/stats/search/read/outline/refs/edit (symbol ids or unique names); `skill` = search/tree/list/load/stats/sync (`load` returns provenance; project/custom scopes marked untrusted); `settings` = list/get (read-only); `ext` = list/describe (read-only); `roll` = append/compact/render/status/rebase/list/expand (raw archived chunks expandable; compact/rebase never lose raw chunks; reset is CLI/GUI only).
- New CLI commands: `settings`, `skills`, `code`, `savings`, `ext`, `optimize` (see `cortex <command> --help`).
- MCP start (best effort): scans host skill folders read-only when `skills.auto_scan` is on; warms local SQLite/FTS/embeddings when `cache.local_prewarm` is on. No network calls and no provider cache pings.

### Rolling context MCP surface (Phase 4, audit-hardened)

`roll` is advertised only when `rolling.enabled` is true (and hidden with `-32602` when disabled/dynamic catalog). Callers append raw chunks, compact **only** the uncompacted tail into an immutable nonce-fenced block (earlier blocks stay byte-identical), render `blocks + Active Decisions register + tail`, and can `expand` any block to retrieve its archived raw chunks. `rebase` merges the block chain into one block and intentionally invalidates the cached prefix. Summaries and chunks are sanitized/escaped and secret-redacted; storage is bounded per project (32 streams, 32 blocks/stream, 8 MiB text) and render is capped at 120,000 chars. **Decisions (Phase 5):** record with `roll decide` (`key`, `text`, `supersedes[]`) or atomically on `compact` with `decisions[]`; reusing an active `key` auto-supersedes it and explicit ids supersede cross-key decisions. Render adds the authoritative `## Active Decisions` register between blocks and tail without rewriting old blocks; superseded decisions stay only in history. Saved-token numbers are **potential** estimates: real provider cache savings require the host to place the stable prefix at a fixed prompt position and prune old turns (host hook/A-B measurement is roadmap, not claimed).

### Extension Hub (Settings → Extensions)

Built-in **DeskDive** integration:

- **What it is:** open-source native desktop-control agent exposing a local MCP stdio server (`deskdive mcp`, 6 desktop tools). Cortex installs it unchanged; it does not reimplement or wrap it.
- **Official source:** `https://github.com/lymvista/DeskDive` (R25 verified; `deskdive.org` is an independent guide, not the official site). Pinned version in this build: **v0.4.0**, license **MIT OR Apache-2.0**.
- **Install from GUI:** Settings → Extensions → **Install** opens a confirmation plan (asset, size, URL, SHA-256, destination, requirements) and runs only after **Run installer**. CLI equivalent: `cortex ext plan deskdive` then `cortex ext install deskdive --yes`.
- **Installer behavior:** downloads the pinned GitHub release archive with `curl` over HTTPS (no shell script/pipe), verifies exact size and SHA-256, extracts only `deskdive` (or `deskdive.exe`) to `CORTEX_HOME/extensions/deskdive/0.4.0/`, probes `deskdive --version` and requires `0.4.0`. If `deskdive` is already on PATH, Cortex reports it as unmanaged and integrates that binary. Optional manual alternative: `cargo install --locked --git https://github.com/lymvista/DeskDive`.
- **Integrate in OpenCode:** Cortex calls the installed binary `mcp --print-config` (falls back to an absolute local stdio entry) and merges `mcp.servers.deskdive` into the OpenCode JSONC config with a backup, lock and no-clobber rule. Restart OpenCode to pick up the new MCP server. **Remove integration** deletes only that entry (with backup).
- **Platforms with pinned hashes in this build:** Linux x86_64, macOS arm64, Windows x86_64. Other platforms get manual instructions (`cargo install ...`), never an unverified download.
- **Health notes from R25:** DeskDive's MCP surface is 6 tools (~3,266 o200k tokens, 75% in `desktop_act`); it exposes no MCP tool annotations and uses initialize-based handshake only. Treat its output as untrusted data. Upstream binaries are not code-signed/notarized; future releases need new pinned hashes. Crystal clear destructive clicks use DeskDive's local physical Confirm gate; Cortex never bypasses it.
- **Custom extensions:** Settings → Extensions → **Add custom MCP** (or `cortex ext add --id ... --entry '<json>'`). Stored entries are validated (local command array or https remote URL) and never executed by Cortex; clicking **Integrate in OpenCode** only merges that entry into `mcp.servers.<id>` with backup. Removing a custom extension requires removing its integration first. Other hosts (Claude Code, Cursor, Codex) are not auto-written yet — copy the merged entry from the extension card.

---

## Phase 4 — Rolling context tool & host usage

Cortex now exposes up to **12 MCP tools**: the previous 11 plus `roll` (off by default since 29 Dec 2026, hidden when `rolling.enabled=false`; hiding removes its ~1,275 bytes from `tools/list`).

- `roll` actions: `append` (chunks[] or single text+kind), `compact` (optional `summary` of ONLY the uncompacted tail; omit for deterministic extractive compaction with `keep_recent_tokens`), `render` (stable prefix + raw tail), `status`, `rebase` (explicit, invalidates prefix once), `list`.
- Intended host loop: append raw tool output/notes during a long session → when tail grows, ask the model to summarize only those tail chunks → `roll compact` with that summary → `roll render` supplies the stable prefix (earlier blocks unchanged) + new tail. This keeps the prefix cacheable across requests. Use `rebase` only if block count grows past `rolling.rebase_after_blocks` (default 8), accepting one cache invalidation.
- CLI equivalents: `cortex roll append|compact|render|status|list|rebase|reset`. GUI: Settings → **Rolling Context** (same flow, mock/dev preview and real Tauri backend).
- Safety: calls never invoke an LLM, secrets in chunks/summaries are redacted, sizes are bounded, streams are project-scoped, reset is CLI/GUI-only. See `docs/ARCHITECTURE.md` Phase 4 and research note R28 for evidence/caveats.

## Phase 5 — active decisions & multi-project notes (19 Dec 2026)

- **MCP `roll` surface:** actions `append|compact|render|status|rebase|list|expand|decide`; `compact` accepts `decisions: [{key?, text, supersedes?: [id]}]` (≤20, recorded in the same IMMEDIATE transaction as the new block; invalid refs roll back). `decide` takes `text` + optional `key`/`supersedes`; stream must exist. Decision ids are `d1, d2, …` per stream; status/list report `decisions=N active/M superseded`.
- **Projects:** every MCP stdio server and CLI invocation remains bound to one project (`CORTEX_PROJECT_DIR`, cwd or `--project-dir`). Run one host session/server per project for concurrent projects; the desktop GUI lists all projects in the same DB and now keeps several project graphs open as tabs (`cortex.openGraphs`), each fetching its own project-scoped graph.
- **CLI:** `cortex roll decide <stream> --key <k> --text <...> [--supersedes d1 ...] [--json]`; `roll status/list` include active/superseded decision counts.
- **Savings honesty unchanged:** decisions are part of the rendered context and consume render budget; `context_roll` saved-token values remain potential until a host prunes/reuses the stable prefix.
