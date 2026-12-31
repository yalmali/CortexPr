# Roadmap

This roadmap combines the v0.1 prototype, Phases 3–10 and rounds R7–R21 with the research findings (R01–R35, 42 Phase 6 reports, ecosystem review, independent audits). Everything in v0.1 and the Phase 3–8 sections below is implemented and tested; later items are plans, not promises.

## Next (30 Dec 2026)

The current list. Sections below it are the record of earlier rounds. Counts come from [`MEASUREMENTS.md`](MEASUREMENTS.md), reasons from [`ROADMAP-DECISIONS.md`](ROADMAP-DECISIONS.md) and [`ECOSYSTEM-SURVEY.md`](ECOSYSTEM-SURVEY.md); details of the server and the map are in [`SERVER-EDITION.md`](SERVER-EDITION.md) and [`BRAIN-MAP-V2.md`](BRAIN-MAP-V2.md).

**Rules for every item**

- It is measured against its own purpose. A feature that works against it is a bug, for example a token-saving feature that costs tokens. Governing principle: **most work with the fewest tool calls, lowest cost and fastest latency**.
- No decision and no code before the area and its similar projects have been researched, and the sources are read again when the work starts.
- The computer edition sends nothing out on its own (only the DeskDive installer, started and confirmed by the user, downloads one pinned file), contains no model and has no LLM in `cortex-core`, stores in SQLite, keeps the review queue, 14 MCP tools, 67 Tauri commands and schema v16 unless a round updates code, tests and docs together.
- An unproven behaviour ships switched off.

### 1. Now: the computer edition

Shipped in R20 and R21: import aliases and function references in call links, skipped files named in answers, undo for more commands, removal of old checkpoints with their copies, a build or test that fails behind a pipe is recorded when its output shows the error, `roll` off by default, fewer calls per task, a stricter skill router. See the changelog.

| # | Item | Done when |
|---|---|---|
| 1 | Nearly done: unrelated questions return nothing. On 50 new unrelated questions 1 pack brings a memory, and 50 new answerable questions keep their answer. Questions of one to three words, and an explicit `search`, still follow a single shared word | None of a new set of at least 30 questions brings a memory; the retrieval sets do not drop |
| 2 | Code search ranks definitions first, splits names, prefers likely paths. In R21: right file in the top 8 for 34 of 40 questions about this repository, before 28, but only 24 of 36 (67%) on new questions about three other projects. Weighing rare words and evidence from the whole file was tried and did not raise that number; most misses use other words than the code does. Since R22 a model of the user's own can be connected for exactly these: 30 instead of 23 of 36 (83%) on three other projects, the same questions as before | At least 87% on a new set of 30 questions about other projects |
| 3 | Done (`tests/stable_text.rs`): the text Cortex adds to a session stays byte-stable | A test fails when the same state gives different bytes |
| 4 | Done by documentation and source: Codex follows the session folder, Cursor gets one file per project | Tried once in the real Cursor and Codex, neither is installed here |
| 5 | Done: hygiene explains a finding (`--explain`), can look at changed files only (`--changed`), and its exceptions need a reason and may have an end date | Tests, and no finding on example keys in the docs |
| 6 | Done: a code answer that matched only through its comment shows that comment; a checkpoint says how many copies were new, `cortex status` how much they take | Visible in the command line, MCP and app |
| 7 | Done: "Waiting for you" count in the window title; undo and "later" in the review queue; one action in every empty view; a list of what the agent did; shortcut help; the map usable without dragging | Tests in both languages, and pictures checked by eye |
| 8 | Done: `scripts/measure.sh` and `cortex doctor --json` | The current numbers in the README can be produced again; older rows are marked as records |
| 9 | Done without a new tool (`garbled.rs`): damaged host configs, skill files, source files, shell commands and MCP lines. It found a crash on deeply nested configs, now fixed. `cargo-fuzz`, which steers by coverage, needs a download | 300,000 damaged inputs per test without a crash |
| 10 | Done: Tauri 2.13.1 with patched `glib` (0.22) and `tao` (0.38) | `cargo audit` shows no warning (10 before); the app opened and every page was visited on Linux. Windows and macOS not tried |
| 11 | On hold until the owner has looked at the work: paired test on new tasks | At least 20 tasks, 3 to 5 repeats, not used for tuning (costs model usage) |
| 12 | Built in R22: connect your own text model (Ollama, LM Studio, llama.cpp and others), nothing bundled. Measured with a real one: 15 instead of 4 of 30 questions in other words | Item 2 measured with and without a model; without one nothing changes |

Shipped since: search in documents and settings files, import of Markdown notes with review, Go, usage and earlier sessions, allowed checks, known errors, memories for every project, proposals from lasting instructions, time on the Brain Map.

### 2. Then: the server edition

1. **M0, engine test:** the forged-approval attack on Codex, Qwen Code and OpenCode, and what a summary loses. No code that depends on the engine before it.
2. **Thin server:** Linux first, and a program with an icon also on the server itself (owner's decision, 30 Dec). Built in R22 (`crates/server`): icon, start with the computer, use without a desktop, sign-in by one-time link, revocation, backup and tested restore, two packages with checksums (terminal only, or with the page), commands for everything in the terminal, and chat with a model on the same computer, with the memories of a chosen project, without tools. Next: provider keys, then tools after M0. Linux x86_64 and a browser. One owner, through a tunnel.
3. **File vault,** keyword search first.
4. **Connectors,** read-only.

**Later for the server.** Ideas from a review of similar projects, mainly [Janus](https://github.com/thomasniebler/janus) (31 Dec 2026; ideas only, no code). Four of that review are built: approvals that survive a restart, text that a command fetched, the way back from an update that does not work, and a model of its own for jobs, news and mail. The rest, in the proposed order:

| Idea | What it means here | To settle first |
|---|---|---|
| Use from a phone | The page on the home screen of a phone, a sign when something waits, and approving from there. Today another device needs the Cortex program or an SSH tunnel, and a phone only gets "there is a notice" | How a phone reaches the server safely (own VPN, or a code as for computers). The page is never opened to the internet directly |
| One page "Waiting for you" | Approvals, drafts of mail and proposed jobs in one list, answered there. Today the bell tells of them and they are on separate pages | Nothing; small |
| Jobs that an event starts | A job begins when mail comes or another service sends a signed request, with a filter and a limit for each hour. Today only the clock starts jobs | Strangers can cause the event, so such a job only reads and proposes |
| Writing while an answer runs | A message waits its turn or joins the running work; files and pictures can be added. Today the chat refuses it | What joining means for an action that waits for approval |
| Short notes of long chats | The old part becomes a note of what is open and what is done; the original stays and can be searched. Today old messages are left out | The note never counts as an approval; which model writes it |
| Learn from chats | The server proposes memories, each with the sentence of the owner as evidence, into the review queue. Today it reads memories and writes none | Only sentences of the owner count, never text of strangers |
| Propose skills | The same order of tools three times or more becomes a proposed skill, found without asking a model | How often such a proposal is useful |

### 3. Brain Map

Shipped: real HRA/NIH `3DPX-020960` surface-sampled atlas (GLB SHA-256 `2b9ad5b5…`, 656,268 triangles), one world for memories and code, label levels, occluder and x-ray. Measured: 59.8/59.3 fps on an AMD Radeon and 59.3 fps on WebKitGTK 2.54.6. Since R22 a link names the functions behind it and how it was found, and the links between folders are also a list. Python imports are followed. Open: a macOS measurement, a task test with 5 to 8 people. **Single-corpus rule (user decision):** later phases extend the same files; there is never a second corpus.

### 4. Look

Since 30 Dec 2026 the interface is a native window (`crates/app`, `rust-glass`), with glass drawn on the graphics card. For the earlier interface: dark only, imitation glass (gradients and thin lines). Live blur is limited to three short-lived layers (dialog, command palette, project menu); a test counts them. Native transparency only where the system offers it.

**Not tested:** a live OpenCode session as a daily user, R17 to R21 on Windows and macOS. The extension hub, backup, the OpenCode and Pi plugins, search in old messages and worktree memory passed their tests but were not measured against their purpose.

**Later**

| Idea | Why it waits |
|---|---|
| Installer and directories | Needed just before other people use Cortex; needs a new name first. |
| A model suggested by difficulty | Studies of 2026 (SWE-Router, arXiv 2607.00053) decide after a model has worked for some turns. Cortex does not run the desktop agents and cannot see that. |
| Several reviewers for one change | More reviewers find more and raise more false alarms (arXiv 2505.17928). Needs a trial with paid models first. |
| Code search at 87% without a model | 67% now, 83% with a connected model; weighing rare words and whole files did not help. |
| Cursor, Codex, Windows and macOS in real use | Needs those programs and machines. |
| Editor extension, voice notes | Wait for a wish. Use from a phone is in the list of the server above. |

Decided against: a fixed short card per file (`code outline` gives the same when it is needed, and only then), pointer cards that expire (memories about a changed file are already marked as stale), encrypting the database (see Architecture), sending traces to OpenTelemetry (its names for AI work are still experimental; sessions are shown from local records instead), `cargo-fuzz` (300,000 damaged inputs run in the normal tests).

**Not planned:** graph-first answers or blocking grep, an external graph database, architecture rules, a database map, TOON or TRON output, forcing more tests, an own browser driver, MCP Apps while Claude Code does not support them, tracking which lines an AI wrote, detectors that stop a session, remote desktop as a product.

## Shipped — R19 (working tree, no schema/MCP tool/Tauri command change; 24 Dec 2026)

Every feature was measured against its own purpose, and the tests were checked by breaking the code on purpose: 9 of 16 defects went unnoticed at first. Tool answers now reach Claude Code as text, its entry follows the opened project, the ledger no longer counts guesses as measured, code search finds more, and notes repeat less. Bounded reads and wider redaction closed two security weaknesses. See the changelog.

## Shipped — R18 (working tree, no schema/MCP tool/Tauri command change; 24 Dec 2026)

Undo for destructive shell commands, verification that reads the real output, a budget of five notes per agent, edit notes, code names from prompts in any language, question kinds, evidence and staleness flags on code answers, a fuller session brief, plain summaries, memory lint and protection of human edits, launch checks, guides from npm packages, skill self-test and the Pi extension. See the changelog.

**Deliberately different from the proposals:** the project map groups by folder instead of clustering; reasons in comments become memories only through review; Rust imports are left to the compiler; package guides cover npm only and stay out of the global skill registry; releasing memory when idle was not needed (peak 27 MB measured).

**Why:** files deleted by a shell command could not be brought back, a claimed test pass was recorded without evidence, and agents rewrote code that already existed. What stayed open is under Next.

## Shipped — R17 (working tree, no schema/tool/command change; 24 Dec 2026)

Fixes and improvements from the review of R16: complete rollback of ignored and large files, closed `.git` writes, preview tokens for agent configuration, function-level memory anchors, shared memory across git worktrees, PreCompact recovery text and resume cost warning, `cortex usage --claude`, MCP 2026-07-28 next to older revisions, cross-crate Rust links in the Brain Map, glossary-expanded search. Details: [`CHANGELOG.md`](../CHANGELOG.md).

**Why:** the review found a rollback that lost files and memories that stayed trusted after their code changed. Still open besides the list under Next: a live host check of MCP 2026-07-28.

## Shipped — R7–R16 (Phases 8–10 + local agent workbench + Brain Map code layer and Code Atlas, schema v16; 22 Dec 2026)

**Shipped in R16/R16.1 (no schema/tool/command change):** Brain Map Code Atlas usability after live feedback and prior-art research (external research note `../reports/Kod graf görselleştirme pratikleri.md`, 87 sources; round-2 spec: `docs/superpowers/specs/2026-12-22-code-atlas-round-2.md`). `codeLayout.ts` partitions indexed files into at most 24 folder groups (`partitionCodeFiles`, splitting folders over 12 files; linked groups drift closer and filtering never moves surviving groups) and places them as a deterministic 3D cloud inside the brain volume; selecting a module opens its files in a 3D lobe; selecting a file opens a 1-hop ego lens (users left, dependencies right, 28 strongest neighbours in Selected / all in All, linked memories as satellites above). Both keeps memories inside and code modules on a tilted 3D orbit ring, drawing a `touches` bridge only while a linked memory is selected (also in All; Off hides it) and framing the memory+module pair left of the Inspector. Code/module neurons keep soft halos like memory nodes; code links remain solid non-additive lines with no pulses; the hovered folder/file lights its links in Selected. The hidden mixed list is replaced by a persistent navigator (path search, language chips, collapsible folder modules, basename + language · lines · symbols + degree, memory badges) with an `Off / Selected / All` link-mode control and counts matching the drawn layer; `/` focuses search, Escape backs out of folder focus. `BrainScene` draws clickable 2D labels culled/clamped against measured panel rectangles (navigator/Inspector/dock/hint/header, ≤24 file labels; narrow 1024×768/800×700 checked), uses 18 px screen-space picking with a depth tie-break, solid non-additive code links and no code pulses. Call links are resolved at read time by name with import/language/package evidence (ambiguous names/common methods stay unlinked; test paths and `.pyi` stubs share the index's rules). Tests: Playwright 21/21; `code_graph` 10/10; design/plan docs under `docs/superpowers/` and external research note `../reports/Kod graf görselleştirme pratikleri.md`.

**Shipped in R15 (working tree, no schema/tool/command change):** Brain Map renders every indexed source file as a first-class graph layer — persisted **Memory / Code / Both** switch (default Both), file nodes with language colours and deterministic parietal positions, aggregated file→file call/import edges (resolved symbol calls + relative JS/TS and Rust `crate/self/super` imports), language and path filters, code list rows, `CodeInspector` (symbol outline, outgoing/incoming dependencies, memories linked by `file_path`, jump to Settings→Code), and memory↔file `touches` bridge edges. Agent capture reminders are layered across MCP `initialize` instructions, `SKILL.md` ("write as you go"), Claude Code `SessionStart`, OpenCode plugin v0.3.4's persistent card (reminder + checkpoint fixed, long decisions truncated), and idempotent managed `AGENTS.md`/`CLAUDE.md` blocks installed/removed by `cortex integrate <host> --apply|--revoke` (validated project root, backups, symlink/duplicate/dangling-marker preflight, rollback on failure, GUI passes active project). Research inputs: Sourcetrail / obsidian-code-graph / code-context-graph / GitNexus file-level + drill-down UI patterns; AGENTS.md standard, MCP server instructions guidance, Claude Code hooks `additionalContext`, OpenCode plugin/instructions docs, Basic Memory assistant guide. New tests: `code_graph` (files, calls/imports aggregation, project scoping, caps/shown/total, repeated `super::`, combined payload budget, `includeCode=false`), managed-instruction idempotency/backup/symlink/marker/rollback/preview metadata, CLI integrate files, plugin v0.3.4 tests (12).

**Shipped in R7 (`r7-windows`, schema v11, on top of R6):** multilingual token estimator (`chars/4-tr-script@v3`), embedding v2 (`cortex-hash-v2` + maintenance re-embed), skill router (`skill_route.rs`, BM25F, Turkish→English glossary, shortlist + usage learning schema v11, `evals/skill_routing.jsonl`), Claude Code hooks (`hook install/user-prompt-submit/session-start/post-tool-use`), Windows hardening (Job Object process-tree timeout, hidden consoles, handle identity checks, verbatim paths, `windows-latest` CI), rollback safety (dry-run default, only files created after the checkpoint removed, root/home refusal), same-tick code re-hash, Turkish contraction fix, batched MCP `search`/`code` calls, `skills.suggest` on by default. Philosophy constraints unchanged: local-first, zero telemetry/egress, no LLM in core, SQLite single source, no new network/analytics dependency.

**Shipped in R11–R13 (working tree on top of `b4876ed`, schema v16):** local agent workbench — query-aware/fence-aware snippets, hardened hook file writes, evidence trail + contradiction visibility, structured MCP errors/structured errors, `code action=plan`; `task start|finish`, policy flags (`policy.write_globs`, `policy.rollback_dry_run`, `policy.require_preview`) with preview tokens, `settings action=status|doctor`, Claude Code/Cursor/Codex `integrate --apply/--revoke`, 24-task agent-loop eval harness; guarded `workspace` tool (`tree|grep|apply`, preview default, one atomic checkpoint, `workspace_ops` journal), digest pins for review/evidence (`unpinned`/`stale`), eval coverage ledger + paired cluster bootstrap (roster hashes pinned), and the trigram side-index experiment (v16). 14 compact MCP tools; default catalog 12,911 B / 3,228 tokens. New tests: `r12_mcp_flow`, `r12_flow`, `r13_flow`, `r13_workspace_mcp`, `workspace_tool`, `evidence_pins`, `policy`, `task_flow`, `change_plan`, `integrations_apply`, `agent_loop_eval`, `eval_coverage`, `hook_safety`, `trigram_retrieval`; frozen eval 14/14 and heldout 0.828/0.970 remain.

### Phase 8 — Local product analytics & one-click diagnostics export (implemented in this round, schema v12)

**Why:** Cortex sends no telemetry, so without local evidence we cannot see which machines save tokens, where money is spent, which errors occur and where latency bottlenecks are. The goal is a local, content-free dataset plus a single user-triggered export so friends using the app can hand over one JSON file and development priorities follow real evidence instead of guesses.

**Privacy contract (non-negotiable):** SQLite-only (`diag_counters`, `diag_meta`); no network call or upload code path; **no** memory titles/content, queries, prompts, file paths, project names, URLs, session ids, hostnames, hardware/account identifiers or error-message text; only aggregate daily counters, finite categorical labels, integer millisecond sums and fixed latency buckets; one random local 128-bit `installId` (OS RNG, never derived from machine/account/filesystem); 90-day retention; recording is best-effort and never blocks or fails a user operation; export happens only on explicit user action and writes a local JSON file (mode 0600 where supported).

**What is collected (field-level):**
- **Activity/outcomes per surface** (`mcp` tools + `initialize` client/version label, `cli` command/action, `gui` command, `hook` event): count, outcome (`ok`/`error`/`empty`/`none`/`abstain_*`), categorical `errorKind`, total/max/avg ms and 6 fixed latency buckets (`<10ms`, `<50ms`, `<250ms`, `<1s`, `<5s`, `≥5s`). `mcp` action values are strictly allowlisted; unknown values collapse to `other`.
- **Product value:** savings ledger across all projects in the three honest buckets (`measured-in-process`, `potential`, `observed-billed`, never summed) plus per-category rows and totals; optional read-only aggregate of the host's local OpenCode usage table (`cortex usage` totals, per provider/model tokens + cost/cache hit, reconciliation counts — no paths/messages/sessions) when present.
- **Data profile:** project count; node totals/active and counts by kind/status; edges; embedding models/dims/rows; skills total/enabled/managed/learned-term rows; context-pack totals; checkpoint/verification counts by result and auto-reverts; rolling stream/block/decision counts; code file/symbol/edge counts; extension count; DB bytes.
- **Environment/config:** app version, DB schema version, OS/arch, bool/int feature settings, random `installId`.
- **Errors:** aggregated error counts by surface/name/action/errorKind with last day; no messages.
- **Declared contract in the bundle:** `privacy` object states `localOnly`, `automatedUpload:false`, `containsUserContent:false`, `containsFilePaths:false`, `containsQueries:false`, `containsErrorMessages:false`.

**Export surfaces:** GUI Settings → General → **Export diagnostics file** (one click; writes `~/Downloads/cortex-diagnostics-<UTC stamp>.json`, falling back to `<data>/exports/`, then shows the path with copy button); CLI `cortex diagnostics export [--out <dir|file>] [--json]` and `cortex diagnostics show`. Bundle shape versioned (`kind: "cortex-diagnostics"`, `schemaVersion: 1`).

**Non-goals / anti-goals:** no cloud endpoint or automatic upload, no raw content/query logging, no third-party analytics SDK, no network crate, no hardware/account fingerprinting, no background reporting daemon.

**Verification:** `crates/core/tests/diagnostics.rs` (counter aggregation/buckets/retention, privacy leak scan across content/paths/queries/errors/savings details, private file write, MCP/hook classification), CLI `crates/cli/tests/diagnostics.rs` (export/show, error recording, no overwrite), migration/security tests for schema v12, docs-truth/desktop-gate updated to **64 Tauri commands**.

**Next after Phase 8 (in order):** (1) collect the first friend exports and rank friction by real counters/latencies/errors; (2) land the R7 branch including the Windows onboarding short-path test fix; (3) continue the deferred product backlog below — capture≠belief review queue, rolling decay + lossless stubs, edge-text FTS, code health/named undo, 2D accessible graph/stories, exact-quote verification, TTL task KV, hash-chained ledger mirror, one-way export, prediction calibration; (4) keep trigger-gated Phase 6 P2 items gated; (5) launch prep (packaging/signing, real host automation, Windows/macOS smoke, 5–8 user tests, brand decision).

### Phase 9 — Capture ≠ belief review queue (implemented in this round, schema v13)

**Why:** agent-written memories should not silently become established beliefs. Ecosystem review converged on capture ≠ belief: keep agent captures as candidates, hide them from recall until a human approves with a reason and closed-set evidence, and never silently delete — rejection keeps a tombstone plus an append-only event history.

**Delivered:** schema v13 `review_items` + `review_events` (no row = approved; pending/rejected filtered from search, FTS candidates, context packs, graph/overview/session brief, semantic similarity, stats and evidence checks); `RememberInput.capture` / CLI `cortex remember --capture` / MCP `remember capture:true` / setting `capture.review` (forces MCP writes pending, default off; CLI/GUI human writes stay approved); dedupe preserves existing review state; `review_approve` requires reason (≤500, secret-redacted) + closed-set evidence `test|commit|file|user` + non-empty ref (test name for `test`, ≤300), `review_reject` requires reason; rejected can be re-approved, approved/rejected idempotency guarded; append-only events; MCP has no approve/reject tool (no agent self-approval); CLI `cortex review list|show|approve|reject`; GUI Truth Ledger **Capture review queue** panel (list/select/content/reason/evidence/approve/reject, refreshes graph); Tauri `review_queue`/`review_approve`/`review_reject` → **67 commands**.

**Tests:** `crates/core/tests/review_queue.rs` (4: hidden until approved + visible after; reject tombstone + re-approve; validation/evidence/transitions/pending-as-evidence; MCP capture flag/setting/batch), CLI `crates/cli/tests/review.rs` (end-to-end capture→approve/reject + validation), golden/security schema v13, docs-truth/desktop-gate at 67 commands.

### Phase 10 — Recoverable rolling references and explainable context (schema v14)

- **Recovery and diagnostics:** private, no-clobber SQLite snapshots; backup scope explicitly excludes checkpoint blobs and managed skill files. Rollback reports complete, incomplete, or failed. Shareable diagnostics exclude host usage by default; CLI opt-in returns combined token/message totals only, and MCP client versions are excluded from exports.
- **Rolling:** existing render is still the default. `roll render --budget` prioritizes active decisions and the uncompacted tail and uses archive references for older blocks. New references include a stream generation, survive subsequent `rebase` operations and refuse resolution into a recreated stream. Earlier rebases that discarded block mappings cannot be reconstructed.
- **Context:** Context Lab and `pack --json --explain` report selection signals separately from rendered model context. `check-quote` checks literal text in a memory's local source file and distinguishes missing, ambiguous and unreadable sources from a unique line match. No external fetch or change to memory status is involved.
- **Evaluation:** the frozen fixture and ranking are retained. The separate bilingual cases exercise Turkish case folding, English/Turkish recall, superseded decisions, project scope, file focus and abstention.

In the synthetic `budgeted_archives_are_paged_and_bound_to_the_stream_generation` fixture, the initial render dropped from 714 to 185 estimated tokens (74%, above the 25% initial-view target). Expanding both archived blocks added 590 estimated MCP response tokens, for 775 in total before counting request overhead. This fixture measures local output size, not provider billing or cache reuse.

## Record — R10 rolling recovery, Phase 10 (22 Dec 2026)

**Current shipped state:** R10 (`b4876ed`, schema v14) is on `main`; R11–R13 and R15 are implemented in this working tree (schema v16). The Phase 8–10 sections above and R11–R13/R15 below are shipped. R14 items remain trigger-gated until a real host/user signal exists.

## R11–R16 — Local agent workbench (R11–R13 + R15 + R16 shipped, R14 trigger-gated)

**Goal:** make Cortex a local agent tool that helps an AI finish more work in fewer calls, without giving up zero egress, model-free core, human review, or rollback safety. Status labels: `now` (safe, schema-free), `measured` (needs an evaluation gate), `trigger-gated` (only after a real user/host signal).

### R11 — Agent contract and quick wins (`shipped`, no schema change)

- Query-aware, block/fence-aware snippets for search excerpts and context-pack items; keep ranking and rendered budgets unchanged.
- MCP success contract: parameter descriptions, `title`, `openWorldHint:false`, safe `idempotentHint`, structured errors (`code`, `hint`, `allowed`, `retryable`), and explicit truncation/pagination hints (`truncated`, omitted count, next call). Keep the compact catalog budget measured.
- `code action=plan`: one read-only call returns callers/importers, heuristic test candidates, related decisions/dead ends, file sha and staleness; label lexical edges and heuristic tests honestly.
- Hook hardening: use private atomic writes, symlink refusal, locking and unique backups in `cortex hook install`; share repo-safe git flags in `hooks::git`.
- Evidence trail and contradiction visibility: show approved trusted contradictions/mixed evidence without changing node status; pending/rejected evidence stays hidden and secret-tagged evidence is not exposed.

### R12 — Task loop and control (`shipped`, no schema change unless noted)

- `task start|finish`: start combines project/git summary, budgeted pack, latest checkpoint/verification and pending-review count; finish combines verification record, batch remember (review semantics preserved) and read-only hygiene scan. Each sub-result is reported even if another fails.
- Action policy and preview: `policy.write_globs`, `policy.rollback_dry_run`, `policy.require_preview`; MCP checkpoint rollback gains preview/confirm; reads are unaffected.
- `settings action=status|doctor`: project/workspace health, index staleness, counts and coded issues; repairs remain CLI/GUI-only and preview first.
- Integration UX: `integrate --apply/--revoke` for Claude Code, Cursor and Codex with comment-preserving JSONC/TOML merge, 0600 backup, lock, symlink refusal and MCP self-test; `doctor` reports MCP/hook/skill/plugin state. Four targets only; no universal adapter.
- Agent-loop evaluation harness: 20–30 real tasks; measure task success, tool calls, model turns, host-reported tokens, wall time, errors, approvals and rollback success with fixed seeds and repeated trials.

### R13 — Guarded workspace and evidence pins (`shipped`, schema v15/v16)

- `workspace` tool: ignore-aware `tree`/`grep`; `apply` with create, unique `old_text` replace, rename and delete; preview by default, one atomic checkpoint, path/symlink/data-root checks, index refresh and a no-content `workspace_ops` journal. It must not launch without R12 policy gates.
- Content digest pins for review candidates and `supports` evidence: changed captured content cannot be silently approved; changed evidence no longer counts as trusted support; legacy rows are explicitly `unpinned`; no automatic status promotion.
- Eval coverage ledger and paired cluster bootstrap for the agent/retrieval suites; preserve frozen 14/14 and heldout 0.824/0.970 gates.
- Optional snippet/trigram retrieval experiment behind flags and a new typo/Turkish-suffix/identifier set; `kept=false` if it does not win on pre-registered measures while controlling p95 and DB growth. **Result:** trigram fixture (54 nodes, 38 queries: 32 positives + 6 negatives) Recall@5 0.906→1.000 (+0.094) and MRR 0.760→0.839 (+0.078), frozen 14/14, heldout 0.828/0.970 preserved, negatives 6/6; p95 regressed on the micro fixture (1.54→6.47 ms) and the 10k synthetic release check (18.4→26.2 ms, +43%) with +74% DB growth, so `kept=false`; `retrieval.trigram` stays default-off opt-in and `retrieval.rrf` stays off.

### R15 — Brain Map code layer + agent capture reminders (`shipped`, no schema change)

- **Backend:** `GraphData.code` (`CodeGraphData` + `CodeGraphFile` + `CodeGraphEdge`) in `crates/core/src/api.rs`; `CODE_GRAPH_MAX_FILES = 2,000`, `CODE_GRAPH_MAX_EDGES = 4,000`, hard 1.5 MB `GRAPH_PAYLOAD_BUDGET_BYTES` with deterministic trimming (code edges/files first, then memory edges/nodes if needed; `shown*`/degrees refreshed); `graph_data_with_code`/`graph` optional `includeCode=false`; read-only over `code_files`/`code_symbols`/`code_edges`, explicit `total*`/`shown*` counts and degree across all indexed files; repeated `crate/self/super` imports resolved; unresolved package imports ignored; self-edges dropped; unknown project rejected.
- **Frontend:** persisted Memory/Code/Both layer; debounced language/path filters; code nodes styled by `LANG_COLOR` and dimmer code edges; filter-aware accessible list merging visible memory and code rows; `CodeInspector` calls existing `code_outline` with localized empty state and expandable neighbor lists; linked memories and `touches` bridges when Both; memory search highlights linked files and does not dim the code layer when no file is highlighted; `BrainScene` accepts per-node colour, code-edge layer, throttled hover raycast and optional panel IDs; selection closes when hidden by layer/filter/region; empty/refresh/error states; mock graph/stats parity; EN/TR i18n.
- **Capture reminders:** MCP `initialize` `instructions` (458 chars), `SKILL.md` write-as-you-go wording, `SessionStart` hook reminder, OpenCode plugin v0.3.4 card reminder (fixed reminder/checkpoint lines, truncated decisions), and `AGENTS.md`/`CLAUDE.md` managed blocks written/revoked by `cortex integrate <host> --apply|--revoke` (CLI + validated GUI `project` arg; preview metadata/errors; backups; symlink/duplicate/dangling-marker preflight; 0644 atomic; rollback on failure; revoke works for all four hosts). Capture ≠ belief stays intact; no schema or tool-catalog change (14 tools, 67 Tauri commands).
- **Verification:** `cargo test --locked --workspace`, fmt/clippy/cargo-deny, `npm run build`, Playwright mock specs, release GUI with `tauri/custom-protocol` + live-DB eye check.

### R16 — Brain Map Code Atlas usability (`shipped`, no schema change)

- **Why:** live feedback showed 115 file nodes packed into one parietal ellipsoid with 746 additive edges/pulses, no file labels and a hidden mixed list; the map "showed" files but was not usable for understanding or selection. Prior-art research (external research note `../reports/Kod graf görselleştirme pratikleri.md`) found no mature code graph dumps a whole repo as a node-link hairball; the repeatable pattern is search/tree/list backbone + focused graph lens.
- **Code views:** folder modules (≤24 groups via `partitionCodeFiles`; split >12 files; live repo folder count verified below) in a deterministic 3D cloud inside the brain volume; folder focus (3D file lobe); file ego lens (users left/dependencies right, 28 strongest neighbours by default, all in All, memory satellites above). Both = memory brain + tilted 3D code module orbit; `touches` only when a linked memory is selected (All draws it; Off hides it).
- **True links:** `code_graph_data` resolves calls at read time by name with own-file/import/language evidence (same package breaks ties among several candidates); ambiguous names and common method names remain unlinked; imports resolve deterministically (Rust crate/self/super and relative JS/TS); 5 new `code_graph` tests cover moved symbols, ambiguity, language isolation, import evidence, Python `.pyi` stubs and test paths.
- **Navigator and modes:** persistent folder/file navigator with path search, language chips, language/lines/symbols/degree rows, memory badges, breadcrumbs, `Off / Selected / All` link control (default Selected) and truthful link counts (folder aggregates in overview/Both All; filtered ego neighbours); hover lens draws a hovered folder/file's links; `/` focuses search, Escape backs out; CodeInspector remains the detail surface.
- **Scene:** soft-halo code/module neurons like memory nodes (smaller cores), 2D clickable labels culled against measured navigator/Inspector/dock/hint rectangles (module labels hidden when no free spot, ≤24 file labels), 18 px screen-space picking with depth tie-break, solid non-additive code edges, no code pulses, layer reframe, safe-area pair framing for Both touches; `prefers-reduced-motion` respected; idle frame throttling (15/30 fps still map, 8 fps unfocused).
- **Verification:** Playwright 21/21 (`gui.spec.ts` 11 + `atlas.spec.ts` 10); `code_graph` 10/10; full workspace **406 passed / 0 failed / 1 ignored**; typecheck/build/67-command parity; release GUI live check (numbers updated below), plus a review-queue concurrency race fix verified by 400 repeated runs.

### R14 — Trigger-gated expansion (`trigger-gated`, not started)

- `verify action=run`: human-defined allowlisted checks only, no shell, `checks.enabled=false` by default, bounded/redacted output, timeout/process-tree handling, existing rollback semantics; clearly not a sandbox.
- `search scope=journal|all`/rolling archive FTS after long-session need is measured; include `workspace_ops` to avoid a second migration.
- Optional loopback HTTP daemon and `resource_link`/recall handles only if external clients or large outputs require them. Tool search is not added while the catalog stays compact (currently 14 tools).
- Raw tool-output capture/PostToolUse replacement remains trigger-gated: it conflicts with the dropped-v3 Squeeze/artifact-spill boundary and needs real host token/accuracy evidence. Do not reopen it without a new decision record.

**Explicit non-goals for R11–R15:** arbitrary shell/exec, auto-approve hooks, LLM/network calls in core, raw logs into the memory graph, BUSL/RTK engine code, Open Recursion governance machinery, and savings claims without host-reported or billed evidence.

**Next:** edge-text FTS, code health/named undo, decision timeline using the accessible list, TTL task KV, hash-chained ledger mirror, one-way Markdown/JSON export and prediction calibration. Phase 6 P2 remains trigger-gated. Pilot and release evidence remains separate: real host sessions, cross-platform native smoke, user testing, packaging/signing and brand.

## Record — Phase 6 Plan v4 (19 Dec 2026)

**Authoritative plan:** `docs/PHASE6-PLAN.md` (in the git history up to `0c8d958`) v4 — evidence-based revision after the independent adversarial review of v3 and follow-up checks. Phase 6 v4 supersedes the overlapping items in the “v0.2 (next)” list below where they conflict.

- **P0 — small measured trust fixes (done 19 Dec 2026, commits `3f97d88`…`beb8319` + cleanup; 137 tests):** Git hook suppression (`core.hooksPath`, `--no-optional-locks`) + `.git` symlink check; `hygiene clean` fail-closed and removed from MCP destructive actions; installer env hardening; docs-truth gate (63 Tauri commands, catalog/skill sizes); onboarding absolute binary + `--project-dir` + spawn self-test; honest savings ledger (selected-items baseline, overhead, potential vs measured, no-op=0); context pack truth (active `roll_decisions`, `sourced` vs `verified`, zero-memory header, no imperative footer, `pack_items` cleanup); `skills.suggest=false` + margin gate; split hygiene secret reporter; Turkish `ı/İ` normalization; `cortex backup` (`VACUUM INTO`). See `STATUS.md` for the per-item evidence table.
- **P1 — done 19–20 Dec 2026 (commits `d6c8ebe`…`bdaeb82` + docs; 159 tests):** roll attribution + `expected_active` CAS (schema v7; 8-writer test 1 winner/7 structured conflicts); `tools/list` snapshot at initialize + deterministic catalog hash; hash-pinned fail-open OpenCode V2 plugin (explicit `--apply --plugin`, Bun harness; real two-host-session automation not run); contentless FTS5 + stable `nodes.seq` (schema v8; 10k DB −26.87%, search p95 22.1→14.9 ms); deterministic frozen eval v1 (14 fixtures; original baseline 5/14 exposed semantic-noise + weak-BM25 leakage, post-P1 precision gates now 14/14 with the same fixture hash and Recall@5/MRR 1.0); RRF behind off-by-default flag, A/B 5/14 vs 0/14 → not promoted (post-fix both 14/14, still `kept=false`); desktop release gate (AppManifest 63 + capability + freezePrototype/devCsp + doctor WebKit/bwrap + zero-egress static gate; packaging still P2); CI `--locked` + cargo-deny/zizmor/golden v1/v3/v5/v6/v7 DB fixtures/proptest. See `STATUS.md` for evidence and the maintenance-v2 migration fix found via a live-DB copy. Next is **P2 by trigger only**.
- **P2 — trigger-gated; two triggers opened/fixed 20 Dec 2026 (167 tests):** `usage.v2` implemented as read-only `cortex usage` across OpenCode `session_message` + legacy `message` surfaces (dedupe/conflicts, local price table, cost + session reconciliation; 38-row fixture; live 339 MB snapshot 0.46 s); frozen-eval retrieval gap closed by semantic noise floor + relative BM25 floor (same fixture hash 14/14, RRF still `kept=false`; audit follow-up preserved focus suffix). **Still gated (no trigger):** full bitemporal/conflict truth model (live DB 0 duplicate active roll keys / 0 contradict edges), full CHDP-1 leasing/fencing/handoff (no corruption), MCP 2026-07-28 (host auto-probe falls back to legacy 2025-11-25), graph/ANN/SAG2/cluster/blink retrieval (no positive frozen A/B), dream-diff/forget ladder, portable export manifest, universal host adapter, Squeeze, review/rules plane, packaging distribution.
- **Dropped from v3:** T0–T3 capability registry, tool-definition hash/re-approval, universal `cortex hook` adapter, review/rules + docs link checker, writer-thread architecture, Turkish fold column, five-rung forget ladder, current-year MCP migration, `usage.v2` as P0, Tauri 2.13 bump, `WEBKIT_FORCE_SANDBOX` forcing, “WebKit sandbox default off” claim.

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

## Phase 5 — Active Decision Register & Multi-Project Graph Tabs (implemented in working tree, 19 Dec 2026)

- **Decision supersession (schema v6):** `roll_decisions` ledger + `roll_streams.next_decision_seq`; `roll compact` accepts atomic `decisions[]`; MCP `roll decide`, CLI `cortex roll decide`, Tauri `roll_decide`, GUI form; same-key auto-supersede and explicit `supersedes` ids; authoritative nonce-fenced `## Active Decisions` register rendered between immutable blocks and tail; old block bytes unchanged; sanitization/redaction/quotas/transaction rollback; status/list decision counts; reset cascade, rebase preserves.
- **Multi-project graphs:** persistent Brain Map project tabs (`cortex.openGraphs`), `+ Open graph` menu, accessible close, neighbour selection, project-scoped graph fetching; backend `graph_data` isolation test; mock parity; EN/TR strings.
- **Process/docs:** design + plan under `docs/superpowers/`; prompt comparison / applied Aria expectations in research note R29; 109 tests (15 security), Playwright walkthrough, updated measurements/screenshots (`p5-brain-tabs.png`, `p5-rolling-decisions.png`).
- **Deliberate limits:** decisions are explicit structured records (no free-text NLP detection); graph tabs share the active project and do not persist per-tab camera/view state; no combined cross-project graph; concurrent MCP project work still uses one project-scoped server per host session.

## Phase 4 — Rolling Context, Audit Hardening & Security Gate (implemented in working tree, 19 Dec 2026)

- **Rolling context:** schema v5 `roll_streams`/`roll_chunks`/`roll_blocks`/`roll_archive`; MCP `roll` (append/compact/render/status/rebase/list/expand); CLI `cortex roll`; Tauri 8 commands + GUI Settings → Rolling Context tab (gated by `rolling.enabled`, archive chip, raw expand view, reset recovery); `rolling.*` settings (4 keys; 19 total with `skills.include_project`); immutable nonce-fenced blocks with byte-identical stable prefix, explicit cache-invalidating rebase, default extractive compaction sized to shrink, sanitization/control stripping/line escaping, hash-chain verification, archived raw chunks, per-project quotas and render budget, IMMEDIATE-transaction concurrency, `context_roll` potential-savings events; skill protocol §6; research note R28.
- **Optimization (P4-A fixes):** incremental skill sync with ctime/inode + `--verify` + BLAKE3 load verification + cached embedding model; raw-blob cosine in skill search and memory retrieval + full node fetch only for final candidates; 2 s auto-refresh throttle + no-op edge skip + bulk FTS deletes/rowid join; prewarm aggregate skip on large DBs; rolling list/status SQL aggregates; duplicate indexes dropped; lazy-loaded BrainMap (initial JS ~495 kB); bounded SQLite cache/WAL journal. Measured 400-skill sync 27.7 ms / MCP start 5.9 ms / search 2.0 ms; repo context_pack 3.8 ms (auto-index +0.2 ms), code search 0.5 ms; 4,000-node search 14.3 ms / pack 19.8 ms.
- **Security (P4-B fixes):** 13 adversarial tests + `scripts/security-check.sh` PASS; rolling sanitization/escape/nonce/hash checks; skill cache hash verification; v3/v4→v5 transactional migration + parallel-open race test; rolling quotas; MCP error-echo truncation; `code_fts` trigger/rebuild; redaction shapes (Basic/AccountKey/chained); gated list/reset; project-skill opt-in + provenance/relative paths; extension control-char stripping + ExternalLink hardening; 104 tests total.
- **Product/UX (P4-C fixes):** default extractive works on small tails; non-destructive raw archive + expand; reconciled signed savings ledger with overhead/potential labels; Rolling tab gating/localization/Features ordering/dependency rows; reset auto-selects next stream; action-specific errors; stream normalization; mock parity (redaction/validation/gating/quotas/archive); code symbol names resolve (ambiguous names list ids) or schema wording; custom extension status `registered`; docs drift fixed. Independent P4-A/B/C audits informed these fixes.
- **Deferred after P4:** OpenCode host hook/plugin + provider-billed A/B cache measurement (needed for real prefix savings); MCP 2026-07-28 stateless dual-stack (`server/discover`, `ttlMs`/`cacheScope`, list-changed); ANN/prefilter for memory vectors (still O(N)); cost-aware rebase suggestions; rolling archive search; analytics retention; native Tauri navigation allowlist; semantic/LLM summary option (core stays LLM-free); rolling-stream sync/export; FTS5 contentless & R23 format compression; Go/LSP code support; body-keyword skill routing + 40-task KPI; >200 skill pagination; toast dedupe; automated GUI/CLI tests in CI.

## Phase 3 — Orchestrator Brain (implemented in working tree, 19 Dec 2026; unreleased)

Implemented on top of v0.1 (`cortex/` working tree, not yet committed/tagged/released):
- **Settings & feature flags:** SQLite `settings` table, 14 validated keys, CLI `settings`, GUI Settings → Features with toggles/sliders/reset, real runtime effect in core/MCP; read-only `settings` MCP tool.
- **Dynamic MCP catalog:** 11 tools total (7 core + optional `code`, `skill`, `ext` + always-available read-only `settings`); disabling a module hides its tool from `tools/list` and rejects `tools/call` with `-32602`; `tools.dynamic_catalog` override. Default 11-tool payload 7,785 bytes (~1,947 chars/4 est.); 8-tool payload 5,301 bytes.
- **Skill router & vault:** nested ~20-category taxonomy, frontmatter parser, deterministic keyword+hierarchy+embedding classifier, read-only host scan (54 real skills / 16 categories / ~4,366 catalog tokens on this machine), word-aware hybrid search, compact suggestion cards in `context_pack`, `skill` MCP tool (search/tree/list/load/stats/sync), CLI/GUI management (sync, adopt/restore vault with move-rollback, manual category, enable/disable, body viewer), computed hidden-catalog savings.
- **Code brain:** incremental tree-sitter index (Rust, TS/TSX, JS, Python) with 7 tables/tables' indexes, 1,000 symbols / 6,712 lexical edges over this repo (61 files, 242 ms), MCP `code` (index/stats/search/read/outline/refs/edit), hash-guarded batched edits with automatic checkpoint + atomic writes + reindex, focus/lexical code snippets in `context_pack`, CLI `code`, GUI Settings → Code Brain.
- **Token savings ledger:** `savings_events` with label/counterfactual/baseline/used/overhead/net/value, `record_savings_ex`, summary grouped by category+label, computed static savings, CLI `savings`, GUI Overview Token savings card (explicitly labelled estimates + disclaimer), batch `remember items[]` savings, preview-path no-log fix (`context_pack preview` and GUI preview), honest zero-baseline rule.
- **Extension hub:** SQLite `extensions` + `extension_events`, built-in pinned DeskDive v0.4.0 manifest (official GitHub repo, MIT OR Apache-2.0, per-platform URL/size/SHA-256), confirmed install via HTTPS curl + size/SHA-256 verify + single-member extract + `--version` probe into `CORTEX_HOME/extensions/deskdive/0.4.0/` (no curl|sh, no PATH change), OpenCode JSONC CST merge/remove with backup/no-clobber, custom MCP entry add/validate/remove/enable, read-only `ext` MCP tool, CLI `ext`, GUI Settings → Extensions; R25 DeskDive verification documented (deskdive.org is not official).
- **Storage optimizer:** int8 quantized embedding blob format (389 vs 1,536 bytes per 384-d vector, legacy f32 still decodable), automatic v2→v3 requantization + VACUUM on migration, `optimize_storage` CLI/GUI "Compact storage", test proves >50 KB reclaimed on 120 legacy embeddings.
- **Cache decision:** R26 evaluated; no provider prompt-cache ping implemented. `cache.local_prewarm` (default on) warms SQLite/FTS/embeddings locally at MCP start only.
- **GUI:** Settings rebuilt with 5 tabs (General + Compact storage, Features, Skills, Code Brain, Extensions), Overview savings card, Playwright mock walkthrough with 0 console/page errors and TR screenshots; release binary at Phase 3 was 17,093,864 bytes. Tauri command count: 67 (54 at Phase 3; rolling/decision commands added 9, diagnostics export added 1, review queue/approve/reject added 3).

**Phase 3 explicit non-goals / deferred:** FTS5 contentless tables and auto-summary removal (R23 P0 remainder), full body/keyword skill routing, LSP/Go/JSON/YAML code indexing, automatic Claude Code/Cursor/Codex extension config writers, signed extension catalog/updater, OpenCode plugin auto-install for skill hiding, provider prompt-cache ping, and real end-to-end DeskDive download test (manifest values sourced from R25's primary verification).

## v0.2 — Depth, speed and trust hardening (deferred; Phase 6 v4 first)

> The current list is under Next at the top. This list is the longer-term backlog; several items (encrypted export, signed updater, SBOM/reproducible builds, full host adapters, packaging) are P2/gated in v4 and should not start before the P0/P1 trust fixes.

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
- Cost/token receipts: read-only OpenCode SQLite import shipped as `cortex usage` (P2 `usage.v2`; per-project/model token+cost trends, reported-vs-list-price and session reconciliation; no network). Remaining: GUI dashboard and configurable budget alerts.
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
