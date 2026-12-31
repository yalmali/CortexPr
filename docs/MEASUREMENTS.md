# Measurements & verification log

All numbers below were measured in this workspace on **18 December 2026** on Linux (14 GiB RAM, Rust 1.100.1, debug builds unless noted). They are engineering sanity checks on the prototype, not independent production benchmarks. Token figures are estimates (`ceil(chars/4)`) unless stated otherwise. Re-run with your own data before making cost decisions.

**Historical sections 1–7 describe v0.1 (7 tools, 49 tests, f32 embeddings).** Phase 3 measurements are in **P3-1 … P3-7**; Phase 4 measurements (rolling context, optimization, security gate) are in **P4-1 … P4-5**; Phase 5 measurements (decision register, multi-project graph tabs) are in **P5-1 … P5-4**. The newest numbers are in the last sections of this file (R19, Brain Map v2 and the 29 December audit).

## 1. MCP server end-to-end (debug binary, temp data dir)

Scenario: OpenCode-style MCP client spawns `cortex mcp` in a temp workspace; calls `initialize`, `tools/list`, `remember` (source, fact, invalid verified claim, dead end), `context_pack`, `checkpoint`, `verify` (fail → auto-rollback), `hygiene`.

| Step | Latency | Result |
|---|---|---|
| `initialize` round-trip | **3.4 ms** | serverInfo `cortex 0.1.0`; `instructions` 170 chars in this v0.1 run (current R15 value: 458 chars); protocol version negotiation: 2025-11-25 (default), 2025-06-18, 2025-03-26, 2024-11-05; unknown requests fall back to 2025-11-25; in that version `server/discover` returned -32601, so OpenCode falls back to `initialize` in the same process (verified live by R17) |
| `tools/list` | **0.6 ms**; 4,170 bytes JSON (current compact schemas) | 7 tools; chars/4 ≈ 1,043; independent R17 measured **952 o200k tokens**. Earlier verbose schemas were 6,340 chars (~1,585 est. tokens). In OpenCode 2.5.0/2.6.3 live Code Mode handshake (independent R17) Cortex adds only ~9 / ~2 marginal tokens per request. |
| `remember` source (first call, initializes SQLite) | 23.1 ms | saved node |
| `remember` fact verified with source + evidence | 1.6 ms | saved; +2 edges; similar source edge score 0.53 |
| `remember` claim verified **without** evidence | 0.3 ms | rejected (`isError:true`): "status 'verified' requires evidence…" |
| `remember` dead end confirmed | 0.9 ms | saved |
| `context_pack` task "fix SQLite WAL concurrency in the store", budget 600 | **1.3 ms**; 931 chars | 3 items; facts + dead end + source; token estimate ~233 (under budget); includes source URL and citation rules |
| `checkpoint create` (1 file) | 0.8 ms | `c_40627a8192b8becf` |
| Modify `a.txt`, create `extra.tmp`, then `verify` result=fail with checkpoint | 1.2 ms | **auto-rolled back**: restored 1 file, removed 1 new file; recovery checkpoint created. After: `a.txt` = `v1`, `extra.tmp` absent. |
| `hygiene scan` after cleanup (1 file) | 19.5 ms | 1 file scanned, 0 issues |
| stderr during session | empty | stdout carries only protocol messages |

CLI `cortex integrate opencode` test (temp HOME/XDG_CONFIG_HOME, existing config with comments + `headroom` server):
- Preview showed only the added `cortex` block, preserving comments/other fields.
- `--apply` wrote backup `.bak-cortex-20261218200853`, merged entry, installed `skills/cortex/SKILL.md` (3,678 bytes), and reported updated status. A second apply is a no-op (unit test `merge_preserves_comments_and_is_idempotent`).

## 2. Demo dataset (for GUI/onboarding/tests)

`cortex demo` (temp `CORTEX_HOME`): **44 nodes, 66 edges, 1 checkpoint**; demo workspace with 4 source/config files + 1 junk file (`notes.tmp`) so hygiene has something to find/clean.

Composition includes 7 sources, 7 verified facts, 6 claims (verified, derived, hypotheses with an unresolved contradiction pair, one refuted), 6 decisions, 4 dead ends, 6 files, 5 ideas with novelty/impact/feasibility meta, 3 tasks, 2 notes. 7 regions all populated. Truth ratio: verified claims/facts = 8/13 (facts+claims) — see `api_demo` test.

Seed idempotent: calling `seed_demo` again returns the same project without adding nodes. `brain_position` deterministic and inside brain bounds for all 10 kinds.

## 3. Test suite

| Suite | Tests | Result |
|---|---|---|
| `cortex-core` unit tests | 20 | pass (embeddings, redaction + PGP/JWT/URL/ENV + prompt-injection neutralisation, retrieval eval, MCP protocol/tools/bounded stdio line, integration CST merge/apply/no-clobber, hygiene patterns) |
| `crates/core/tests/integration.rs` | 27 | pass (truth ledger + dedupe promotion + trusted-evidence rule + verified-edit downgrade/reverify, validation/security/redaction, path prefix/dotdot/drive checks, data-dir symlink/root/blob/checkpoint-subdir refusals, context pack budget/sections + prompt-injection neutralisation, rollback + recovery reversibility, skippedLarge protection incl. legacy v1 manifests, partial & warnings-only rollback reporting, Unix mode preservation incl. unchanged-content mode fix, blob integrity tamper test, symlink safety, verify auto-rollback, hygiene safety + git fsmonitor/tracked-junk protections, multi-project FTS scoping, persistence/project scoping, data-dir-inside-workspace exclusion, ISO time) |
| `crates/core/tests/api_demo.rs` | 2 | pass (brain layout, demo seed, graph/detail/search/context/hygiene/boot) |
| `cargo clippy -p cortex-core -p cortex-cli --all-targets -- -D warnings` | — | clean |
| `cargo audit` (cargo-audit 0.23.0) | lockfile | **0 vulnerabilities** after `cargo update` of time/plist/quick-xml at MSRV 1.92; 8 warnings are transitive unmaintained/unsound notices in the Tauri/GTK stack (chrono via serde_with, proc-macro-error, unic-*, glib 0.18) |
| CLI + MCP e2e smoke (above) | manual | pass |

**Total: 49 Rust tests** (20 unit + 27 integration + 2 API/demo). A2 Phase 2 independently ran the suite at the 45-test snapshot and confirmed 45/45; the last 4 integrity regression tests (legacy checkpoint, warnings-only rollback, data-dir subdirs, unchanged-content mode) were added immediately after that audit.

Frontend build and Tauri release checks are recorded in section 5.

## 3b. Retrieval sanity evaluation (`cortex eval`)

Built-in 20-query bilingual (10 EN + 10 TR) golden set over 20 synthetic dev notes in a throwaway DB: **Recall@5 1.000, MRR 1.000, pack recall 1.000, ~120 ms**. Queries deliberately share vocabulary with notes, so this is a regression sanity check — not a benchmark of paraphrase robustness. An independent neural embedder evaluation is on the roadmap.

## 4. Token-budget behaviour observed

- Context pack soft budget respected in tests: budget 700 → `tokens_est` ≤ 750 even with long fact/decision/dead-end contents; six sections rendered with provenance; naive baseline (sum of all node title+content tokens) > pack tokens once memory is non-trivial.
- `context_pack` on the demo with budget 1000 includes facts, decisions, dead ends and focused `store.rs` file context.
- Direct `tools/list` cost is 4,170 bytes JSON (~952 o200k tokens, ~1,043 by chars/4) when full schemas are exposed; in OpenCode Code Mode the tools are listed compactly in the catalog (R17 live measurement: ~9 marginal tokens on 2.5.0, ~2 on 2.6.3), so the per-request cost is far lower. The bundled skill description is ~56 chars/4 tokens (earlier ~35–50 provider tokens); the skill body is 7,844 bytes (~1,951 chars/4 tokens after the Phase 6 edits) and loads only on invocation.

## 5. Frontend and Tauri checks

- `npm run build` in `apps/desktop` (`tsc` strict + Vite 8): passes with zero TypeScript errors. Production bundle (mock excluded via dynamic import): JS 1,027.93 kB (gzip 270.13 kB), CSS 82.60 kB (gzip 15.81 kB), built in ~0.45 s.
- Browser-development verification (Playwright Chromium 161, software WebGL): all 8 views navigated (Overview, Brain Map, Context Lab, Truth Ledger, Checkpoints, Workspace, Connect, Settings) with **0 console/page errors**; Brain Map rendered a WebGL canvas with instanced neurons/synapses; search selected a node and opened the inspector; Context Lab generated a pack; EN↔TR switch worked. Screenshots in `docs/screenshots/`.
- Tauri backend: `cargo check -p cortex-gui` and `cargo clippy -p cortex-gui -- -D warnings` clean; `cargo build -p cortex-gui --features tauri/custom-protocol` succeeded (debug, ~1m10s) and the binary launched with a temp `CORTEX_HOME` demo project for 12 s with no stderr errors. Release build (`--release --features tauri/custom-protocol`) succeeded in ~3m27s on the first build (1m08s incremental rebuild after the final frontend build); output binary `target/release/cortex-desktop` is **11 MB** (stripped).
- **Final release launch:** the rebuilt release binary ran for 10 s against a temp `CORTEX_HOME` demo project with `RUST_LOG=warn`; no stderr output and exit was only the external `timeout` (124).
- Not yet verified in this environment: native window interaction/screenshots inside WebKitGTK (only process launch with embedded assets + browser WebGL rendering), production CSP behavior inside a real WebKitGTK window, macOS/Windows builds, signed installers, and 10k-node 3D FPS.

## 6. What is intentionally *not* claimed

- Token counts are estimates, not tokenizer counts for a specific model.
- Latency was measured on tiny datasets (single-user prototype); performance at 10k–100k nodes requires the planned benchmarks (column-projected queries, ANN vector index, incremental snapshots).
- The independent research/audit findings (OpenCode usage, token/provider economics, halo/accuracy/context/quality research, security audit) are synthesised in this document and `docs/ARCHITECTURE.md`; numbers there come from those reports and their cited sources, not from this prototype.

---

# Phase 3 measurements (19 December 2026, working tree)

All figures below were measured on this Linux workspace with release binaries unless stated; they are engineering checks, not independent benchmarks. Token numbers use the shared `chars/4` estimator unless labelled; they are not tiktoken/o200k counts.

## P3-1. Rendered MCP catalog (real `tools/list` response, stdio)

| Settings state | Tools | JSON bytes | chars/4 tokens (est.) |
|---|---:|---:|---:|
| Default (code/skill/extensions enabled) | 11 | 7,785 | 1,947 |
| `code.enabled=false` | 10 | 6,294 | 1,574 |
| + `skills.enabled=false` | 9 | 5,668 | 1,417 |
| + `extensions.enabled=false` | 8 | 5,301 | 1,326 |
| `tools.dynamic_catalog=false` (all modules hidden) | 11 | 7,785 | 1,947 |

Disabling the three optional modules removes 2,484 JSON bytes (~621 estimated tokens) from the catalog and `tools/call` rejects hidden tools with `-32602`. In OpenCode Code Mode the marginal per-request cost is only the namespace row (R17 measured ~2–9 tokens for the 7-tool v0.1 version); the 11-tool catalog was **not** re-measured with o200k. Default catalog grew by 3,615 bytes over v0.1 (4,170 → 7,785) because the three feature tools were added. Values are the exact compact wire lines (`serde_json` output of the JSON-RPC response), not pretty/spaced re-serializations.

## P3-2. Real skill scan on this machine (read-only; temp DB)

`cortex skills scan` scanned 6 roots in **14–103 ms** across runs: **54 `SKILL.md` files** indexed, **16 categories**, catalog estimate **~4,366 tokens** (sum of `name + description` over unique enabled skills, chars/4; R14 separately measured 41 skills ≈3,397 tokens), bodies total **~105,705 tokens**, 0 managed/hidden initially.

Routing examples from the real installed set:
- Task `"debug a failing test crash and find the root cause"` → suggested `systematic-debugging` (803-token body) as one compact card (~3 lines), no body loaded.
- Task `"inspect hello_world in src/lib.rs"` with a 1-line Rust file → context pack contained the code snippet and **no** suggested skill (after replacing naive substring matching with stopword-filtered word-aware matching, which eliminated a false suggestion such as `built-in-browser` from the token "in").
- Task `"review the frontend React CSS layout for accessibility"` → suggested `caveman-review`, `orca-computer-use`, `built-in-browser` in this corpus; `impeccable` did not rank in the top 3. This is a real limitation of description-only hashed-embedding routing and is tracked as pending routing-quality tuning (body keywords / richer routing text).

## P3-3. Code brain on this repository (`cortex code index`)

| Metric | Result |
|---|---|
| Indexed files | 61 (Rust, TypeScript, TSX; README and other non-code skipped) |
| Lines / token baseline | 36,553 lines, ~336,350 tokens (full-file baseline) |
| Symbols / edges | 1,000 symbols, 6,712 edges (lexical calls + imports) |
| Index time | 242 ms (release warm run; first cold run earlier measured 712 ms) |
| Symbol search `build_context_pack` | returned `[s_…] crates/core/src/context.rs:129-143 (sha d9a42ff6) method Store.build_context_pack` + next hit; no full file read |
| Unit tests | 45 passed (includes incremental reindex skip, removed-file pruning, symbol extraction for Rust/TS/TSX/JS/Python, hash-guarded edits, checkpoint creation, int8 quantized decode/cosine error <0.02) |
| Integration tests | 27 passed (v0.1 invariants unchanged) + 2 API/demo + 7 Phase 3 tests (dynamic catalog/settings/batch remember/preview; code MCP flow + snippet savings; skills router/vault/savings; storage optimizer on 1 and 120 legacy embeddings; ext-describe redaction/skill sanitization/size limits/root-pruning; zero-item pack savings guard) = 45 + 2 + 27 + 7 = **81 tests** |

Release binary sizes: `cortex` **13,708,008 bytes**, `cortex-desktop` **17,093,864 bytes** (v0.1: 11,148,136 bytes; growth ≈5.95 MB from tree-sitter grammars, sha2 and new commands). `cortex-desktop` with a temp `CORTEX_HOME` demo profile stayed alive for 8 s with empty stderr/stdout and exit code 124 (timeout), matching the v0.1 smoke test.

## P3-4. Context pack + savings ledger (demo DB, budget 1200)

`cortex pack "fix WAL concurrency bug in context pack" --budget 1200` on the 44-node demo project:
- Rendered pack: **4,406 bytes / 4,370 chars**, **~1,093 tokens** (estimate), 12 chosen memory items, 18 omitted; the savings ledger recorded `context_pack` baseline **~2,575 tokens** (all memory title+content) vs used **~1,093** → gross = net **~1,482 tokens** for that call. This baseline does not include real cache/billing effects and is labelled `estimated`.
- MCP smoke test with a 2-file workspace: one `context_pack` call returned the `## Code Snippets` block for the focus file and `## Suggested Skills` cards within the 900-token budget; a `remember(items=[2])` call saved both items in one call and reported per-item status; `settings`, `ext`, `code` and `skill` tools answered with compact text. Stdout contained only 7 JSON-RPC responses; stderr was empty.
- Preview safety: a Phase 3 integration test confirms `context_pack(preview=true)` leaves both `context_packs` count and savings event count unchanged, and a normal call increments each.

## P3-5. Storage optimizer (int8 embeddings)

- Encoded size per 384-d embedding: legacy f32 **1,536 bytes** → quantized version-2 format **389 bytes** (−74.7% per vector). Unit test measured max cosine error across sample sentence pairs <0.02; legacy f32 blobs and quantized blobs both decode.
- Integration test with 120 legacy f32 embeddings (replacing new blobs, checkpointing WAL): `optimize_storage()` requantized all 120, `db_bytes_after < db_bytes_before` and saved **>50,000 bytes** after `VACUUM` + WAL truncation; a second optimize requantized 0. The report now includes honest `vacuumed` and `walTruncated` flags plus a signed `savedBytes`; v2→v3 migration propagates requantization errors instead of bumping the schema version on failure. (Theoretical blob reduction = 120 × 1,147 = 137,640 bytes; SQLite page/free-list effects determine the actual file shrink.)
- The 44-node demo DB under schema v3 measured 364,544 bytes across `cortex.db*` files immediately after demo seed; a later `optimize` run (after CLI accesses grew the WAL) reported DB 397,312 → 397,312 bytes, 44 embeddings total, 0 requantized (already int8). FTS5 contentless tables, auto-summary removal and prompt-format compression from R23 are **not** implemented yet.

## P3-6. Frontend build & UI checks

- `npm run build`: TypeScript strict pass; production JS **1,087.69 kB** (gzip **286.90 kB**), CSS **93.79 kB** (gzip **17.72 kB**); no external assets; mock bridge is excluded from the production bundle.
- Playwright Chromium (software WebGL, dev mock bridge) exercised: Overview savings card with recent events + Reset ledger; Settings General (Compact storage result "DB 280 KB → 216 KB", single H1 after nested-view fix); Features (14 toggles, dependency-disabled rows + note, toggle persisted, reset-to-default), Skills (8 mock skills, scan report, body dialog via shared Modal with focus moved inside and Esc closing, category edit, adopt confirm shown/cancelled, search "debug" → 2 results), Code Brain (stats, search "tokens" → 2 results, Read block, Outline), Extensions (DeskDive pinned plan with SHA-256 and no shell pipe, confirm → install → integrate, custom MCP add → 3 cards, delete confirmation modal), tab ARIA `tabpanel`/ArrowRight keyboard navigation, tab persistence across reload, command palette "Settings: Extensions" and Overview "Skill router" shortcut opening the right tab, and TR language switch (tabs `Genel | Özellikler | Beceriler | Kod Beyni | Eklentiler`, localized savings disclaimer). **0 console errors/warnings, 0 page errors.** Screenshots: `docs/screenshots/p3-*.png`.
- Independently verified by the A2 closure audit in a temp environment: the real `cortex ext install deskdive --yes` pipeline end-to-end (downloaded the pinned Linux x86_64 asset, size 8,261,995 B + SHA-256 41d382b7…a459b verified, `tar` extraction worked, `--version` returned `deskdive 0.4.0`, binary installed under `CORTEX_HOME/extensions/deskdive/0.4.0/`); MCP `ext describe` redaction/blocking PoC; demo-workspace read allowed while `../vault-note.txt`, symlink-to-vault and data-root-as-project are refused; `cargo test --workspace` 81/81 pass.
- Still not verified in this environment: native WebKitGTK rendering/CSP of the new panels, a real Tauri IPC walkthrough of the new commands with a live webview, a live OpenCode session picking up the merged `mcp.servers.deskdive` entry / real desktop control, and any real provider prompt-cache behaviour (intentionally not implemented).

## P3-7. How to re-run

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p cortex-gui -p cortex-cli
npm --prefix apps/desktop run build
# temp-DB spot checks
CORTEX_HOME=$(mktemp -d) ./target/release/cortex demo
CORTEX_HOME=<temp> ./target/release/cortex settings list
CORTEX_HOME=<temp> ./target/release/cortex skills scan && ./target/release/cortex skills stats
./target/release/cortex --data-dir <temp> --project-dir . code index && code stats
./target/release/cortex --data-dir <temp> --project-dir <demo-root> pack "<task>" --budget 1200
./target/release/cortex --data-dir <temp> savings
./target/release/cortex --data-dir <temp> optimize
```

---

# Phase 4 measurements — rolling context, audit hardening & security gate (19 December 2026, final working tree)

Release binaries built from this tree; measurements on Linux with isolated temp `HOME`/`XDG_*`/`CORTEX_HOME` profiles. Token figures are `chars/4` estimates unless noted. These are engineering checks, not independent benchmarks; external research evidence is summarised in the relevant sections.

## P4-1. Rolling context correctness, archive & quotas

- **Byte-identical prefix** verified across append + incremental compact in unit tests, MCP flow and CLI: old block bytes are preserved; `prefix_hash` stays identical until explicit `rebase` (`cache_invalidated=true`; `rebase` response `prefixHash == blockHash == next status prefixHash`, regression test).
- **Envelope integrity:** per-stream nonce fences (`<<<ROLL:<nonce>:BLOCK N BEGIN/END>>>`, `TAIL BEGIN/END`); injection-like text becomes `[blocked-instruction]`; forged `### Block`, `## Tail`, `<<<ROLL` lines are escaped with `> `; control/bidi chars stripped; `hash_verified` recomputes the `prev_hash → hash` chain (tampered block test flips false).
- **Raw retention:** compacted chunks move to `roll_archive`; `roll expand` returns them (single block or merged chunk range after rebase); reset removes blocks/tail/archive. Default extractive compaction works on ~19-token tails (stub bounded by `(source_tokens − 1) × 4` chars); explicit `keep_recent_tokens >= tail` fails.
- **Quotas:** 100 chunks/append, 16,000 chars/chunk, 32,000 tail tokens, 120,000 render chars, 32 streams/project, 32 blocks/stream, 8 MiB rolling text/project; render budget checked before append/compact. Unit test fills all 32 streams/blocks then verifies clear quota errors, rebase reset, expand and reset gating.
- MCP/CLI MCP flow on 6 rounds (~900-char chunks): prefix bytes preserved across rounds; 14-stream `roll list` 0.35 ms (aggregates, no text load).

## P4-2. MCP catalog (final, after schema/description updates)

| Settings state | Tools | Raw wire JSON bytes | chars/4 tokens (est.) |
|---|---:|---:|---:|
| Default (all feature modules on) | 12 | 9,265 | 2,316 |
| `rolling.enabled=false` | 11 | 7,676 | 1,919 |
| cumulative `+code.enabled=false` | 10 | 6,027 | 1,507 |
| cumulative `+skills.enabled=false` | 9 | 5,232 | 1,308 |
| cumulative `+extensions.enabled=false` | 8 | 4,865 | 1,216 |

Per-tool bytes (default): context_pack 681, remember 1,407 (nested `items[]` schema deduped from 1,799), search 470, link 514, checkpoint 559, verify 508, hygiene 339, code 1,648, skill 794, settings 378, ext 366, roll 1,588. All rows measured directly from `tools/list` on a fresh temp profile.

## P4-3. Performance (release, isolated temp profiles)

**Skills (synthetic `SKILL.md` sets, 8 topics, ~900-char bodies):**

| Skills | First sync | Incremental sync | MCP start+init | Skill search (80 calls) |
|---:|---:|---:|---:|---:|
| 200 | 16.8 ms (reported 12) | 4.6 ms (reported 2) | 4.07 ms | median 1.11 ms (p95 1.40) |
| 400 | 27.7 ms (reported 22) | 6.9 ms (reported 4) | 5.92 ms | median 2.04 ms (p95 2.23) |
| 500 | 33.6 ms (reported 28) | 7.9 ms (reported 5) | 8.19 ms | median 2.53 ms (p95 2.83) |

Pre-hardening 400-skill values were first 58 ms / incremental 15 ms / MCP start+init 14 ms / search 2.7 ms. Same-size + restored-mtime PoC now reports `updated=1` (ctime/inode) at all sizes; `load` verifies BLAKE3 and refreshes stale rows; `scan --verify` forces re-read.

**Code brain / MCP on this repo (64 indexed files, 1,138 symbols, 7,861 edges, 42,526 lines, 397,801 tokens):**
- First index 303 ms; unchanged reindex 4.16 ms (reported 1 ms); code stats 2.65 ms.
- `context_pack` (auto-index ON): **3.82 ms** median (p95 4.49); OFF 3.61 ms → auto-refresh overhead **0.21 ms** (was +6.0 ms / 11.63 ms total). `code search`: **0.50 ms** (was 7.40 ms). `settings get` 0.115 ms; `roll list` empty 0.20 ms; unknown-tool call 0.049 ms.

**Rolling actions (6-block stream; release):**
- `render` 0.181 ms median (p95 0.27), `status` 0.228 ms, `append` 0.282 ms, `compact` 0.359 ms, `list` (14 streams) 0.352 ms; extractive compact of 20 chunks / 11,580 tok → 763 tok in 0.72 ms; render 1.25 ms.

**4,000-node synthetic graph (`search`/`context_pack` via MCP):**
- `search`: **14.25 ms** median (p95 14.47; was 34.18 ms median / 58.7 p95).
- `context_pack`: **19.75 ms** median (p95 20.71; was 36.03 ms / 41.9 p95).
- MCP spawn+initialize with `cache.local_prewarm` ON 2.44 ms vs OFF 1.78 ms (+0.66 ms; was +1.63 ms / 3.84 total). Still O(N) vector scan over all nodes; ANN/prefilter remains roadmap.

**CLI startup:** `--version` 1.17 ms; `status` 2.33 ms; fresh `init` 4.75 ms.

**Frontend bundle (Vite production):** initial JS **495.26 kB** (gzip 140.58 kB) + lazy BrainMap chunk **618.93 kB** (gzip 153.55 kB); CSS 94.78 kB (gzip 17.89 kB). Before lazy split initial JS was 1,103.28 kB. (Growth from 486 kB is RollingPanel archive/expand/gating, Features localization and savings reconciliation.)

## P4-4. Security gate (`scripts/security-check.sh`)

Result: **PASS**.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` clean.
- `cargo audit`: 0 vulnerabilities; 8 inherited transitive warnings (`chrono`, `proc-macro-error`, `unic-*`, `glib`) documented.
- `npm audit --omit=dev`: 0 vulnerabilities.
- `crates/core/tests/security.rs`: **13/13 pass** — 500 randomized MCP tool calls + 120 random stdio lines; bounded/sanitized error echoes (50k payloads); path/symlink/data-root traversal; injection/secret/XSS neutralization across pack/search/roll/ext/savings; rolling sanitization/escape/hash tamper; rolling quotas/archive/expand/gating/isolation; SQL/FTS payloads with `integrity_check=ok`; v3→v5 migration + backfill; 8-thread parallel first-open migration; skill cache same-size/mtime swap + load hash + verify + provenance/opt-in; `code_fts` FK cascade trigger cleanup; custom extension control chars; 3-connection concurrent WAL writers.
- Frontend dangerous-sink scan clean; Tauri CSP strict (inline styles only) + `core:default` capability on main window; tracked-file secret scan clean.

## P4-5. Test/build totals & GUI walkthrough

- `cargo test --workspace`: **104 tests** (55 core unit + 2 API/demo + 27 integration + 7 Phase 3 + 13 security), all pass.
- Release binaries: `cortex` **13,998,568 bytes**; `cortex-desktop` **17,514,856 bytes**.
- Playwright dev-mock walkthrough (final): Rolling tab extractive compact on a small tail succeeds; archive chip + View raw chunks shows archived raw text; bad stream name error is "Append to tail failed: …" (not "Could not load"); reset auto-selects `default`; Features order `Context | Code brain | Skills | Savings | Tools | Extensions | Rolling context | Cache`; disabling `rolling.enabled` disables dependent sliders and shows a disabled Rolling tab notice; TR labels (`Rolling bağlam`, localized labels/descriptions) verified; 0 console errors. Screenshots: `docs/screenshots/p4-rolling-archive-expand.png`, `docs/screenshots/p4-rolling-disabled.png`, `docs/screenshots/p4-brainmap-lazy.png`.


---

# Phase 5 measurements — Active Decision Register & Multi-Project Graphs (19 December 2026, working tree)

Release binaries built from this tree; Linux workspace; isolated temp `HOME`/`XDG_*`/`CORTEX_HOME` profiles. Token figures are `chars/4` estimates. These are engineering checks, not independent cost billing.

## P5-1. Decision register correctness

- **Auto/explicit supersession (unit + MCP + CLI + mock):** compact with `decisions[{key:"storage", text:"Use SQLite WAL"}]` records `d1`; a second compact with the same key records `d2` and auto-supersedes `d1`; explicit `decide` with `key:"db_engine", supersedes:["d2"]` records `d3`. Status: `active=1, superseded=2`; register shows only `- [d3] db_engine: … (supersedes d2)`.
- **Prefix stability:** block bytes before `## Active Decisions` are unchanged across supersession; earlier block bytes still contain the historical summary. Render order is header → immutable blocks → Active Decisions register → tail.
- **Atomicity / validation:** an invalid `supersedes` id inside `compact` rolls back the whole transaction (no block created, tail chunk count unchanged); unknown/already-superseded ids, invalid keys, empty/oversized text, and >20 decisions fail with validation errors.
- **Sanitization:** decision text with an API-key-like token and an instruction-injection line is redacted/sanitized, collapsed to one line, and cannot start a structural heading; nonce fence `DECISIONS BEGIN/END` stays intact.
- **Migration:** schema version is now **v6**; v3 test DBs migrate with `roll_streams.next_decision_seq` and `roll_decisions` present; a v1 legacy DB with f32 embeddings migrates to v6 (requantized to 389-byte vectors) without a nested-transaction error; existing 8-thread parallel migration test passes.

## P5-2. MCP catalog (current working tree)

| Settings state | Tools | Raw JSON bytes | chars/4 tokens (est.) |
|---|---:|---:|---:|
| Default (all feature modules on) | 12 | 9,938 | 2,485 |
| `rolling.enabled=false` | 11 | 7,676 | 1,919 |
| cumulative `+code.enabled=false` | 10 | 6,027 | 1,507 |
| cumulative `+skills.enabled=false` | 9 | 5,232 | 1,308 |
| cumulative `+extensions.enabled=false` | 8 | 4,865 | 1,216 |

`roll` tool bytes grew from 1,588 to ~2,262 (action `decide`, `key`, `supersedes`, `decisions[]` schema) while keeping the tool description under the 220-char test threshold; all rows measured directly from `tools/list` on a fresh temp profile.

## P5-3. Performance, UI and build

- Rolling actions via MCP (release, one warm stream): append first-call incl. lazy setup ~4.2 ms; compact+decision 0.55 ms; `decide` 0.31 ms; `render` 0.24 ms; `status` 0.26 ms. (Phase 4 warm timings remain in P4-3.)
- Frontend bundle (Vite production): initial JS **499.50 kB** (gzip 141.60 kB) + lazy BrainMap chunk **621.99 kB** (gzip 154.36 kB); CSS **97.44 kB** (gzip 18.34 kB). Growth from 495.26 kB is graph tabs, decision form and EN/TR strings.
- Release binaries: `target/release/cortex` **14,074,856 bytes**; `target/release/cortex-desktop` **17,583,720 bytes**.

## P5-4. Tests, security gate and GUI walkthrough

- `cargo test --workspace`: **109 tests** pass — 57 core unit + 3 API/demo + 27 integration + 7 Phase 3 + **15 security** (new MCP decision flow + v3/v1 migration assertions).
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`: clean. `scripts/security-check.sh`: **PASS** (cargo audit 0 vulnerabilities / 8 inherited warnings, npm audit 0, CSP/capability, sink/secret scan).
- Playwright dev-mock walkthrough (Chromium headless, 1440×980): Brain Map tabs start with active project; `+ Open graph` lists `pulse-billing`; switching changes graph stats (8 nodes / 23 edges); reload restores both tabs; closing active tab selects remaining tab. Rolling: compact + record `d1`, same-key decision produces register `d2 … (supersedes d1)` and status `1 active · 1 superseded`; explicit `d3` (supersedes d2) replaces active register; bad id shows action-specific error `Record decision failed: decision 'd99' not found in stream 'decisions'`; TR header renders. **0 console errors.** Screenshots: `docs/screenshots/p5-brain-tabs.png`, `docs/screenshots/p5-rolling-decisions.png`.

## Phase 6 P2 measurements (20 Dec 2026)

- **Retrieval precision fix:** with the frozen `eval-v1.json` hash unchanged, `cortex eval` is **14/14** strict fixtures (Recall@5 1.000, MRR 1.000, pack recall 1.000, negative query empty pack); `cortex eval --ab` baseline 14/14 vs RRF 14/14, `kept=false` (RRF stays opt-in/off). `retrieval_precision.rs` (4 tests) pins semantic-only morphological recall, zero-noise negative behavior, relative focus-path suffix admission, and 0/1-candidate FTS handling. Semantic-only cosine floor 0.25; relative BM25 floor 25% of best with skip when second-best <1e-3 (tiny-corpus IDF degeneracy).
- **`usage.v2` fixture (`usage-v1.json` + `prices-v1.json`):** 38 raw rows across `session_message` v2 + legacy `message` surfaces normalize to 26 assistant messages; skips: 2 duplicate ids (1 conflict), 3 missing tokens, 3 invalid tokens, 1 missing model, 3 missing cost; totals 6,041,030 tokens (cache hit ratio 74.9%), reported $12.687013 vs list-price $5.469963 on 24 priced messages (2 unpriced); cost reconciliation 21 compared, delta +$7.216130; session reconciliation 3 compared (2 matched, 1 mismatched, 1 without aggregate), delta tokens −150 / cost −$0.5000. Read-only test confirms DB bytes unchanged and no sidecar files created.
- **Live OpenCode SQLite snapshot (read-only, 20 Dec 2026 ~11:50; file 339 MB, actively written so counts drift):** release `cortex usage` took **0.464 s**; 18,719 normalized assistant messages; 1,290 duplicate ids (16 conflicts), 27 missing-token rows; tokens total 3,789,966,425 (input 88,006,197; output 13,331,876; reasoning 8,552,750; cache read 3,679,227,370; cache write 848,232; cache hit ratio 97.7%); reported cost $6.6782 on 18,719 messages; list-price estimate $34.4256 on 15,258 priced messages (3,461 unpriced); cost reconciliation on 15,258 priced+reported rows: reported $0.0649 vs computed $34.4256, delta −$34.3607; session reconciliation 249 compared (172 matched, 77 mismatched, 0 without aggregate), delta cost −$0.1425, tokens −8,824,629 (10 examples capped in report). OpenCode subscription/free rows report cost 0, which is why reported and list-price views stay separate. No writes were made to the host DB; no network was used.
- **Verification:** 167 tests (`cargo test --locked --workspace`), fmt/clippy `-D warnings` clean; independent audit of the retrieval fix found one medium issue (focus-path suffix admission) which was fixed and regression-tested in commit `e31a2ab`.

## CORE-2 — held-out retrieval baseline `heldout-v1` (20 Dec 2026, `[M]`)

Measured by `crates/core/tests/heldout_eval.rs` (run: `cargo test -p cortex-core --test heldout_eval -- --nocapture`). Frozen `crates/core/fixtures/eval-v1.json` untouched; frozen hash `434282fd…` (BLAKE3) unchanged; ranking unchanged.

- **Corpus:** seed `20261220`, generated in-test (deterministic, no external data). **300 nodes** = 30 topics × 10; each topic owns 6 synthetic words; each node = 6 own-topic words + 2 neighbour-topic words (decoy overlap) + 2 words from a shared 6-word generic pool.
- **Queries:** **50** (one per topic, `q mod 30`): 2 own-topic words; odd queries add one generic word. Relevant = the 10 nodes of the query's topic.
- **Metrics:** Recall@5 = |relevant ∩ top-5| / min(|relevant|, 5), averaged over 50 queries; MRR = mean 1/rank of first relevant hit; off-topic/query = mean number of non-relevant hits in top 5 (0–5 slots; 0.176 per slot).

| Metric | Measured | Registered target (pre-registered before the run) | Status |
|---|---|---|---|
| Recall@5 | **0.824** | ≥ 0.90 | **misses target — measured finding; target not moved** |
| MRR | **0.970** | ≥ 0.85 | meets |
| Off-topic/query | **0.880** (= 0.176 per slot) | ≤ 0.20 per slot | meets under per-slot normalisation |

- **Regression guards in test (CORE-1 must not lower them):** Recall@5 ≥ **0.80** = measured baseline 0.824 − 0.024. The registered tolerance is −0.02 (floor 0.804); the guard is therefore 0.004 looser than the registered tolerance and is recorded as such. MRR ≥ **0.96** = 0.970 − 0.01 (registered tolerance, exact). Off-topic ≤ 1.0 slot/query (upper bound only).
- **Coverage gaps vs the registration (not yet covered by this corpus):** no TR/EN cross-lingual queries or pairs, and no negative queries (empty-result check) in `heldout-v1`. Negatives are covered today only by P0-8 tests and frozen `q14_negative`.
- **Status:** `heldout-v1` is an unreviewed, provisional corpus (rules v1 were chosen after one discarded v0 run that scored 1.0 everywhere). It is **not** a canonical `eval-heldout-v1` fixture until the held-out registration review records the amendment. No ranking change may cite these numbers as a pass.

## PERF-1 — reproducible perf harness baseline (`scripts/perf.sh`, 8d84edb, `[M]`)

Reproduce: `bash scripts/perf.sh --sizes 1000,5000,25000 --runs 9 --code-files 200` (stdlib + `sqlite3` CLI; temp `CORTEX_HOME`; no live DB). Corpus: seed `20261220`, quantised 384-dim embeddings, schema v8, contentless `node_fts`. Benchmark query is a common-term worst case; **match ratio is part of every row** (a latency without its match ratio is not comparable).

| corpus (nodes) | seed | FTS match ratio | DB bytes | `search` median / p95 | `pack` median / p95 |
|---:|---|---:|---:|---:|---:|
| 1 000 | 20261220 | 0.568 (568 rows) | 1 900 544 | 5.32 / 6.21 ms | 12.11 / 13.04 ms |
| 5 000 | 20261220 | 0.559 (2 797 rows) | 8 232 960 | 15.77 / 16.36 ms | 28.30 / 62.27 ms¹ |
| 25 000 | 20261220 | 0.561 (14 033 rows) | 41 766 912 | 60.29 / 64.59 ms | 83.16 / 85.01 ms |

¹ one scheduling outlier; medians stable across two full runs (pack n=5000: 24.20 / 28.30 ms).

- `code index`: 30.1 ms first pass (200 files), 3.1 ms unchanged. Usage importer on a read-only copy of the 339 MB OpenCode DB: 185 ms wall, 34.7 MB peak RSS.
- **Not comparable** to the older "search p95 14.9 ms @ 10k" line above, which used a different fixture without a published match ratio.
- These are harness baselines for PERF-2/PERF-3 decisions; no product change is based on them in R5.

## R11–R13 catalog and trigram experiment (22 Dec 2026)

- **MCP catalog (14 tools):** default 12,911 B / 3,228 chars/4 tokens; `roll` off 13 tools 11,258 B; `code`+`skills`+`extensions`+`roll` off 10 tools 8,488 B / 2,122 tokens (measured from `tools/list`).
- **Trigram experiment (`crates/core/fixtures/trigram-v1.json`, 54 nodes / 38 queries, 32 positives + 6 negatives):** frozen eval 14/14 (BLAKE3 `434282fd…`), heldout 300/50 unchanged 0.828 Recall@5 / 0.970 MRR. Baseline Recall@5 0.906 / MRR 0.760 vs trigram 1.000 / 0.839 (+0.094 / +0.078), negatives 6/6. Latency p95 on micro fixture 1.54→6.47 ms (debug test harness); release 10,001-node synthetic check 18.4→26.2 ms (+43%); DB growth at 10k +74.1%; fixture-only VACUUM delta +19.7% is misleading because fixed schema overhead dominates. `kept=false`; `retrieval.trigram` stays off by default.
- **Trigram release benchmark method:** bulk-inserted 10,000 synthetic nodes copied from the frozen fixture (same embeddings blob, 38 fixture queries × 5 rounds) on release build; measured p95 baseline vs trigram and `VACUUM` DB size before/after `DELETE FROM node_fts_tri`. Results are local synthetic measurements, not provider billing.

## R16/R16.1 Code Atlas 3D usability (22 Dec 2026)

- **Live GUI (final release `cortex-desktop`, project `cortex`):** Code module overview shows **11 modules** (134 indexed files after `atlas.spec.ts` is indexed: rust 89, tsx 28, typescript 11, javascript 5, python 1; **625 file links**) as a 3D cloud inside the brain volume (all Code-layer points clamped to `BRAIN_ENVELOPE`; the formerly overflowing `crates/gui` node now sits inside the silhouette); module click opens `crates/core/src` (**34 files**) in a 3D lobe with clickable file labels; `crates/core/src/store.rs` ego lens puts callers left and dependencies right on a 3D shell with **76 direct neighbours** (Inspector: **5,218 lines / 122 symbols / 57,766 token baseline**, 16 calls/imports + 60 used-by). Link modes live: **Selected 33/625**, **All 398/625**, **Off 0/625** links shown (folder overview All aggregates 381/625). Both layer: **171 nodes / 644 edges** (37 memory nodes + 134 code files; 19 memory + 625 code links), 11 modules on a tilted 3D orbit; selecting linked memory `n_9021d9fda524d733` (`apps/desktop/src/views/BrainMap.tsx`) from Overview in All opens Both with **383/625** links shown, one `touches` bridge, and the memory + linked module pair framed in the safe area left of the Inspector. The historical 133-file snapshot used during implementation had 623 links; backend replication on that snapshot measured old path 993 → new 623 (cross-language 93 → 0).
- **Mock preview (Playwright):** Code overview/focus/ego/Both screenshots inspected at 1366×768, 1280×720, 1024×768 and 800×700 for label/chip/crumb clearance against the measured legend, Inspector, dock, hint and header rectangles (no overlap; with the Inspector open at ≤900 px the search box yields the header lane and tabs/crumbs stay on one line). Inspector-open search box narrows to 220 px on desktop.
- **Review queue concurrency:** `concurrent_same_review_decision_has_one_winner_and_one_event` failed once in 80–100 runs before the fix (two approvals both returned Ok and two `approved` events could be appended because the pre-checks and the UPDATE guard read inconsistent snapshots). After `BEGIN IMMEDIATE` + in-transaction validation: 400/400 repeated runs pass.
- **Tests:** full workspace **406 passed / 0 failed / 1 ignored**; `code_graph` **10/10**; Playwright **21/21** (isolated run: `gui.spec.ts` 11 + `atlas.spec.ts` 10 including narrow viewports and brain-envelope containment); `tsc --noEmit`, `node scripts/check-commands.mjs` (67 commands), `npm run build`; EN/TR key parity **865/865**; plugin `node --test` 12/12; `docs_truth` 10/10.

## R19 features against their purpose (24 Dec 2026, Linux container, release build)

Agent-side answers were observed in Claude Code 2.1.358 with a scripted fake model. No paid model was used, so nothing here shows an effect on solved tasks or on a bill.

| Feature | Before (R18) | After (R19) |
|---|---|---|
| Code search, 15 known questions: right file in the top 8 / tokens for all | 5 / 4,073 | 10 / 4,100 |
| Code search, 30 held-out questions: top 8 / top 3 | 12 / 9 | 22 / 18 |
| Grep with patterns written knowing the answer, same 15 questions | 15 / 9,919 | same |
| "Measured" savings claimed for 19 calls | about 1,071,000 tokens | 0 for code search and reads (now `potential`) |
| Co-change note, 545 real edits | on 37% of edits, 37% right | only strong pairs, about 58% right, once per agent |
| Hook after an edit, p50 (flask / this repository) | 52 / 30 ms | 43 / 26 ms |
| Prompt hook, p50 | 17–20 ms | about 21 ms |

Unchanged and measured for the first time: memory search top 1 16/24 and top 5 19/24, with a memory returned for 2 of 8 unrelated questions; skill router 41/50 with the names-only shortlist on a 559-skill catalog and 14/18 on held-out prompts; undo recovered 43 of 50 destructive commands (not `dd of=`, `python -c`, `npm run clean`, `make clean`, `ln -sf`, `patch`, `git apply`); MCP server start 13–14 ms, 10 MB idle, 24 MB at most; first index 0.24 s (flask), 0.74 s (ripgrep), 1.5 s (zod).

## Brain Map v2 — second brain FPS (28 Dec 2026)

Protocol: Playwright Chromium, 179 `requestAnimationFrame` + `performance.now()` gaps with an injected `pointermove` every 250 ms so `ACTIVE_MS = 1200` idle throttling cannot skew the sample; 2.4 s intro-tween warm-up; Both layer default and Code layer focus. Raw R16 log: [`apps/desktop/tests/brain-perf-baseline.log`](../apps/desktop/tests/brain-perf-baseline.log) (reproduced from commit `c92d592` with `git archive HEAD apps/desktop` + identical measurement spec).

| Layer | R16 baseline (`c92d592`, SwiftShader) | v2 SwiftShader | v2 hardware GPU |
|---|---|---|---|
| Both | 6.7 fps (avg 149.82 ms, p50 145.80, p95 179.60) | 24.0 fps (avg 41.69, p95 61.30) | **59.8 fps** (avg 16.72, p50 16.70, p95 17.30) |
| Code | 6.8 fps (avg 147.47 ms, p50 147.40, p95 166.80) | 31.1 fps (avg 32.18, p95 35.40) | **59.3 fps** (avg 16.87, p50 16.70, p95 17.80) |
| Occluder on / off | — | 28.4 / 28.5 fps | 59.9 / 59.9 fps |

Hardware GPU (`npx playwright test tests/brain-perf.spec.ts --headed`, `DISPLAY=:0`): `ANGLE (AMD, AMD Radeon Graphics (radeonsi renoIr ACO), OpenGL ES 3.2)` (`glxinfo -B`: accelerated yes), `qualityTier=high`. ≥45 fps interactive / 30 fps floor gates closed on hardware; SwiftShader runs a documented ≥12 fps floor.

**WebKitGTK 2.54.6 occluder gate (PASSED):** same 179-frame active-pointer rAF protocol inside a real `WebKit2.WebView` (GTK 3, `DISPLAY=:0`, hardware GL), `depthOccluderVisible: true`, `qualityTier: high`: **59.3 fps** (avg 16.86 ms, p50 17.00, p95 18.00), 19 draw calls, 1,798 triangles, `somaPoints: 46`, `satellitePoints: 468`, `ambientEdges: 84`, `ambientPulses: 84`, `atlasSource: nih-3d:3DPX-020960:2104502`. macOS WKWebView remains the only unmeasured tile-GPU target.

Visual-defect pixel measurement (real GPU output): composer stale clear-color wash `[9,15,44]` → `[0,0,1]` after `scene.background`; occluder hull reduced to mid-radius `0.62×` support shell; Both layer lit pixels 2,704 → 68,714; max sun blob ≤52 px (98 px on selection). Lateral 3/4 resting camera `HOME_POS=(2.75,0.44,1.85)`, `HOME_TARGET=(-0.14,-0.03,0.15)`.

Automated gates: Playwright 34/34 (21 pre-existing unchanged), `desktop_gate` 3/3, `docs_truth` 10/10, 67-command parity, build + smoke clean.

## Whole-codebase optimization pass (28 Dec 2026, measured)

Governing principle: most work with the fewest calls, lowest cost and fastest latency. Rust core optimizations applied without schema bump (v16) or new tools/commands: `fold_turkish`/`estimate_tokens` ASCII fast paths, `stats()` collapsed from 9 queries / 5 `nodes` scans into one `GROUP BY kind, status`, and `remember()` streaming raw quantized blobs via `cosine_query_blob` with a bounded top-6 heap instead of `load_embeddings` decoding every project embedding into a HashMap. Lazy trigram writes were **rejected**: existing tests assert `node_fts_tri` is populated even when `retrieval.trigram` is off (the flag gates query use, not writes).

Measured with `cargo build --locked --release -p cortex-cli` + `./scripts/perf.sh --sizes 1000,10000 --runs 3 --code-files 20` (before = optimization research baseline on the same harness):

| Metric (n=10,000 unless noted) | Before | After | Change |
|---|---|---|---|
| search median | 65.44 ms | **33.55 ms** | −48.7% |
| pack median | 102.00 ms | **53.33 ms** | −47.7% |
| code index first (20 files) | 12.165 ms | **7.164 ms** | −41.1% |
| code index unchanged (20 files) | 6.362 ms | **4.766 ms** | −25.1% |

`cargo test --locked --workspace`: **536 passed / 0 failed / 1 ignored**; `desktop_gate` 3/3; `docs_truth` 10/10.

Frontend optimization pass (same day, `Muse Ember 1.1`): non-default views converted to `lazy()`; module-level LRU `(projectId, refreshKey)` cache for `graph` + `overview` with in-flight dedup and invalidation on review mutations (no refetch on layer toggle or view remount); `updateOverlay` scratch-object/rect pooling and change-only DOM style writes; `playwright.config.ts` reuses an existing local Vite server (`!process.env.CI`). Initial `index` chunk **525.59 kB / 148.67 kB gzip → 395.64 kB / 121.97 kB gzip (−26.70 kB gzip)**. Real AMD hardware GPU after: **60.0 fps**, `qualityTier=high`; Playwright 34/34, 67-command parity, build + smoke green.

## R20 whole-project audit (29 Dec 2026)

Old and new release builds took turns, 15 measured runs each, on two copies of the same real database (79 memories, 3,341 symbols). Compare the columns, not the absolute values. Output size was the same in every row but two (`status` one byte less, English search four bytes more).

| Command | Before (median ms) | After (median ms) |
|---|---:|---:|
| Session start hook | 51.0 | 40.3 |
| Prompt hook | 27.0 | 21.5 |
| After-edit hook | 31.2 | 14.1 |
| `status` | 34.5 | 15.0 |
| `search`, English | 22.7 | 13.5 |
| `search`, Turkish, code index up to date (9 runs, one build after the other) | 40.6 | 14.3 |
| `search`, Turkish, a hit's file changed since indexing | 41.7 | 35.3 |
| `pack --preview` | 81.7 | 22.8 |

- `cortex` binary: 17,065,192 to 17,257,448 bytes (+1.1%).
- Peak memory of `pack`: 25 to 15 MB; the other commands stayed at 15 to 17 MB.
- Session-start text, `pack --preview` and the MCP tool list were byte-identical in three runs each.
- MCP tool list: 12,171 to 12,301 bytes (about 3,076 tokens). Without `roll` 10,648 bytes. The list grew because two actions are now described.
- Built-in retrieval test: 14 of 14 before and after. It is too easy to show a difference.
- Rust tests: 523 passed before, 610 passed after, 1 ignored. The four new files `honest_answers`, `skill_edges`, `safety_edges` and `code_answers` (54 tests) were run on the old code: 52 fail there (one of them never ends), and two guard behaviour that was already right.
- Not measured: the effect on a real model's bill or success rate.

## R21 paired test: the same task with and without Cortex (29 Dec 2026)

12 small tasks in one small Python project, 3 repeats, 36 pairs, 72 runs per test. Both arms used the same model (`deepseek-v4.1-flash` through OpenCode); the agent had no shell. The ranges are 95% intervals from resampling the tasks. Ratios are Cortex divided by no Cortex, so above 1 means Cortex used more.

| | Before the R21 changes | After |
|---|---|---|
| Solved, without / with Cortex | 31 / 33 of 36 | 30 / 33 of 36 |
| Cost | 1.19 (1.04–1.37) | 1.06 (0.96–1.17) |
| Model calls | 1.19 (1.09–1.31) | 1.03 (0.97–1.09) |
| Seconds | 1.28 (1.15–1.45) | 1.05 (0.92–1.21) |
| New input tokens | 1.14 (0.95–1.38) | 1.08 (0.96–1.22) |
| Output tokens | 1.20 (1.06–1.40) | 1.02 (0.89–1.16) |
| Cost per solved task | 1.12 (0.85–1.37) | 0.96 (0.76–1.13) |

After the changes, by kind of task: single tasks cost 0.98 (0.92–1.09), chains of tasks 1.09 (0.94–1.28) with 9 instead of 6 of 12 solved, tasks with an outdated memory 1.11 (1.02–1.20).

What this does not show: that Cortex saves money, that it solves more tasks (the difference is 3 runs), or how it does on a large project or with another model. The changes were found on these same 12 tasks, so the second column is not an independent confirmation. A decision needs new tasks that were not used for tuning.

### Skill router (same day)

| Set | Wrong or right cards before | After |
|---|---|---|
| 40 ordinary requests, wrong card shown | 14 | 2 |
| 22 held-out ordinary requests, wrong card shown | 12 | 2 |
| 38 requests whose skill is not installed, wrong card shown | 18 | 3 |
| 13 requests with a fitting skill, right card shown | 13 | 13 |
| 13 held-out requests with a fitting skill, right card shown | 11 | 12 |

### Unrelated questions (30 Dec 2026)

`cargo test -p cortex-core --test unrelated_questions -- --nocapture`: 36 questions in English and Turkish that have nothing to do with the project, against the 60 memories of the hard retrieval set. Before: 13 brought a memory, all through filler words. After listing those words: 5, each through one ordinary word such as `dakika`. The answerable questions did not change (recall 1.000, MRR 0.933 and 0.967; held-out set 0.828). The misses of both halves were read while the words were chosen, so 5 of 36 is not an independent estimate.

Two language models that did not know the rules then wrote new questions against the same memories (`evals/abstention.jsonl`). On the first 40 unrelated questions, 19 brought a memory: the 5 of 36 above had flattered the search. In nearly every case one ordinary word was shared. A context pack now stays empty when no memory shares more than one ordinary word with a task of four or more words, is named by file or is similar in meaning; it says how many it left out and that `search` shows them.

| Questions | Pack brings a memory | Right memory in the pack |
|---|---|---|
| 40 unrelated, used to choose the rule | 0 (before: 19) | |
| 50 unrelated, written afterwards | 1 | |
| 50 answerable, written afterwards | | 50 |

An explicit `search` keeps the weak matches: 21 of the 50 later unrelated questions still get one. Questions of one to three words are not covered by the rule. All of this is one set of 60 memories; a store with thousands shares more words with any question.

### Code search (30 Dec 2026)

`cargo test -p cortex-core --test code_search_eval -- --nocapture`: 40 questions about this repository in `evals/code_search.jsonl`, half used while tuning and half set aside.

| Set | Right file in the first 3 | In the first 8 |
|---|---|---|
| Used while tuning | 13 to 17 of 20 | 15 to 19 of 20 |
| Set aside | 8 to 15 of 20 | 13 to 15 of 20 |

Since R22 the test leaves out `crates/server`, which came after the questions. With it, 29 of 40 are in the first three (15 and 14) and 34 of 40 in the first eight (19 and 15): the server has its own `secret` and `App`, which push the expected file down a place or two.

All questions are about one repository and were written by the people who changed the search, so this does not show how it does in other projects.

It does worse there. Two language models wrote 36 questions about tokio, the three.js sources and parts of the Python library: the right file was in the first three 16 times and in the first eight 24 times (67%; the goal is 87%). Most misses use other words than the code ("maximum time limit" for `timeout`) or ask in Turkish about English code. Eleven settings of two ideas, weighing rare words more and adding evidence from the whole file, were tried. The first three rose from 16 to between 17 and 20 of 36, but the first eight stayed at 23 or 24, the questions of the author used for choosing did not gain on both counts, and nearly all settings lost places on the set-aside questions here. Neither idea was kept. The other projects are not in this repository, so this measurement has no script.

### Your own text model and the server program (30 Dec 2026, R22)

Measured with `embeddinggemma:300m-qat-q8_0` (338 MB) in Ollama on a processor with 6 cores, without a graphics card. Cortex contains no model; these numbers are for somebody who connects one.

| Right place found | By words | With the model |
|---|---|---|
| 30 memory questions in other words than the memory, among the first 5 | 4 | 15 |
| 80 memory questions that share words with it, first | 76 | 79 |
| 76 code questions, first | 34 | 44 |
| the same, among the first 5 | 55 | 63 |
| the same, among the first 8 | 56 | 68 |

Of 90 questions without a fitting memory, 40 got one by words and 41 with the model. The code questions are the 40 of this repository and 36 about parts of the Python library, three.js and tokio. In the development half of this repository the model lost one place among the first 5.

- *Limit.* A similarity counts when it is above 99 % of the unrelated built-in pairs. With the closest unrelated pair as limit, 8 instead of 15 of the 30 were found, because of one odd pair; at 97 % the code questions lost two places among the first 5. The 30 questions were written for this measurement and the limit was chosen with them, so other questions may gain less.
- *Speed.* 6 to 11 texts per second, once per text: a project with 5,000 functions takes about 8 to 15 minutes in the background. Texts go in small batches when the model is slow, so a question waits 0.6 seconds at most meanwhile (measured), otherwise under 0.1. With 32 at once, questions gave up on the model. Memory: about 460 MB in Ollama.
- *Again:* `crates/link/tests/real_model.rs` says how.

Reasons on Brain Map links, on four real projects of 174 to 756 files: 4 to 10 % more data for the map, read in 53 to 74 ms in total. Links found by function name only: 510 of 1,259 in this repository, 1,184 of 2,339 in tokio, 388 of 3,004 in three.js and all 493 in the Python library.

Python imports, followed since then: in the same Python library (174 files), 537 of the 540 imports between its files that Python's own parser finds, and none that is not there. 243 of its 780 links still come from a function name only.

Chat, with `qwen3.5:4b` (3.3 GB, about 4 GB of memory, same computer): about 8 tokens per second. One sentence took 44 seconds while the model thought first; the server now asks it not to. Eight questions about six invented memories, twice each, judged once and without a second reader: with the text of the context pack 4 of 16 answers were wrong, among them a memory turned into its opposite; with plain notes 2; with plain notes and little randomness 1. A small model can still be wrong, so the page names the memories an answer got. One model and few questions: a direction, not a proof.

Server program, release build: 4 MB, about 6 MB of memory while idle (measured before chat was added). The `.deb` was installed, started, stopped and removed in an Ubuntu 24.04 container without network. Tried without a desktop, as a temporary service, and in Chromium at 900 and 360 pixels width in both languages. The system commands for the start at boot were replaced by stand-ins in that trial, so one real restart of a computer is still to be tried.

### Reproducing the numbers

`scripts/measure.sh` prints the system, the retrieval and code search results, the sizes and the speed; `quality`, `sizes` or `speed` runs one part. Speed includes the start of the program for every call.

## R22, end of the round (31 Dec 2026)

`scripts/measure.sh`, all parts, release build, AMD Ryzen 5 4500U, Linux 7.4, Rust 1.100.1. The changes of the round did not make the answers worse or slower than on 30 December.

| What | Result |
|---|---|
| Held-out memory questions | Recall@5 0.828, MRR 0.970, unchanged |
| Hard set, set aside | Recall@5 1.000, MRR 0.967 |
| Unrelated questions whose pack brings a memory | 0 of 40 chosen, 1 of 50 new; answers kept 50 of 50 |
| Code search, right file in the top 8 | 19 of 20 (tuning), 16 of 20 (set aside) |
| Program `cortex` | 23,501,672 bytes |
| Tool list, default settings | 13 tools, 11,042 bytes |
| Code index of this repository | 411 files, 7,653 symbols, 56,168 links in 2.0 s |
| Search, median of 9, with program start | 8.2 ms (1,000 memories), 34.1 ms (10,000) |
| Context pack, median of 9, with program start | 15.0 ms (1,000), 49.0 ms (10,000) |
| Code index of 200 files | 33 ms first, 6 ms unchanged |
| Tests | 1,019 Rust tests; 95 checks in a virtual machine (administrator helper and remote desktop) |

Not measured: whether known errors, lasting instructions and memories for every project save work in real sessions. The second is off by default for that reason.

## Standards for agents, cost and honest checks (31 Dec 2026)

DeepSeek V4.1 Flash through its own API in OpenCode, no terminal for the agent, off-peak list prices. Eight small tasks on a Python project with 26 hidden tests for behaviour that the request does not name, three repeats each; intervals resample the tasks. The rules were written before the runs. All runs together cost about 2.9 dollars.

| Arm (first build, 24 runs each) | Hidden tests for unsaid behaviour | Cost against no help | Lines added (median) |
| --- | --- | --- | --- |
| No help | 92% | 1.00 | 21 |
| Short standard (name 3 to 8 behaviours first) | 94% | 1.11 (0.99 to 1.24) | 55 |
| Strict standard (17 rules) | 94% | 1.44 (1.31 to 1.60) | 116 |
| Cortex | 91% | 1.18 (1.05 to 1.32) | 24 |
| Cortex + short standard | 94% | 1.33 (1.20 to 1.46) | 54 |
| Cortex + strict standard | 96% | 1.81 (1.59 to 2.03) | 136 |

No standard shows a proven gain in quality here; the tasks were too easy to show one (92% without help), so this does not prove that standards are useless. What they cost is clear. No standard is built in.

- **Cost of Cortex, second build, 12 older tasks, 36 pairs:** 1.13 (1.03 to 1.26). Single tasks 1.21 (1.14 to 1.38), above the limit of 1.05 that was set before. Chains of tasks 1.09 (0.93 to 1.31), 9 instead of 7 of 12 solved; cost per solved chain 0.85 (0.32 to 1.31), not a proven saving.
- **Checks that were never run:** in the first build 30 calls asked Cortex to run a check that nobody had allowed. Taking that option away raised untrue passes from 6 to 15 of 24 sessions. With `not_run` they were 11, and with the answer "Cortex saw no such run" and the way to take a pass back, 1. Then 24 of 24 agents told the user that the tests had not been run, against 9 of 24 without Cortex.

### Which code depends on a record (31 Dec 2026)

A larger Python project (81 files, 4,700 lines) in which other modules hold customer, product, supplier and order keys under other names (`buyer`, `account`, `article`, `vendor`). Seven tasks delete, rename or merge such a record, two have nothing hidden. The tasks name none of the dependent data. 108 runs, four for each task and arm, in folders that the arm had used before; DeepSeek V4.1 Flash, no terminal, off-peak prices, 0.90 dollars. The plan was written before the runs. The tasks were written by the makers of the note.

| Arm | Hidden tests for unsaid behaviour, seven tasks | Cost against no help, all nine |
| --- | --- | --- |
| No help | 72% | 1.00 |
| Cortex | 69% | 1.04 (0.96 to 1.15) |
| Cortex + `code.dependents_note` | 95% | 1.22 (1.10 to 1.37) |

- Against Cortex without the note: +26 points (+10 to +46) at 1.17 times the cost (1.06 to 1.26). In the two tasks with nothing hidden there was no extra cost.
- In all 7 runs that still missed a hidden test with the note, the agent had kept the data on purpose and told the user.
- The plan asked for a gain above 0 and a cost rise below 5%. The gain is there, the cost limit is missed. The note is on by default all the same, because a run with everything right became cheaper (below); this was decided after the results were known. `cortex settings set code.dependents_note false` turns it off.
- **Limits:** one Python project and one model (DeepSeek V4.1 Flash), with tasks written by the makers of the note. Other languages, real projects and other models are not measured; the gain may be smaller there.
- The note reads the index only: about 20 ms on 339 files. It says nothing when 25 or more files know the word.
- In known project folders the extra cost of Cortex itself is 1.04 here; about half of the earlier 1.14 to 1.23 was the tool list, which a new folder pays once.
- Seven tasks, everything right: 12 of 28 runs without help, 12 with Cortex, 21 with the note; cost for each such run 0.021, 0.022 and 0.015 dollars.
- **Saving less at the end of a task:** four chains of two tasks, where the second needs what was said in the first, three runs each: 9 of 12 solved with the earlier wording and 9 with the new one, at 0.92 times the cost.
