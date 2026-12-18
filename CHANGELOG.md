# Changelog

All notable changes to Cortex (working title) are documented here. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning follows SemVer once v1.0 is reached.

## [0.1.0] — 2026-12-18

First working prototype: local-first brain for vibe coders (Rust core + MCP stdio server + CLI + skill + optional Tauri 2 desktop GUI).

### Added — core (`cortex-core`)
- SQLite WAL database (schema v2) with projects, nodes, FTS5, embeddings, edges, checkpoints, checkpoint files/skipped paths, verifications, context packs and pack items.
- 10 memory kinds (`fact`, `decision`, `dead_end`, `file`, `symbol`, `source`, `claim`, `idea`, `task`, `note`) with kind-specific statuses and defaults.
- **Truth by construction:** `verified`/`derived` requires a valid `http(s)` `source_url` or trusted evidence (`verified`, `derived`, `accepted`, `confirmed`, `retrieved`, `current`); hypotheses cannot verify claims; verified content edits require explicit re-verification; deduplicated re-remember can promote a hypothesis and never silently downgrades a verified node.
- Offline 384-d signed feature-hash embeddings (words + character 4-grams), hybrid FTS5 BM25 + vector search with project-scoped SQL, deterministic semantic `similar_to` edges, dedupe by content hash.
- Context Pack Builder: hybrid scoring with kind/status priors and focus-file boosts, six budgeted sections (300–8000 token estimate; default 1200), forced dead-end retention, provenance/truth labels, best-effort instruction-like text neutralisation, pack analytics + naive baseline, SQLite persistence in one transaction.
- Checkpoints: gitignore-aware walker, zstd + BLAKE3 content-addressed blobs, 50k files / 2 MiB limits, Unix mode capture/restore, skipped-large-path protection (`checkpoint_skipped_files`), recovery snapshot before rollback, new-file removal with truncation/large-file guards, BLAKE3 + size verification, blob integrity test.
- Verification ledger with auto-rollback on fail/error; partial rollbacks are reported as `INCOMPLETE` with `auto_reverted=false`; errors/warnings/skipped persisted in summary.
- Hygiene: read-only scan for junk, suspected secrets (shared redactor), sensitive un-ignored files, untracked files (`git status` with `core.fsmonitor=false`), honest truncation flags; safe junk clean that skips git-tracked files and reports real counts.
- Secret redaction for memory, task text, verification name/command/notes, checkpoint labels and scan previews: PEM/PGP/half keys, provider tokens (`sk-`, `sk_live_`, `rk_live_`, `gsk_`, `xai-`, `hf_`, `npm_`, `glpat-`, `dop_v1_`, `pplx-`, `AGE-SECRET-KEY-`), GitHub/AWS/Slack/Google tokens, JWTs, URL-embedded passwords, environment-style and generic credential assignments with placeholder/code guards.
- Hardened data/filesystem handling: `CORTEX_HOME` data dir 0700/0600 (including WAL/SHM best effort), symlinked data root/DB/WAL/SHM refused, workspace equal to data root refused, dot-dot/sibling-prefix path escapes rejected, Windows drive/reserved/ADS checks, schema version guard, never fall back to current directory for data.
- OpenCode integration: comment-preserving JSONC CST merge; `opencode.jsonc`/`opencode.json`/`OPENCODE_CONFIG`/`OPENCODE_CONFIG_DIR` discovery; existing custom `cortex` entry untouched; atomic 0600 writes + unique 0600 backups only on change; lock file; symlink targets refused; idempotent apply/revoke; skill install/refresh only on content change; copy-ready snippets for Claude Code, Cursor, Codex.
- MCP stdio server (newline-delimited JSON-RPC 2.0): 7 compact tools (`context_pack`, `remember`, `search`, `link`, `checkpoint`, `verify`, `hygiene`), `cortex://protocol` resource, 4 MiB line bound, `deny_unknown_fields`, per-field limits, protocol allowlist (2025-11-25 default; 2025-06-18/2025-03-26/2024-11-05), action hints, neutralised untrusted output.
- CLI `cortex`: `init`, `integrate [--apply|--revoke|list]`, `mcp`, `status`, `remember`, `update`, `forget --yes`, `search`, `pack`, `checkpoint {create,list,rollback}`, `verify`, `hygiene {scan,clean --yes}`, `skill {show,export}`, `doctor`, `eval`, `demo`.
- Built-in bilingual (EN+TR) retrieval evaluation (`cortex eval`) and deterministic demo workspace/graph (`cortex demo`: 44 nodes, 66 edges).
- Compact agent skill `skills/cortex/SKILL.md` (~35–50-token description; body loaded on demand).

### Added — desktop GUI (`cortex-gui` + `apps/desktop`)
- Tauri 2 backend with 24 validated async commands running on `spawn_blocking`; minimal `core:default` capability; no shell/fs/http plugins; strict production CSP; embedded assets with `tauri/custom-protocol`.
- React 19 + TypeScript + raw Three.js frontend: Overview, Brain Map (3D procedural brain silhouette, instanced glowing neurons, explicit/semantic synapses, labels, filters, search, inspector), Context Lab, Truth Ledger, Checkpoints & Verifications, Workspace Hygiene, Connect, Settings, Onboarding, Add Memory modal, command palette (Cmd/Ctrl+K), toasts, confirm modals.
- English default + Turkish UI, reduced-motion awareness, keyboard/focus states, demo browser mock lazy-loaded only in development (`VITE_CORTEX_MOCK=1` for explicit preview) and excluded from production bundles.
- Documentation with screenshots, architecture, security/threat model, integrations, measurements and roadmap; CI workflow (fmt, clippy, tests, frontend build, cargo audit); MIT license.

### Security
- Independent source/claim audit (A1), architecture/security/code audit (A2) and product/UX coverage audit (A3) reports in ``; Phase 1 findings fixed where feasible with regression tests. `cargo audit` reports 0 known vulnerabilities (8 transitive warnings in the Tauri/GTK stack remain and are tracked).
- Known limitations documented in `docs/SECURITY.md`: no at-rest encryption yet, residual same-user symlink TOCTOU (openat2/cap-std planned), best-effort prompt-injection/secret heuristics, MCP 2026-07-28/rmcp not yet implemented, `style-src 'unsafe-inline'` needed by current UI, no packaging/signing yet, “Cortex” is a working name with name collision and must be renamed before public launch.

### Not yet included (roadmap)
- Read ledger/read gate, OpenCode V2 plugin, token receipt/cost dashboard, source verifier/contradiction radar, ideation board/graveyard, 2D/List accessible graph view, node edit/delete UI, at-rest encryption, blob GC, export/import/backup, `openat2`/cap-std hardening, `rmcp` + MCP 2026-07-28, neural embedding provider (model2vec/ONNX), 10k/100k benchmarks, Team/Coordination Layer + Review Board, Quality/Reasoning engines, packaging/signed auto-updates.
