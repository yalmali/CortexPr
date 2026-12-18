---
name: cortex
description: Local project memory, context packs, truth ledger, checkpoints and hygiene. Use at the start of coding/research tasks, before retrying failed approaches, or when knowledge must persist across sessions.
---

# Cortex protocol

Cortex is a local MCP server exposing seven tools: `context_pack`, `remember`, `search`, `link`, `checkpoint`, `verify`, `hygiene`. Everything stays on this machine.

## 1. Start with a context pack
- Before exploring, call `context_pack(task="<one-line goal + relevant files>", budget_tokens=1200)`. Read only what it returns; open files listed there only for the lines you need to change.
- Cite node ids like `[n_…]` when you reuse stored knowledge.
- Use `search(query=...)` for a single lookup instead of reading whole directories.

## 2. Truth rules (no hallucination)
- Never present `UNVERIFIED`, `HYPOTHESIS` or `suspected` nodes as facts.
- `verified` / `derived` requires evidence: pass `source_url` (http/https) or `evidence_ids` naming existing source/fact nodes. Prefer primary sources; confirm claims against code, tests or docs.
- When new evidence contradicts an old node, record it with `link(relation="contradicts")` or `remember(contradicts_ids=[...])` instead of silently overwriting.
- If you cannot verify something, store it as `hypothesis` or `unverified` with a confidence value.

## 3. Remember once, never repeat work
- After a durable discovery, call `remember` with the right kind:
  - `fact` (+ `source_url`/`evidence_ids` when verified), `decision` (choice + rationale), `dead_end` (what failed and why), `file` (`file_path` + concise summary), `source` (URL + key excerpt), `claim` (`hypothesis`/`verified` + evidence), `idea` (scores in `meta`), `task`, `note`.
- Before retrying an approach, check dead ends with `search(query="... dead end")`. Never retry a confirmed dead end without new evidence.
- Keep nodes small and focused (usually ≤150 words); put identifiers, paths and facts first. Never store secrets — they are redacted automatically, but do not paste them.

## 4. Safe changes: checkpoint → change → verify → keep or rollback
- Before a risky edit, call `checkpoint(action="create", label="fix <short name>")` and keep the returned checkpoint id.
- Make the smallest edit and run the relevant checks yourself.
- After checks call `verify(name=..., result="pass"|"fail"|"error", checkpoint_id=..., command=..., notes=...)`. On `fail` or `error` with a checkpoint id, Cortex **auto-rolls back** (restores files and removes files created after the checkpoint). Never continue building on a failed step; retry from the rolled-back state.
- On success record the outcome (`decision`/`fact`) and continue. When finished call `hygiene(action="scan")`; use `hygiene(action="clean")` only to delete high-confidence junk files, then report anything unresolved.

## 5. Research and ideation
- Research: store each source first (`kind="source"` with URL + excerpt), then claims linked via `evidence_ids`. Cross-check multiple sources; mark unreachable/paywalled/suspicious sources.
- Ideation: search decisions and dead ends first, generate diverse options, score novelty/impact/feasibility in `meta`, and mark rejected ideas `status="rejected"` with the reason.
- Handoffs to subagents: call `context_pack` for the subagent's narrow task and pass the pack (plus its budget) instead of the whole conversation.

## Budgets
- Default `context_pack` budget 1200 tokens; use 600–1500 for focused tasks, up to 4000 only for broad architecture work. Prefer several narrow packs over one huge pack.
- One purposeful tool call at a time; write one memory node per distinct fact.
