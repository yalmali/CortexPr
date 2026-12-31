# Cortex OpenCode plugin v0.4.0

A context card is deduplicated after a successful host write. If the host write fails, the next context hook can retry the same card.

Explicit opt-in, fail-open, local-only V2 plugin for OpenCode (verified against the
official `docs/build/plugins/server` V2 API and installed OpenCode 2.6.x; the
published `@opencode/plugin@2.6.6` package was imported in the R5 spike to confirm
`Plugin.define` and hook registration).

Install only with the explicit flag:

```bash
cortex integrate opencode --apply --plugin
```

This writes `index.js` + `manifest.json` (0600) to
`~/.config/opencode/plugins/cortex/` after verifying the pinned SHA-256 hash.
Removing it: `cortex integrate opencode --revoke --plugin` (also removes config/skill).

## Behaviour

- Reads Cortex's local SQLite database **read-only** (`bun:sqlite`, with a
  `node:sqlite` fallback for tests/Node harnesses) for the project matched by
  `ctx.location.directory` / `ctx.location.project.canonical`. On Windows project
  paths are matched case-insensitively and slash-normalized with `\\?\` /
  `\\?\UNC\` prefixes stripped, so OpenCode and Cortex agree regardless of drive
  casing or separator style. The DB location mirrors Cortex's own resolution order:
  `CORTEX_HOME` → `XDG_DATA_HOME/cortex` → (Windows) `APPDATA/cortex` → (macOS)
  `~/Library/Application Support/cortex` → `~/.local/share/cortex`; with no home
  directory the plugin fails open.
- On `session.hook("context")` puts a keyed persistent instruction entry
  `cortex.state` only when it changed: a one-line reminder to record findings with
  `remember` (capture != belief), up to three newest decisions (the rolling register
  first while that module is on) + latest checkpoint id,
  ≤380 chars (≤100 chars/4 tokens).
- On `session.hook("compaction")` re-asserts the same keyed entry (updates rarely)
  and never overrides `event.result` or the summary.
- On `tool.hook("execute.after")` appends one factual hint with the latest valid
  checkpoint id after a failing shell command, at most once per 30s per session.
- There is **no** `execute.before` hook: v0.3.0 removed the dead per-session
  mutation/checkpoint tracking (the map was written but never read); the card
  already carries the latest checkpoint id.

## Privileges / security

- **No network**, **no shell/subprocess**, **no auto-rollback**, **no writes** to the
  Cortex database.
- Plugin absence is safe: host behaviour is unchanged; every hook fails open.
- `cortex doctor` reports the installed plugin state
  (`absent`/`ok`/`tampered`/`partial`) against the pinned hash.
- The plugin source hash is pinned in Cortex (`OPENCODE_PLUGIN_SHA256`) and checked
  before install; `manifest.json` records the same hash.
