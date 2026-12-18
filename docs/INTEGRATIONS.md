# Integrations

Cortex speaks two universal languages: **MCP (stdio)** and **Agent Skills** (`SKILL.md`), plus `AGENTS.md` as an optional pointer for hosts that read it. OpenCode gets a one-command apply because it is the primary target; Claude Code, Cursor and Codex CLI receive copy-ready commands/snippets.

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

- The MCP server is started by the host in the workspace directory, so the active project is the host's working directory. Override with the `CORTEX_PROJECT_DIR` environment variable in the server config.
- If you use a non-default data directory (`CORTEX_HOME`), set it in the host MCP entry's `environment` so the child process opens the same database. `cortex integrate opencode --apply` does this automatically when `CORTEX_HOME` is set at apply time.
- `cortex` must be on the host's `PATH`. If not, set `CORTEX_BIN=/absolute/path/to/cortex` before applying the integration, or edit the `command` array.

## Token footprint in the host

| Item | Size | When paid |
|---|---|---|
| MCP `tools/list` (7 tools: `context_pack`, `remember`, `search`, `link`, `checkpoint`, `verify`, `hygiene`) | 4,170 bytes JSON ≈ 950–1,050 tokens depending on tokenizer (952 in o200k per R17) | Directly only if the host exposes full tool schemas. OpenCode Code Mode instead catalogs MCP tools compactly: R17's live OpenCode 2.5.0/2.6.3 measurement showed only ~9 / ~2 marginal tokens per request. |
| `initialize.instructions` | 170 chars (~45 tokens) | Once per MCP session if the host includes it in the system prompt. |
| Skill entry in system prefix | `description` ~35–50 tokens | Always (per installed skill; only when `cortex` skill is allowed/visible). |
| Skill body `SKILL.md` | ~3.6 KB (~850–930 tokens) | Only when the agent loads the skill (progressive disclosure; R17 measured ~900 o200k tokens). |
| `context://protocol` resource | same as skill body | Only if a client reads the resource explicitly. |
| `context_pack` call | 300–8000 tokens, default 1200; typical focused pack 300–800 | Per task start. Replaces broad exploration reads and repeated memory questions. |

Design choices behind the low footprint: 7 tools instead of dozens; terse descriptions and schemas; no per-request rule injection; `status` allowed values documented via actionable validation errors rather than a long schema description; one skill with references only if needed.

## OpenCode

### One-command apply (recommended)

```bash
cortex integrate opencode            # dry-run preview + diff
cortex integrate opencode --apply    # writes config + skill, with backup
cortex integrate opencode --revoke   # removes only the cortex entry + skill
```

What `--apply` does:
1. Resolves the config path in this order: `$OPENCODE_CONFIG` → `$OPENCODE_CONFIG_DIR/opencode.jsonc|json` → `$XDG_CONFIG_HOME/opencode/opencode.jsonc|json` (or `~/.config/opencode`). Existing `opencode.jsonc` wins, then `opencode.json`; if neither exists it creates `opencode.jsonc` with the `$schema` line.
2. Parses JSONC with a CST parser, refuses non-object roots, `mcp` or `mcp.servers` that are not objects.
3. Sets `mcp.servers.cortex` to:
   ```jsonc
   "cortex": {
     "type": "local",
     "command": ["cortex", "mcp"]
     // "environment": { "CORTEX_HOME": "/your/custom/data/dir" }  // only when CORTEX_HOME is set
   }
   ```
   It preserves existing comments and other servers (e.g. `headroom`). If `mcp.servers.cortex` already exists (for example disabled, with a custom absolute command path or custom environment), it is **left untouched**; the second apply is a no-op.
4. If the config changes, creates a timestamped backup `<config>.bak-cortex-<timestamp>` (unique suffix if needed) before writing via an atomic temp file + rename. Files are written with `0600` permissions; symlinked config/skill targets are refused; a lock file prevents concurrent integrate edits.
5. Validates the merged text parses and contains the entry.
6. Installs/refreshes `~/.config/opencode/skills/cortex/SKILL.md` only when its content differs (atomic, `0600`). Status and preview text reflect whether the config/skill actually need changes.

**Skill visibility:** OpenCode only advertises skills allowed by the active agent's `permissions`. Add the skill to your agent if your config uses an allowlist, for example:
```jsonc
{ "action": "skill", "resource": "cortex", "effect": "allow" }
```
Do not use `cortex integrate` to rewrite agent permissions; keep that decision explicit in your own config.

**Live compatibility check (independent R17, OpenCode v2.5.0, isolated HOME):** OpenCode's MCP client probes `server/discover` (2026-07-28); Cortex returns `-32601` and OpenCode immediately falls back to `initialize` with protocol `2025-11-25` **in the same process**, then `tools/list` (7 tools) and `prompts/list` succeed. Optional hardening against future probe changes: add `"protocol": "legacy"` to the `cortex` MCP entry to skip the probe entirely (still supported by OpenCode's config schema).

**Restart / new session:** OpenCode reads MCP servers and skills at startup. Open a new session after applying. Existing sessions keep their cached system prefix (which is good for prompt caching).

**Code Mode:** Keep `codemode` enabled (default). In OpenCode 2.5+ MCP tools appear in the Code Mode catalog; setting `codemode:false` exposes full schemas directly and costs more tokens. `execute` must not be denied on your agent, otherwise MCP/Code Mode tools may be listed directly with their schemas (and cost far more).

**Manual config:** if you prefer editing by hand, merge:
```jsonc
{
  "mcp": {
    "servers": {
      "cortex": { "type": "local", "command": ["cortex", "mcp"] }
    }
  }
}
```
and copy `skills/cortex/SKILL.md` (`cortex skill show`) to `~/.config/opencode/skills/cortex/SKILL.md`.

**Project-level override:** OpenCode project config (`<repo>/opencode.jsonc`) replaces a server entry of the same name entirely. Use a project-level `mcp.servers.cortex` only if you need project-specific `cwd`/`environment`/command; otherwise keep the global entry.

**Plugin roadmap:** v0.1 uses MCP + skill so it is host-version resilient. A small optional V2 plugin (v0.2) can add automatic read-ledger hints, pre-edit checkpoints and session summaries without changing the MCP contract. The plugin should be fail-open, no shell/network access, and opt-in.

### Troubleshooting OpenCode
| Symptom | Likely cause / fix |
|---|---|
| Tools not shown in new session | `cortex` not on PATH used by the GUI/launcher; set absolute `command[0]` or `CORTEX_BIN` then re-apply. Check `cortex integrate opencode` shows "configured". |
| Skill missing | Agent permission allowlist hides skills; add `{ "action": "skill", "resource": "cortex", "effect": "allow" }`. Check the file exists at `~/.config/opencode/skills/cortex/SKILL.md`. |
| Tools are missing after adding a project config | A project-level `cortex` MCP entry replaces the global entry entirely and must repeat all required fields (`type`, `command`). |
| Database not shared with GUI | Both must use the same `CORTEX_HOME` (or default data dir). Because `cortex integrate` leaves an existing `cortex` entry untouched, run `cortex integrate opencode --revoke` then `cortex integrate opencode --apply` with `CORTEX_HOME` exported, or edit the entry's `environment` manually. |
| `cortex` command not found | `cargo install --path crates/cli` installs to `~/.cargo/bin`; ensure it is on PATH or set `CORTEX_BIN`. |
| Config syntax error after manual edit | Restore the `.bak-cortex-*` backup; `--apply` refuses non-object roots and validates the merged result before replacing the file. |

## Claude Code

Auto-apply is not wired (Claude Code stores MCP config in `~/.claude.json` app state). Use the official CLI, which is safer than editing `~/.claude.json` by hand:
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

Add to `~/.cursor/mcp.json` (or project `.cursor/mcp.json`):
```json
{ "mcpServers": { "cortex": { "command": "cortex", "args": ["mcp"] } } }
```
Cursor usually starts MCP servers in the workspace folder; if not, add `"env": { "CORTEX_PROJECT_DIR": "/abs/path/to/project" }`.

## Codex CLI

Append to `~/.codex/config.toml`:
```toml
[mcp_servers.cortex]
command = "cortex"
args = ["mcp"]
```
Optional: mention in `AGENTS.md` that the agent should follow the Cortex protocol (`context_pack` first, `remember` findings, checkpoint before risky edits, `verify` after checks). Keep that file short — large instruction files cost tokens and research shows mixed benefit.

## Any other MCP host

Configure a local stdio server named `cortex` with command `cortex`, args `["mcp"]`, working directory = project root, env `CORTEX_HOME` only if non-default. Then either install the skill where the host discovers skills, or paste the short protocol (`cortex skill show`) into the host's custom instructions.

## Uninstall / cleanup

1. **OpenCode:** `cortex integrate opencode --revoke` (removes the `mcp.servers.cortex` entry and skill, with a backup). Other hosts: remove the MCP entry/skill manually.
2. **Delete local data (optional):** remove the data dir (default `~/.local/share/cortex` on Linux; `$CORTEX_HOME` if set; macOS `~/Library/Application Support/cortex`; Windows `%APPDATA%\cortex`). This erases the database, embeddings, memories, checkpoint blobs and demo workspace.
3. **Uninstall binaries:** `cargo uninstall cortex-cli`; delete the GUI binary/Tauri bundle.
4. Nothing is left in your project folders; checkpoints never wrote into your repositories.
