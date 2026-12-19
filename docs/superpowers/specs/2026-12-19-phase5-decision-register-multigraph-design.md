# Phase 5 — Active Decision Register & Multi-Project Graphs (Design)

Date: 2026-12-19 · Status: approved by direct user request (two concrete problems reported)

## Intent

1. **Stale decisions across compacted blocks.** Rolling context keeps earlier compacted blocks byte-identical for prefix caching. If block 1 contains decision A and block 2 contains a later decision B that replaces A, both remain in context and the model can follow the stale one.
2. **Multiple projects, multiple graphs.** A user runs several projects at the same time; each project already has its own SQLite-scoped graph, but the Brain Map showed only the active project and did not keep several project graphs open.

## Goals

- Record decisions explicitly with a topic **key** and/or explicit **supersedes** ids. Reusing an active key auto-supersedes it.
- Keep old rolling blocks immutable (prefix cache preserved); add a deterministic **Active Decisions (authoritative)** register rendered after the compacted blocks and before the tail. Superseded decisions stay only as history.
- Validate, redact, sanitize and bound decision text; include decisions in rolling storage/render quotas; cascade delete on reset.
- Expose decide/compact-decisions via core, MCP (`roll` action `decide`, `decisions[]` on `compact`), CLI (`cortex roll decide`) and Tauri/GUI.
- Brain Map: open project graphs as persistent **tabs**; each tab loads its own project's graph through the existing project-scoped `graph(project)` API; add a backend isolation test.

## Non-goals

- No automatic NLP detection of decisions in free summaries; decisions are explicit structured records.
- No merging of different projects into one graph; graphs stay project-isolated.
- No new provider/cache claims; rolling savings remain potential.

## Decisions

- Schema v6: `roll_streams.next_decision_seq`, `roll_decisions(project_id, stream, seq, key, text, status, supersedes, superseded_by, created_at, updated_at)` with unique partial index on active keys.
- Decision ids are human-readable per stream (`d1`, `d2`, …).
- `supersedes` is stored as a JSON array on the newer decision; older rows get `status='superseded'`, `superseded_by`.
- Render placement: `header + immutable blocks + Active Decisions register + tail` so appending tail chunks keeps the whole preceding block+register prefix cached.
- Text sanitization reuses `redact_secrets` + `clean_roll_text`, then collapses whitespace (single-line decisions), max 2,000 chars; max 20 decisions per call; key slug ≤48 chars `[a-z0-9_.-]`.
- Multi-graph UI: tabs persisted in `localStorage` under `cortex.openGraphs`; closing the active tab selects its neighbour; `+ Graph` lists other projects from `boot.projects`.

## Files

- `crates/core/src/rolling.rs`, `crates/core/src/store.rs`, `crates/core/src/mcp.rs`
- `crates/cli/src/main.rs`, `crates/gui/src/lib.rs`
- `crates/core/tests/security.rs`, `crates/core/tests/api_demo.rs`
- `apps/desktop/src/{App.tsx,api.ts,types.ts,mock.ts,i18n.tsx,styles.css}`, `views/BrainMap.tsx`, `components/p3/RollingPanel.tsx`
- docs/status/changelog/skill updates.
