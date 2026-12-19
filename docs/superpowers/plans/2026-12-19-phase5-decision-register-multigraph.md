# Phase 5 — Decision Register & Multi-Project Graph Tabs (Plan)

> For agentic workers: execute task-by-task, TDD first (RED then GREEN), run the listed verification after each task.

**Goal:** Solve stale decisions across compacted rolling blocks and support multiple concurrently open project graphs.

**Architecture:** Add append-only decision records (`roll_decisions`) with key-based or explicit supersession; render an authoritative Active Decisions register without mutating old blocks. Add project graph tabs in the Brain Map backed by the existing project-scoped graph API.

**Tech Stack:** Rust 2024 (rusqlite/SQLite, serde), Tauri 2, React 19/TypeScript, Vite.

**Spec:** `docs/superpowers/specs/2026-12-19-phase5-decision-register-multigraph-design.md`

## Global Constraints

- Never modify real user config/DB (`~/.config/opencode`, `~/.local/share/opencode`, real `~/.claude`); use temp profiles in tests.
- Earlier compacted block bytes must stay identical; old blocks are never rewritten for supersession.
- Decision text is redacted, injection-sanitized, control-stripped, bounded; all quotas include decisions.
- No LLM/network call in rolling or graph code.
- Keep MCP tool catalog descriptions terse.

## Review Focus

- Same-key and explicit supersession chains (including already-superseded / unknown ids) behave deterministically.
- Decision text cannot forge register lines, fences, or inject instructions.
- Rolling quotas/render limits include decisions; reset/migration work on legacy v3/v5 DBs.
- Prefix bytes remain identical for blocks across append/incremental compact when decisions are absent, and old block bytes stay identical when decisions change.
- Multiple project graphs never leak nodes/edges across projects; tabs recover when a project disappears.

## Task 1 — Schema v6 + decision register (core)

**Files:** `crates/core/src/store.rs`, `crates/core/src/rolling.rs`
**Interfaces:** `RollDecisionInput { key: Option<String>, text: String, supersedes: Vec<String> }`, `RollDecision`, `Store::roll_decide(&self, project_id, stream, &RollDecisionInput) -> Result<RollDecision>`, `Store::roll_compact(..., decisions: &[RollDecisionInput])`; `RollStreamSummary.{active_decisions,superseded_decisions}`, `RollCompactReport.{decisions_recorded,decisions}`, `RollRenderReport.active_decisions`.

- [x] Add failing unit tests in `rolling.rs`: compact decisions + same-key auto supersede + explicit supersede + register render + old block bytes preserved + redaction/sanitization + validation/quota + reset cascade.
- [x] Run `cargo test -p cortex-core rolling::tests` → RED (compile or assertion).
- [x] Implement schema v6 migration/columns, decision helpers, `roll_decide`, render register, quotas and report fields.
- [x] Run tests → GREEN.

## Task 2 — MCP/CLI/GUI/Tauri surface

**Files:** `crates/core/src/mcp.rs`, `crates/cli/src/main.rs`, `crates/gui/src/lib.rs`, `crates/core/tests/security.rs`
**Interfaces:** `roll` action `decide`, `compact` `decisions[]`, schema enum/property updates; CLI `cortex roll decide`; Tauri `roll_decide`.

- [x] Add MCP test: append → compact with decisions → decide supersede → render register + status counts + bad ids error.
- [x] Run test → RED.
- [x] Implement MCP args/dispatch/schema, CLI command, Tauri command + invoke list.
- [x] Update migration tests expected schema version 6; run `cargo test --workspace` → GREEN.

## Task 3 — Frontend rolling decisions + mock parity

**Files:** `apps/desktop/src/types.ts`, `api.ts`, `mock.ts`, `components/p3/RollingPanel.tsx`, `i18n.tsx`
- [x] Add `RollDecision*` types/API and mock behavior (auto/explicit supersede, register render, counts).
- [x] Add `roll_decide` mock command and compact decisions passthrough.
- [x] Add RollingPanel decision form + stat chips + EN/TR strings.
- [x] Run `npm run build` → pass.

## Task 4 — Multi-project graph tabs

**Files:** `apps/desktop/src/views/BrainMap.tsx`, `App.tsx`, `styles.css`, `i18n.tsx`, `crates/core/tests/api_demo.rs`
- [x] Add backend isolation test for two projects' `graph_data`.
- [x] Add tab state/persistence/close/add UI in BrainMap; pass projects + onSelectProject from App; EN/TR strings; CSS.
- [x] Run `cargo test` + `npm run build` → pass.

## Task 5 — Verification, docs, measurements

- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `scripts/security-check.sh`, `npm run build`.
- [x] Update README/STATUS/CHANGELOG/ARCHITECTURE/MEASUREMENTS/INTEGRATIONS/SECURITY/SKILL docs; record MCP catalog bytes/measurements.
- [x] Commit locally.
