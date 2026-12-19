# Cortex Phase 6 Plan — Trust, Speed, Signal, Ecosystem Techniques

**Date:** 2026-12-19 · **Status:** plan for approval (no product code changed in this round)
**Inputs:** live OpenCode integration test, real self-use session (`tools.cortex.*` + raw MCP), 4 audit agents (usage, product, security, performance), 5 web-research agents (A compression/caching, B memory/retrieval/code context, C orchestration/safety, D portals/local knowledge, E storage/MCP ecosystem), cortex.io + Petal Labs comparison.
**Research note:** `30-cortexio-ve-petal-labs-karsilastirma.md`, `31-ekosistem-arastirmasi-ve-faz6-sentezi.md`.

## 0. Current baseline (measured / verified)

- OpenCode integration works with `CORTEX_BIN` absolute path + `--project-dir`: live session hot-loaded 12 tools + skill; raw stdio handshake init 3.35 ms, tools/list 0.27 ms / 9,938 B, stderr empty. Real DB migrated v1→v6 (fix `2e6080c`); 5 MCP child processes (~9–16 MB RSS each) spawned for main + 4 subagents.
- Fast core: code index 63–64 files ~300–370 ms (1,169 symbols, 8,110 edges); warm context_pack 6–27 ms; code search 0.5–5.4 ms; roll 0.2–0.6 ms; remember batch 0.84 ms small DB; search 0.17–8.9 ms up to 4k nodes.
- Main problems are **signal quality, honesty, onboarding, and scale cliffs**, not baseline latency:
  - skill suggestions irrelevant (3/3 real packs; 54 skills ~4,366 catalog tokens; 1000 skills add ~7 ms/pack and 43–75 ms first spawn);
  - savings ledger claims 150,961 tokens from gross baselines, zero overhead, unloaded skills, double-counted file reads (~5–20× overstatement); `context_packs.naive_tokens_est` disagrees with ledger;
  - hygiene 78/78 false-positive secrets on this repo (783 tokens, truncated) because redaction regexes also redact/mutilate real code (`tokenize='unicode61…'`, `LAST_PROJECT_KEY`);
  - context_pack snippet ranking puts boilerplate/constants first; empty-memory pack lacks data-only header;
  - decision store split: `roll_decisions` is not read by `context_pack`; superseded decision nodes are still boosted; `verified` accepts any syntactically valid URL without verification;
  - roll lacks actor/session/version (multi-agent last-writer supersession);
  - extractive compact fails on 300-chunk/17k-token tails (>800 default); remember batch-50 @4k nodes = 509 ms (O(N) decode+scan per item); incremental code index re-resolves all edges (48 ms @1000 files); GUI single mutex blocks reads during index/hygiene; BrainMap renders every RAF even idle;
  - `integrate opencode` ignores `--project-dir`, defaults to `cortex` not on PATH, `CORTEX_MCP_ARGS` undocumented; OpenCode cwd `/home/cortex` would bind wrong project; skill installed body is 7,500 B (~1,799 o200k tokens), docs claimed ~3.6 KB.
  - Security: no Critical/High; 4 Low (decision quota projection undercount → render can exceed 120k; unsanitized invalid supersedes echo; symlink parent escape in skill install; raw huge stream echo in decide output).

## 1. Phase 6 principles

1. **Trust before features.** Fix noise, ledger honesty and onboarding before adding surfaces.
2. **Local-first, LLM-free core.** No LLM calls, no provider proxy/ping, no network dependency in core/CLI/GUI.
3. **Measure with paired tasks + real usage.** Estimated vs billed clearly separated; no claimed saving without evidence.
4. **Prefer deterministic, reversible transforms** with inverse checks and fallback over lossy compression.
5. **Host hook/plugin is the missing bridge** — stable prefix/rolling context only pays off if the host actually places/prunes it.
6. **YAGNI:** do not clone cortex.io/Headroom/frameworks; borrow small, proven mechanisms.

## 2. P0 — Do first (one to two sprints)

| # | Item | Concrete changes | Acceptance |
|---|---|---|---|
| P0-1 | **Onboarding + project binding** | `integrate opencode`: honor `--project-dir`; resolve absolute `current_exe()` when `cortex` not on PATH; verify spawn + initialize/tools/list; print actual configured command; support project-level binding/plugin env; document/replace `CORTEX_MCP_ARGS`. Add MCP `roots/list`-based project detection when host provides workspace root (fallback cwd, explicit flag wins, reject ambiguous roots). | Clean isolated HOME + real OpenCode: `integrate --apply` → tools appear → `context_pack` writes to repo project with zero manual env hacks; wrong-project mismatch warned. |
| P0-2 | **Savings ledger honesty** | Single canonical baseline shared by pack row + ledger; baseline = bounded range/summary actually avoided, not whole file; count each file once/task; no `skill_route` savings until a skill body is loaded (label potential otherwise); store estimator (`chars/4`, script factor), basis hash, overhead, gross/net; never clamp negative deltas; zero-baseline/no-op = 0; UI/CLI reconcile. | Audit-profile replay: zero saved events for unused skills; no file counted twice; pack row `naive_tokens_est` == ledger baseline; GUI total == sum of events; no-op = 0. |
| P0-3 | **Skill routing precision + default off** | Set `skills.suggest=false` by default until eval passes; add body keyword index (TF-IDF, no LLM) + RRF; exclude generic tokens; threshold/margin gate (return no card when top1-top2 margin low); cap 2 cards; only record potential; rebuild router tests. | 40-task labeled set: top-3 precision ≥0.70, recall@3 ≥0.90, 0 suggestions on negative tasks; 0 irrelevant cards on Cortex audit tasks; 1000-skill pack overhead <1 ms (cached rows). |
| P0-4 | **Hygiene/redaction de-noise** | Tighten regex (keyword boundary + entropy/context; skip identifier-like values and docs/test fixtures by default with downgrade counters); allowlist/baseline (`cortex:allow secret`), content fingerprint baseline; group findings and cap compact output (≤5 lines); remove mandatory hygiene end-of-task from SKILL.md; keep high-confidence secret recall. | 30 seeded real secret fixtures: 100% recall; Cortex repo scan: 0 false positives, ≤5 lines/≤150 tokens, p95 <300 ms/2k files; no code strings mutilated in roll/remember. |
| P0-5 | **Rolling decisions: quota + security lows** | Exact rendered register length check inside decide/compact tx (count keys/supersedes/fences); sanitize supersedes error echo; normalized stream echo in decide output; symlinked parent check under config root for skill install/revoke; defensive sanitization of legacy decision rows on render. Add regression tests: quota PoC, malformed supersedes, symlink parent, raw stream echo, v5→v6 existing streams, cross-project/stream ids, concurrent decide/compact stress. | PoC no longer bricks render; invalid input error has no control chars; symlinked parent refused; all new tests pass; 15→~21 security/rolling tests. |
| P0-6 | **Context pack quality + truth labels** | Add data-only header to zero-memory pack; rank snippets by relevance/centrality (not focus insertion order), skip trivial constants/modules unless matched, cap 2/file/60 lines, stopword/boundary matching; never render superseded decision as active; include active `roll_decisions` + latest failed verification in pack; label URL-backed-only facts as “sourced” not “verified” unless verification event exists; freshness `verified_at`/STALE warnings. | 20 labeled tasks: snippet precision@5 ≥0.6, zero boilerplate constants at top; superseded decision never active; fake URL cannot show verified; pack includes active decisions + latest failed check; stale citations −50% at ≤5% extra tokens. |

## 3. P1 — High-leverage AI speed, context, multi-agent, host bridge

| # | Item | Borrowed from / how | Acceptance |
|---|---|---|---|
| P1-1 | **OpenCode plugin v0.2 (pinned, fail-open)** | OpenCode V2 hooks: `tool.execute.after` safe squeeze/fold/redact/cap + artifact path marker; `instructions.entry.put` roll render survives compaction; `compaction` hook injects only active decisions/checkpoint IDs (≤100 tok, never override summary); `execute.before` per-turn checkpoint cooldown (timeout fail-open, never auto-rollback); failing-test hint appended to tool result; cache-safe budget reminders appended to tool results. Host plugin hash recorded by doctor; explicit opt-in `integrate --with-plugin`. | 10 scripted sessions: checkpoint before first mutation ≥90%; 100% injected failures get hint + valid checkpoint id; 0 auto rollbacks; p95 hook <150 ms/call; decisions survive 10/10 compactions; duplicate post-compaction reads −30%. |
| P1-2 | **Cortex Squeeze (deterministic reversible)** | New `squeeze.rs` + CLI + artifact CAS: JSON record arrays→TSV header, repeated-line folding, ANSI/CR cleanup, error-first log/test reduction, diff header dedup; per-rule inverse check drops rule on mismatch; never larger than input; original stored content-addressed + retrieval marker (no new MCP tool). Default off in hooks until fixture corpus proves ≥25% token cut on 20 large outputs; fail-open; no 100+ command filters, no ML compressors in core. | 100% byte-exact or JSON-equal inverse on fixtures; errors 100% preserved; p95 <10 ms/10 KB; ≥25% cut on 20 fixtures; 10/10 artifacts retrievable; no schema growth. |
| P1-3 | **Performance cliffs** | Batch remember: load blobs once, blob cosine, one transaction, batch edges (509→~30–60 ms batch-50@4k; single 10→1–2 ms). Cache skill search rows/keywords/embeddings; skip unused catalog token calc; defer auto-scan/root fingerprint (1000 skills overhead 7.2→<1 ms, spawn 75→~2–5 ms). Incremental code edges only changed file/new symbols; set auto-refresh throttle on explicit index; early-walk cap (1-file edit @1000 48→~10 ms). Separate read connection(s) for GUI long scans/index. Script-aware token estimator (TR/ZH conservative; store method/model factor). BrainMap idle/reduced-motion render skip. | Bench thresholds in automated temp-profile bench suite; first-search-after-index ≈ second search; GUI reads unblocked during index; estimator within ±20% on en/tr/zh/code fixtures. |
| P1-4 | **Code brain v2 + retrieval v2** | PageRank repo map seeded by task+focus files (≤1,000 tok) + 1-hop call expansion in `context_pack`; deterministic contextual headers (title/kind/tags/path/parent) for FTS/embeddings + weighted bm25; hybrid v2 RRF (k=60) fusing BM25/vector/1-hop graph/entity instead of fixed weights; optional model2vec/blink-code-16M-int8 shadow re-embed A/B; bitemporal edges/episodes + stale/suppress flags (`schema v7`) with `as_of`; contested conflicts never silent supersede. | Golden set: recall@5 ≥0.95, MRR ≥0.80, multi-hop +10 pts; code map top-10 recall +15%; pack time +≤10 ms; same-day prefix byte-identical; bitemporal as-of tests pass; 0 superseded facts in default packs. |
| P1-5 | **Multi-agent safety + handoff** | Add optional `actor/session/task` on roll chunks/decisions; expected active-version CAS on supersede (stale write conflict); stream-per-agent convention; `handoff` CLI/MCP contract (objective, files allowed, budget limits, evidence required, return format) that passes node/claim IDs + summaries, never raw transcripts; attribution/isolation tests; concurrent stress. | Two concurrent writers never mix attribution; stale supersede returns conflict; handoff 10 tasks: zero raw dumps, 100% carry evidence IDs, budget overrun blocked. |
| P1-6 | **Real eval + usage accounting** | Extend `cortex eval`: 24–32 local fixture tasks with executable checks, replayable traces (masked/hashed), paired A/B on/off, pass^k (k=3), task-paired bootstrap CIs; ≥20 runs/arm for model×harness claims; record provider-billed input/output/cache-read/cache-write when host exposes; label estimated vs billed; failure-test quality checks. | Two baseline runs with task-level CI; one A/B gives paired diff + CI; offline replay 100%; usage within 1% of provider billing on 5 sessions; UI/CLI label clearly. |
| P1-7 | **MCP bridge modernization** | MCP 2026-07-28 dual-stack: `server/discover`, stateless `_meta`, fixed per-connection `tools/list`, `ttlMs`/`cacheScope`, `resultType`, `isError` validation errors, deterministic tool order; output cap analog 25k tok/50k chars with spill-to-archive + retrieve hint; `readOnlyHint` accurate; keep ≤12 tools (or prune unused `ext`/`settings` after measuring host tokens; demote `roll` default-off/experimental until host hook proves savings); fix skill body size/docs mismatch. | No probe errors; zero mid-session catalog changes; 100% synthetic payloads over budget spill+retrieve; fresh `tools/list` size/measurement recorded; skill body ≤900 o200k tokens or docs literal 7.5 KB/1,799 tok. |

## 4. P2 — Later / experiments (only with evidence)

- **Checkpoint v2:** per-turn cooldown snapshots, pre-restore preview (created/modified/deleted+bytes), split restore (`code` / `roll` / `both`), retention/GC, prompt-reinsert hint; never edit-tool-only blind spot or silent conversation loss.
- **Docs/ownership/health:** local `docs_index.rs` (docs/ADR/CHANGELOG/catalog-info/CODEOWNERS/manifests), `doc_refs` drift checks (`cortex docs check`) recall ≥90% precision ≥95%; freshness-aware context_pack; evidence-backed health card (`health.rs`, pass/warn/fail/unknown with evidence IDs, ≤100 ms).
- **Trust Ledger UI / GUI focus:** editable/verifiable truth ledger or remove; one actionable Overview; 5-user setup→pack→edit→verify→rollback test; native Tauri/WebKitGTK smoke + compositing workaround in doctor; 2D/keyboard accessible graph; dispose Three.js resources.
- **Scanner v2 / offline audit import:** gitleaks-style keyword→regex→entropy + content baseline + allowlist; Syft/OSV/cargo-audit offline import with tri-state unknown on stale DB; never live-verify secrets or run package managers.
- **Views / graph hygiene / vault:** declarative `.cortex/views/*.toml` → SQLite 2D table; unresolved links/orphans/backlinks; Obsidian/Basic Memory Markdown interchange with CAS etag + journal/trash (no AGPL code copy).
- **Research spikes only:** model2vec/blink/fastembed A/B; graph-modified embeddings (keep originals); cross-encoder reranker opt-in top-20; sqlite-vec/ANN only beyond ~10k nodes; ast-grep-style structural patterns + canonical hashing; dream-diff candidate queue with GUI approval (never auto-commit); pooled local MCP daemon (Unix socket 0600 + peer UID, per-call project) to cut 5-process ~50 MB; Review Board-lite with deterministic judge.

## 5. Explicit non-goals / do not copy

- No Headroom-style proxy, no generic tool-output ML compressor (Kompress 274 MB), no LLM calls inside core, no provider ping/keep-alive, no cloud connectors/ACL mirroring.
- No blind multi-agent fan-out, no framework dependency, no automatic rollback inside host hooks, no LLM-as-sole-judge evals.
- No whole-repo prompt dumps or line-numbered code memories; no auto-committed “dream” memory; no silent conflict overwrites.
- No per-turn prefix rewriting; cache-aware masking/compaction only at explicit compaction/cold boundaries with billed A/B.
- No ANN/vector index before N/latency threshold; no extra MCP tools/schemas before measuring host token cost.
- Licence hygiene: do not copy glyphdown (noncommercial), Basic Memory (AGPL), llmtrim-core unless licence accepted; prefer permissive/in-house rules.

## 6. Suggested execution order

1. **Sprint 1 (trust):** P0-1 onboarding, P0-2 ledger, P0-3 skill default/precision, P0-4 hygiene/redaction, P0-5 rolling lows, P0-6 pack/truth labels + regression tests/benchmarks.
2. **Sprint 2 (speed + host evidence):** P1-3 perf cliffs, P1-2 Squeeze core, P1-1 OpenCode plugin v0.2, P1-6 eval harness + usage accounting.
3. **Sprint 3 (intelligence):** P1-4 retrieval/code map/bitemporal, P1-5 multi-agent attribution/handoff, P1-7 MCP 2026-07-28 + output spill.
4. **Sprint 4 (later):** P2 items gated by A/B metrics.

## 7. Measurement dashboard to add (so claims stay honest)

- MCP: spawn→init, tools/list bytes/tokens (raw + cl100k + o200k), process count/RSS.
- Task: paired success, pass^3, provider-billed input/output/cache-read/write, tool calls, retries, post-compaction re-reads.
- Pack: precision@5, recall@5/MRR on golden set, stale citation rate, token estimate vs actual.
- Skill router: precision@1/@3, negative-task false suggestions, catalog tokens.
- Hygiene: seeded recall, repo false positives, output tokens, scan ms.
- Rolling: prefix bytes identical, register active/superseded exactness, quota PoC, savings potential vs host-observed.
- GUI: initial JS/gzip, idle RAF/GPU, command p95 under concurrent index.
