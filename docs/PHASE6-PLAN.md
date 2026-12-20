# Cortex Phase 6 Plan v4 — Trust, signal, speed (evidence-based)

**Date:** 19 Dec 2026 · **Status:** active implementation plan (supersedes v1–v3; previous versions are in git history at `b587763`)
**Basis:** Phase 6 baseline measurements; 4 self-use/experience audits; 42 research reports (F1–F42); syntheses R30–R33; independent adversarial review of v3 (`34-faz6-plan-v3-yeniden-sorgulama-ve-akli-yurutme.md`: six audits run on different models + direct code verification); follow-up checks and v4 rationale in `35-faz6-plan-v4-uygulama-plani.md`.
**Rule:** an item is P0/P1 only if it fixes a *measured* defect or is a *primary-source* capability with a named acceptance test. Everything else is P2 (gated) or dropped. Vendor claims and synthetic prototypes are inputs for experiments, never acceptance evidence.

Evidence tags used below: `[M]` measured in this repo/machine · `[P]` primary source (code/spec/official docs) · `[I]` inference · `[V]` vendor/social/unverified.

---

## 1. Baseline and product reality

- **What exists:** Rust core + CLI + Tauri GUI; SQLite WAL schema v6 (`store.rs:449`); 109 tests; 12 MCP tools (9,938 B catalog; 11 tools / 7,676 B with `roll` off); rolling context, code brain, skills, savings ledger, extension hub, GUI.
- **What does not exist:** no git remote; `.github/workflows/ci.yml` has never run; no installer, signing or bundle (`bundle.active=false`); no user testing (5–8 users never done); "Cortex" is still a working name. Single-user local stdio MCP is the common case.
- **Docs are already out of sync:** 63 `#[tauri::command]` functions exist in `crates/gui/src/lib.rs`; `docs/SECURITY.md:21`, `docs/ARCHITECTURE.md:333`, `docs/ROADMAP.md:52` say 54.
- **The dominant risk is not architecture.** No external users have tested the tool yet, the only measurement instrument (savings ledger) overstates its numbers, and two small safety bugs remain in the current tree.

### Measured defects this plan must fix first

| # | Defect | Evidence | Tag |
|---|---|---|---|
| D1 | Repo-controlled Git hooks can run during `hygiene scan`: `hygiene.rs:335–383` passes `-c core.fsmonitor=false -c core.untrackedCache=false` but not `core.hooksPath` / `--no-optional-locks`; `.git` is accepted via `.exists()` (symlink/file). Verified locally with a marker hook; `-c core.hooksPath=/dev/null` blocks it. | code + local test | `[M]` |
| D2 | `hygiene_clean_junk` fails open when git fails: `git_tracked()` returns an empty set on any error (`hygiene.rs:351, 379`), so tracked files with junk names become deletable. MCP `hygiene clean` also deletes with no confirmation (`mcp.rs:874–882`); `SECURITY.md:89` only says CLI needs `--yes`. | code read | `[M]` |
| D3 | Child processes inherit the host environment: curl/tar/probe (`extensions.rs`) have no `env_clear`; `CURL_HOME`/`~/.curlrc` and `TAR_OPTIONS` are honoured. Only reachable after explicit user confirmation, so this amplifies D1 rather than standing alone. | code read + audit | `[M]`/`[P]` |
| D4 | Savings ledger is not a measurement: live DB has 21 events, baseline 224,199, used 8,309, overhead 0; `context_packs.naive_tokens_est` sums to 16,019. Unloaded skill bodies are booked as savings; `context_roll` is booked as realised though it is potential; no session/task/estimator key. | live DB read-only + code | `[M]` |
| D5 | Context pack truth gaps: `roll_decisions` is never read by `context.rs`; URL-only evidence is labelled verified; the zero-memory pack (`context.rs:312`) lacks the “Data only” header and contains imperative text; the normal pack footer is imperative too; `pack_items.node_id` has no FK (`store.rs:129–136`). | code read | `[M]` |
| D6 | Skill suggestions are noisy by default: `skills.suggest=true` (`settings.rs:153–158`), threshold `lexical>=0.12 || semantic>=0.60` with no margin (`skills.rs:1447`), max 3 cards; 3/3 real packs suggested irrelevant skills. | code + self-use | `[M]` |
| D7 | Hygiene secret scanner uses the storage redactor as a detector: 79 `secret` findings on 122 scanned files of this repo (`truncated=true`), all false positives (bare `tokens:`/`STORAGE_KEY`, test fixtures). | local CLI run (temp profile) | `[M]` |
| D8 | Turkish retrieval: `unicode61 remove_diacritics 2` matches ASCII ç/ş/ğ/ö/ü, but not dotless `ı`; `query_tokens` (`store.rs:1921–1934`) uses Rust `to_lowercase()`, so `İSTANBUL` splits into `i` + `stanbul` and loses the first token. | local FTS5 test + code | `[M]` |
| D9 | Onboarding: `integrate opencode` writes bare `"cortex"` unless `CORTEX_BIN` is set (`integrations.rs:36–39`), never passes `--project-dir`, and writes the global config only; `CORTEX_MCP_ARGS` is an undocumented hack. | code read | `[M]` |
| D10 | MCP catalog says `tools.listChanged: false` (`mcp.rs:1521`) but `tools/list` is rebuilt from live settings on every request (`mcp.rs:1531`). | code read | `[M]` |

### Verified corrections to v3 assumptions

- **Tauri 2.11.6 already supports the tools v3 asked to bump for:** `tauri_build::AppManifest` (`~/.cargo/.../tauri-build-2.6.3/src/acl.rs:88`), `freezePrototype` and `devCsp` (`tauri-utils-2.9.3/src/config.rs:2907–2910`). No Tauri 2.13 bump is needed for the allowlist work.
- **WebKitGTK sandbox is not “off” on modern systems:** on this machine (Arch, `webkit2gtk-4.1 2.54.5`, bwrap 0.13.1) launching `cortex-desktop` spawns `WebKitWebProcess` inside `bwrap --unshare-all …`. wry 0.55.1 does not call `set_sandbox_enabled`; WebKitGTK’s own default does the job when bubblewrap/user namespaces work. `WEBKIT_FORCE_SANDBOX` is obsolete (≥2.40 uses `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS`). What remains is a doctor check (version + bwrap availability), not forcing an env var.
- **OpenCode V2 plugin API is real and usable:** installed CLI 2.6.4 and official docs (`opencode.ai/docs/build/plugins/server`) expose `Plugin.define({id, setup(ctx)})`, `ctx.tool.hook("execute.before"|"execute.after")`, `ctx.session.instructions.entry.put/list/remove`, `ctx.session.hook("compaction"|"context"|"prompt")`, `ctx.session.compact()`. A pinned OpenCode-only plugin is feasible; a universal hook adapter is not justified.
- **The 42 reports exist and are non-empty**, but evidence quality is uneven: roughly one third are decision-grade (per-claim labels, pinned commits, own measurements); R33/v3 dropped `[Estimate]`/`[Vendor]` qualifiers from sources. F36 is stale and was already wrong when written. Treat `[V]` claims as hypotheses.

---

## 2. P0 — Do first (small, measured; one sprint)

| # | Item | Change | Acceptance | Evidence |
|---|---|---|---|---|
| P0-1 | **Safety fixes** | (a) Run both git calls with `-c core.hooksPath=/dev/null` (empty trusted dir on Windows) + `--no-optional-locks`; require `.git` to be a real non-symlink directory (or handle the `.git` file explicitly, never follow symlinks). (b) Make `git_tracked()` return `Option`; `hygiene_clean_junk` refuses (fail-closed) when git status fails. Remove destructive `clean` from MCP (`hygiene` MCP becomes scan-only or plan-only); CLI `--yes` / GUI confirm stay. (c) Installer hardening: curl `-q --proto-redir =https --max-filesize <size>`; remove `TAR_OPTIONS`; `env_clear()` + minimal PATH for the installed binary `--version` probe. (d) Update `superpowers/SKILL.md` hygiene text if clean leaves MCP. | Fixture repo with `post-index-change` marker → `hygiene scan` creates no marker; `.git` symlink/file variant refused; forced-git-failure → 0 deletions; hostile `CURL_HOME`/`TAR_OPTIONS` still yields exactly the pinned member; MCP cannot delete. | D1–D3 `[M]` |
| P0-2 | **Docs truth gate** | Fix 54→63 command counts in `SECURITY.md`, `ARCHITECTURE.md`, `ROADMAP.md`; correct `SECURITY.md:46` (fsmonitor disabled ≠ hooks disabled), `:89` (MCP clean), `:91` (WebKit sandbox finding); fix skill-size claims; add a cheap CI/test check: registered command count == docs number, `tools/list` bytes == documented, skill body bytes/tokens == documented. | Test fails if any doc number drifts from code; all three docs match 63. | `[M]` |
| P0-3 | **Onboarding / project binding** | `integrate opencode`: write absolute `current_exe()` (or `CORTEX_BIN`) instead of bare `cortex`; write `--project-dir <canonical project root>` into the MCP args; support project-scope config (`.opencode/opencode.jsonc` or documented equivalent) so two repos do not fight over one global entry; run spawn self-test (`initialize` + `tools/list`); warn (do not refuse) when the host cwd differs/binds `$HOME`; document/replace `CORTEX_MCP_ARGS`. Drop `roots/list`. | Clean isolated HOME + real OpenCode: tools appear; `context_pack` writes to the repo project; wrong-cwd session shows a warning; no manual env hack. | D9 `[M]` |
| P0-4 | **Savings ledger honesty** | Baseline = selected/withheld items only (same estimator both sides), count each file once per pack/task; skill/roll/hidden-tool entries are **potential** until host evidence exists; record `overhead_tokens` (currently always 0); keep negative net visible; no-op = 0; align `context_packs.naive_tokens_est` with ledger baseline; store estimator id; three labels: measured-in-process / potential / observed-billed. No provider normalizer in core. | Replayed profile: pack row == ledger baseline; live 21-event ledger recomputed honestly; unused skill → 0 realised; overhead/negative visible; GUI total == sum of events. | D4 `[M]` |
| P0-5 | **Context pack truth** | Read active `roll_decisions` into the pack (and never render superseded as active); label URL-only evidence as **sourced**, reserve **verified** for a verification receipt; add the “Data only” header to the zero-memory pack; remove imperative “Save…”/“Rules:” instructions from pack output (keep guidance in the skill); `delete_node` also deletes matching `pack_items` (and add a regression test; FK in the next migration if a table rebuild is done anyway). | 20 adversarial packed cases: active decision appears, superseded never; fake URL shows `sourced` not `verified`; zero-memory pack has header only; deleting a node leaves no dangling pack item. | D5 `[M]` |
| P0-6 | **Skills safe default + margin** | Set `skills.suggest=false` by default; add a margin gate (top1 − top2 minimum, or no-card when below absolute threshold); cap 2 cards; keep `skills.include_project=false`. Do **not** build BM25F/body index yet. | Default pack on the 3 real audit tasks has 0 skill cards; negative tasks 0; when enabled, holdout tasks frozen before change show the gate suppresses low-margin candidates. | D6 `[M]`, router numbers are `[V]`/prototype |
| P0-7 | **Hygiene precision** | Split the secret *reporter* from the storage redactor: drop `generic_assign`’s bare `token`/`secret`/`password` from scan, use keyword boundary + entropy/context; add `cortex:allow` inline suppression and a fixture/test-path allowlist; group findings, cap output ≤5 lines / ≤150 tokens; keep storage redactor unchanged. No gitleaks-style pipeline. | 30 public-corpus secrets (e.g. gitleaks testdata) → 100% recall; own repo → 0 `kind:"secret"` findings with suppressed counter; output limits hold; scan p95 <300 ms. | D7 `[M]` |
| P0-8 | **Turkish normalization** | Fold `ı`→`i`, `İ`→`i` (also strip combining U+0307 after lowercasing) in the Rust query/index tokenizer; add tests for `kullanıcı`, `kullanici`, `İSTANBUL`, `İstanbul`, `IŞIK`. No schema change. | All bilingual/turkish queries round-trip at index and query time. | D8 `[M]` |
| P0-9 | **Backup command** | `cortex backup <path>` using `VACUUM INTO` + integrity check; optionally write a pre-migration backup automatically on schema bumps; document restore (`cortex` open on a copy). | Backup opens read-only with `PRAGMA integrity_check` ok; restoring to a temp dir preserves node/pack/roll counts. | `[M]` (F8 measured 20.6 ms @10k) |

**Explicitly not P0:** schema v7 bundle, bitemporal/conflicts/quarantine, capability registry, tool-definition hashing, MCP 2026-07-28, provider `usage.v2`, graph/ANN/RRF/SAG2, Exit Kit manifest, forget ladder, dream-diff.

---

## 3. P1 — Next, after P0 (still evidence-backed)

| # | Item | Change | Acceptance | Evidence |
|---|---|---|---|---|
| P1-1 | **Roll attribution + CAS** | Real observation: one live session had 5 Cortex processes (main + 4 subagents) sharing one WAL DB; `roll` supersede is last-writer-wins. Add `actor/session/task` attribution derived from the channel (never from MCP args) and `expected_active` CAS on roll supersede returning a structured conflict; schema bump v7 only when needed (with backup + golden v1/v3/v5/v6 fixtures). Do **not** add leases/fences/handoff/gate tokens/budget reservation. | 8-writer test: 1 ok, 7 structured conflicts (no silent overwrite); attribution mixed-writer test; old DB migration tests pass. | `[M]` observation; PoC in F5/F25 is synthetic |
| P1-2 | **Catalog snapshot** | Snapshot the tool list at `initialize` so it matches the declared `listChanged:false`; deterministic catalog hash test; settings changes apply on the next session. No hashing/re-approval UX, no "exactly 10 tools" rule. | Mid-session settings flip does not change `tools/list`; hash stable; all 12 tools still reachable per settings. | D10 `[M]` |
| P1-3 | **Pinned OpenCode plugin (only host)** | One fail-open local plugin built against the V2 `@opencode/plugin` API verified in docs/2.6.4: `ctx.session.instructions.entry.put` for an active-decisions + checkpoint-ID card (≤100 tokens, updated rarely), `ctx.session.hook("compaction"\|"context")` for survival hints, `ctx.tool.hook("execute.before"\|"execute.after")` for per-turn checkpoint cooldown and failing-test hint (planned design; shipped v0.3.0 registers only `execute.after`). Hash-pinned, explicit opt-in, no network/shell, never auto-rollback. No universal `cortex hook` adapter, no Squeeze, no artifact spill. | Scripted session on ≥2 real installed host versions: decisions survive compaction; failure hint carries a valid checkpoint id; plugin absent → host behaviour unchanged; measured hook p95; plugin privileges documented. | `[P]` docs; in-host results `[I]` until run |
| P1-4 | **Storage cleanup** | After P0-9 backup: contentless FTS5 (`content=''`, `contentless_delete=1`, stable `seq`) in the same v7 migration if migration risk is accepted; keep a single writer (no writer-thread architecture); use an isolated read connection for long GUI scans only where measured blocking remains. | DB ≥15% smaller at 10k nodes, search p95 better/not worse, TR/EN checks pass, GUI reads unblocked during index. | F8 `[M]` on synthetic; re-measure in repo |
| P1-5 | **Deterministic eval v1** | Replace the current 20-query vocabulary-sharing sanity set (recall 1.0 by construction) with a frozen deterministic fixture suite: exact assertions, no statistics. Optional model-in-the-loop harness stays out-of-process with pre-declared MDE; task is the independent unit (32 tasks → only large effects); no "1% billing on 5 sessions" gate. | `cortex eval` reports fixture pass/fail + Recall@5/MRR on frozen set; changing ranking without changing fixtures is visible. | `[M]` current eval weakness |
| P1-6 | **Retrieval A/B only** | Swap current fixed weights (0.45/0.55 and 0.42/0.58) for RRF (k=60 as default to beat, not a law) behind a flag and A/B on P1-5. Only after positive A/B: 1-hop graph signal, cluster diversity, body-aware skill router — each as its own shadow experiment. Embedding space registry only if/when a second embedding model ships. ANN only past a measured latency threshold (current O(N) scan is the real bottleneck at 10k). | RRF kept only if recall@5/MRR non-regression + improvement on frozen set; every extra signal has its own A/B and can be off by default. | `[M]`/`[I]`; SAG2/cluster numbers `[V]`/synthetic |
| P1-7 | **Desktop release gate** | Required only when shipping the desktop GUI: `tauri_build::Builder::new().app_manifest(AppManifest::commands(&[…63…]))` + generated `allow-*` capabilities synced to `generate_handler!`; `freezePrototype=true`, separate dev CSP; doctor checks WebKitGTK version + bwrap availability; zero-telemetry + zero-egress smoke; real bundle/icons/version sync; updater disabled. | Build-time test: handler list == manifest == capability == docs; native smoke passes on systems with/without bwrap (doctor reports); zero-egress smoke. | Tauri 2.11.6 `[P]`, bwrap local `[M]` |
| P1-8 | **CI & regression basics** | Run the existing workflow; add `cargo deny` + `zizmor` + `--locked`; golden fixtures for v1/v3/v5/v6 DBs; small proptest set (path safety, redaction/sanitize idempotence, quota/prefix, token-estimator monotonicity); AppManifest/docs sync test from P0-2/P1-7. Scheduled cargo-fuzz later. | CI green on the repo; golden fixtures pass; checks run in PR; total PR time stays reasonable. | F39 `[M]`/`[P]` |

---

## 4. P2 — Gated / research only (trigger required)

- **Full truth model (v7+):** bitemporal `valid_from/to` + `recorded_at/to`, explicit `conflicts` table, trust tiers/quarantine, `ledger_events`/TMS cascade, `as_of` reads. Trigger: a real user need for “what did I believe last month”, or measured packs showing competing same-key facts. Until then: P0-5 fixes + `suppressed_at` column only if needed.
- **CHDP-1 full protocol:** leases, `fence_epoch`, append-only `handoff_events`, one-shot gate tokens, atomic budget reservation, `outcome_unknown` reconciliation, file-reservation leases, worktree binding, evidence-bound review-lite. Trigger: observed multi-writer corruption or a real multi-agent workflow that cannot use single-writer + CAS. Research PoCs are synthetic/vendor analogies.
- **MCP 2026-07-28 dual-era:** `server/discover`, `_meta`, `resultType`, `ttlMs`/`cacheScope`, `skills/list|get`. Trigger: a host actually negotiates the revision; its MUSTs make partial migration non-conformant. Stay on 2025-11-25 now.
- **Provider `usage.v2`:** surface-aware normalizer, 30+ fixtures, local price table, cost calculator, reconciliation. Trigger: a real host/user usage export to reconcile (e.g. optional read-only import of OpenCode’s local SQLite token/cost fields); until then, the three-bucket ledger of P0-4 is the only honest measurement.
- **Retrieval/graph experiments:** SAG2-lite bounded FTS hops, PageRank repo map, cluster-aware diversity (GraphRAG Zero-style), blink/model2vec shadow embeddings, embedding-space registry, rerank top-20, dedicated graph engine (trigger >1–2M edges or 2-hop p95 >5–10 ms — estimates, not laws), ANN/vec0. Each needs a frozen eval and non-regression; none is default.
- **Memory/learning:** dream-diff proposal queue with base-epoch CAS, full forget ladder/cascade, offline consolidation proposers. Trigger: derived memory/learning exists and a user asks for it. Today: `cortex forget --yes` + P0-5 cleanup is the whole answer.
- **Portability:** `cortex.export.v1` manifest/sha256 roundtrip (Exit Kit), encrypted export, at-rest encryption/keychain, blob GC, checkpoint retention. Trigger: multi-device/migration/user request. `VACUUM INTO` (P0-9) is the baseline.
- **Host/review surfaces:** universal `cortex hook` adapter for Claude/Codex/Cursor, Squeeze, artifact spill, review/rules plane/diff_scope, docs/link checker, browser/computer-use adapters, desktop distribution (notarization/Authenticode/Homebrew/updater signing), pooled daemon, multi-device sync (Loro/iroh). Drop unless a real user problem appears.
- **Formal/fuzz:** Kani spike, cargo-fuzz campaigns, cargo-mutants, Miri, Playwright+axe. Scheduled, not PR gates; adopt only with a clear failure mode.

**Post-P1 trigger log (20 Dec 2026):** `usage.v2` opened from the real OpenCode SQLite export and implemented as read-only `cortex usage` (38-row fixture, local price table, cost/session reconciliation; live snapshot 18.7k rows in 0.46 s); the frozen-eval retrieval gap was closed by semantic-noise-floor + relative-BM25 precision gates with the fixture hash unchanged (14/14) and RRF still `kept=false`; truth model, CHDP-1, MCP 2026-07-28 (host auto-probe falls back to legacy 2025-11-25), memory/learning, portability, packaging/review surfaces and formal/fuzz remain gated with no trigger. See `STATUS.md` and `docs/ARCHITECTURE.md` §5.

---

## 5. Dropped from v3 (do not build)

- Capability tiers T0–T3 + `policy::decide()` registry + `cortex://capabilities` + capability manifest v2 + tool-definition hash/re-approval. Current MCP already has no install/exec tool; existing host permissions + annotations + P0-1/P0-2 are smaller and real. (T3 “never MCP” would also contradict today’s `code edit`, `checkpoint rollback`, `hygiene clean`.)
- “Exactly 10 tools” default rule; `roots/list` project detection; hard refusal on wrong cwd (use warning).
- Single-writer thread + reader-pool architecture (keep SQLite WAL + isolated readers only where measured); Turkish fold **column** with schema bump (use P0-8 function).
- Universal host hook adapter; Squeeze/artifact-spill; review/rules plane; docs/ADR/link checker; five-rung forget ladder; `cortex.export.v1` manifest as P0; `usage.v2` as P0 dependency; 32×k=3 as a P0 gate; judge calibration/review queue in a no-LLM core.
- Tauri 2.13 bump for AppManifest; `WEBKIT_FORCE_SANDBOX` forcing; “WebKitGTK sandbox default off” claim (corrected by local check).
- Graph DB default, ANN default, SAG2/PageRank/cluster/blink defaults, MCP Tasks/Apps/OAuth/HTTP, CRDT core, team/cloud/telemetry, LLM/ML/proxy inside core.
- “Rename mandatory” as a research finding: it is a product/legal decision (still open) and stays a launch checklist item, not a measured Phase 6 task.

---

## 6. Measurement rules (so claims stay honest)

1. **Three buckets, never summed:** `measured-in-process` (bytes/tokens Cortex itself returned vs withheld, same estimator both sides), `potential` (rolling context, hidden tools, unloaded skills — host-dependent), `observed-billed` (only from a host hook or a user-supplied export; absent = unknown, never 0).
2. **Cache read is not savings.** Cache-write premium, retrieval/expand reads and wasted attempts are costs; net must show negatives.
3. **Deterministic fixtures are exact assertions, not statistics.** Model-in-the-loop A/B is out-of-process; the task is the independent unit (32 tasks × k=3 = 96 episodes, effective n = 32, detects only large effects); predeclare MDE; use “not shown to differ” wording.
4. **Every fix has a failing test first** (fixture, PoC, or golden DB) and a falsifiable acceptance criterion. No acceptance threshold may depend on fixtures chosen by the implementer.
5. **Research quality:** cite report + evidence tag; never promote `[V]` vendor/social claims to plan facts; primary sources only for capability claims.

---

## 7. Execution order

1. **Safety & truth (days):** P0-1, P0-2, P0-8, P0-9.
2. **Trust fixes:** P0-3, P0-4, P0-5, P0-6, P0-7.
3. **P1 foundations:** P1-1 (CAS/attribution), P1-2 (catalog snapshot), P1-8 (CI basics), P1-5 (eval v1).
4. **P1 host & storage:** P1-3 (OpenCode plugin), P1-4 (FTS cleanup), P1-6 (A/B retrieval).
5. **Release gate:** P1-7 desktop gate when packaging starts.
6. **P2 only by trigger.** No v3 item returns to P0 without a measured defect or primary-source requirement.

---

## 8. Open questions / what would change this plan

- **User demand is unmeasured:** no one outside this machine has used Cortex; the P0 list fixes real defects found in code, not user complaints. Run the 5–8 user onboarding test before committing to P1/P2.
- **OpenCode plugin API stability:** V2 API exists in docs and installed 2.6.4; it may change weekly. Pin the plugin and test on ≥2 host versions; drop it if maintenance cost exceeds benefit.
- **Cross-platform facts:** git hook flags (Windows), installer env hardening, and Tauri AppManifest/WebKit behavior need per-platform smoke; current verification is Linux only.
- **Unverified numbers from earlier rounds:** exact `78` FP count is now `79` on a fresh scan (still truncated); F36 coverage map is stale/wrong; 42 reports exist but ~1/3 are decision-grade; several vendor benchmarks remain unverified.
- **What would promote P2:** measured duplication/conflicts in real packs → truth v7; real concurrent write corruption → full CHDP-1; host negotiating 2026-07-28 → MCP migration; real usage export → `usage.v2`; frozen eval showing retrieval gap → graph/cluster/embedding experiments.
