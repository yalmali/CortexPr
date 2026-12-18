# Roadmap

This roadmap combines the v0.1 prototype with the research findings in `` (18 research notes, 3 independent audits with Phase 2 re-audits) and ``. Priorities may change after the independent audits and user feedback. Everything in v0.1 is implemented and tested; later items are plans, not promises.

## v0.1 — Local-first brain for vibe coders (current)

**Core**
- SQLite WAL + FTS5 + offline 384-d signed feature-hash embeddings; projects; dedupe; secret redaction.
- 10 memory kinds with kind-specific statuses; truth-by-construction evidence requirement; explicit contradiction edges; automatic similarity edges.
- Context Pack Builder: 6 budgeted sections, hybrid ranking, focus-file boost, provenance & truth warnings, pack analytics, naive baseline.
- Workspace checkpoints: git-ignore-aware, zstd content-addressed blobs, atomic restore, recovery snapshot, removal of files created after checkpoint, symlink/path protections, size/count limits.
- Verification ledger with **auto-rollback on failed checks**.
- Hygiene: read-only scan (junk, suspected secrets, sensitive un-ignored files, untracked) + safe clean of high-confidence junk.
- MCP stdio server: 7 compact tools, resource `cortex://protocol`, strict argument validation, annotations.
- CLI: `init`, `integrate`, `mcp`, `status`, `remember`, `update`, `forget`, `search`, `pack`, `checkpoint`, `verify`, `hygiene`, `skill`, `doctor`, `eval`, `demo`.
- OpenCode integration: comment-preserving JSONC CST merge, backup, idempotent apply/revoke, skill install; copy-ready snippets for Claude Code/Cursor/Codex.
- Compact skill (~35-token description, lazily loaded body).

**GUI**
- Tauri 2 backend with 24 validated async commands (`spawn_blocking`), `core:default` capability, strict production CSP (`style-src 'unsafe-inline'` still required), embedded assets via `tauri/custom-protocol`; 11 MB release binary verified to launch against a demo profile.
- React 19 + TypeScript + Three.js: 3D brain map with procedural silhouette, instanced neurons, explicit/semantic synapses, bloom, search, filters, inspector; Overview; Context Lab; Truth Ledger; Checkpoints & Verifications; Workspace; Connect (preview/apply/revoke OpenCode); Settings; English + Turkish UI; demo workspace/mock fallback; onboarding.

**Quality/security**
- 49 Rust tests (20 unit + 27 integration + 2 API/demo) + CLI/MCP e2e smoke; clippy `-D warnings`; `cargo audit` 0 known vulnerabilities (8 transitive warnings); independent audits A1–A3 + Phase 2 re-audits; threat model & security docs.

## v0.2 — Depth, speed and trust hardening (next)

**Security & robustness (P0 from audit)**
- Address every Critical/High finding from the independent security audit; add regression tests/property tests for path/manifest/JSONC logic.
- Path safety 2.0: `openat2(RESOLVE_BENEATH)`/`cap-std` on Linux, handle-based checks on Windows; fuzz MCP stdio framing and manifest/JSONC parsers; `cargo-fuzz` + `proptest` in CI.
- Optional at-rest encryption (OS keychain-derived key) for DB + blobs; encrypted portable export/import; blob GC & storage accounting; `VACUUM INTO` backup command.
- Verify production Tauri build (embedded assets/custom-protocol, CSP without `unsafe-inline` for styles where feasible, devCsp separation, signed updater when packaging).
- CI: `cargo audit`, `cargo deny`, `npm audit`, pinned Actions, SBOM, reproducible build notes, cross-platform test matrix.

**Performance & scale**
- Column-projected queries for search/pack (avoid loading all content), prepared-statement caching, batch embeddings for demo/import; async/offloaded Tauri commands (`spawn_blocking` or connection pool) so heavy scans don't block IPC.
- Benchmark suite: 1k/10k/100k node search/context/remember, checkpoint 1k–50k files, GUI graph 1k–10k nodes FPS; optional ANN vector index behind the embedding provider seam.
- Incremental checkpoints (reuse unchanged manifests/blobs, skip hashing unchanged files by size+mtime where safe) and checkpoint retention/GC.

**Agent workflow**
- Optional OpenCode V2 plugin (fail-open, no shell/network): read-ledger hints, pre-edit checkpoint nudge, session-end `remember` summary, context injection via plugin hooks; MCP+skill remains the compatible channel.
- Embedding provider seam: local ONNX/model2vec embedder + OpenAI-compatible endpoint option (opt-in, explicit privacy notice), with evaluation set for retrieval quality.
- Research & ideation flows: source node templates, citation/claim verification helpers, contradiction radar suggestions on new claims, idea scoring/graveyard views, ideation & research prompt pack (progressive disclosure skill references).
- Cost/token receipts: optional read-only import of OpenCode's local SQLite usage DB to show per-project token/cost trends and context-pack savings (no network); configurable budget alerts.
- Auto-context for web research: source extraction, dedupe, stale-source flags; citation checker for URLs.

**GUI & accessibility**
- 2D accessible graph/table view, keyboard-only navigation and focus management, reduced-motion mode, colour-blind palette option, full i18n coverage, RTL-ready layout.
- Brain map polish: timeline replay of memory growth, "why this context" side-by-side in inspector, beliefs diff/contradiction radar, idea radar, task/board view, drag/selection multi-node, label LOD, optional onboarding tour.
- Memory curation: edit/merge/supersede/delete nodes (with audit trail), evidence picker, idea score editor, node export.
- Packaging: Tauri installers (.deb/.AppImage/.dmg/.msi) with signing/notarization docs; GUI auto-launch detection of `cortex` binary; single-instance plugin.

## v0.5 — Team, verification and ecosystem

- **Team / Coordination Layer (7 primitives)**: task graph with lease/ownership, event log + mailbox, evidence ledger (already), Review Board (independent reviewer roles with conflict-of-interest separation and pass/fail verdicts), budget/policy per task, checkpoint/worktree isolation, context pack/handoff contracts. OpenCode remains the executor; GUI becomes a control tower (task canvas, evidence drawer, budget panel, review board).
- **Quality Engine**: R0–R3 risk tiers, T0–T3 verification ladder, mutation testing gate (`cargo-mutants` for Rust repos), property-based tests, SAST integration, three independent reviewers for high-risk diffs, holdout checks, quality scorecard, evidence receipts; Kani/Prusti experiments for Rust safety-critical functions.
- **Reasoning Engine**: task complexity profiler, effort/model router recommendations (low/high/max policies with budgets), state-machine orchestrator hooks, selective self-consistency (K≤3) and verifier-gated sampling, decision ledger + A/B evaluation harness. No blind multi-agent debate by default.
- **Compatibility & distribution**: verified integration tests against OpenCode 2.5/2.6+, Claude Code, Cursor, Codex, Gemini CLI; Homebrew tap, prebuilt release binaries, `install.sh` with checksum verification, skill export targets per host; MCP registry listing; plugin/skill signing.
- **Observability (local)**: OpenTelemetry-compatible local traces/metrics (opt-in, no network), structured event log, session replay in GUI.

## v1.0 — Stable platform

- Stable MCP tool contract (semantic versioning + deprecation policy), stable SQLite migrations with automated upgrade tests from every prior version, stable skill protocol version.
- Signed auto-update channel (opt-in) with rollback; SBOM and reproducible builds per release; security policy + coordinated disclosure + bug bounty (if sustainable).
- Curated registry of compatible skills/MCPs with security review/signatures; no auto-execution of untrusted skills.
- Cross-project/global memory scope (explicit opt-in), team sync via git/CRDT without mandatory cloud, optional self-hosted sync server.
- Evaluation suite published: context pack retrieval quality, token savings on real repos, rollback recovery correctness, truth-ledger consistency, GUI usability (SUS/UMUX-Lite) and accessibility audit.
- Documentation site, tutorials, showcase, contributor guide, RFC process, translations.

## v2.0 — "AI software factory" bets (research)

- Spec-driven end-to-end pipeline with executable specs → tests → implementation → verification receipts → deploy checks, integrated with GUI.
- Continuous learning loop: skill distillation from repeated tasks, learned routing policies, dead-end/degraded-knowledge maintenance, embedding model upgrades without re-embedding storms.
- Multi-agent review boards and simulation environments for high-risk changes; formal-methods-assisted verification for critical modules; sandboxed execution tiers.
- Local-first team brain: portable knowledge graph exports with provenance and signatures, privacy-preserving sharing, optional encrypted sync.
- Deeper IDE/OS presence: LSP/editor integration, browser/visual verifier, mobile companion for capture/review, voice-to-idea capture.

## Explicit non-goals / "do not build" list

- Do not call an LLM inside `context_pack` or memory writes (deterministic core; avoid hidden cost and hallucination).
- Do not auto-install or auto-run third-party skills/MCP servers with ambient permissions.
- Do not require a cloud account, telemetry, or a heavy daemon for core functionality.
- Do not dump raw logs/tool outputs or full chat history into the memory graph.
- Do not select long style prompts/skills (e.g. verbose "caveman" manuals) as the token-saving mechanism; prefer terse rules + deterministic trimming + context selection.
- Do not delete workspace files without a recovery snapshot or outside validated workspace paths.
- Do not default to multi-agent debate/self-consistency on every task; use it selectively when verification is cheap and risk is high.
