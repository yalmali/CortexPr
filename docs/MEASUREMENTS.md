# Measurements & verification log

All numbers below were measured in this workspace on **18 December 2026** on Linux (14 GiB RAM, Rust 1.100.1, debug builds unless noted). They are engineering sanity checks on the prototype, not independent production benchmarks. Token figures are estimates (`ceil(chars/4)`) unless stated otherwise. Re-run with your own data before making cost decisions.

**Historical sections 1–7 describe v0.1 (7 tools, 49 tests, f32 embeddings).** Phase 3 measurements are in **P3-1 … P3-7**; Phase 4 measurements (rolling context, optimization, security gate) are in **P4-1 … P4-5**; current Phase 5 measurements (decision register, multi-project graph tabs) are in **P5-1 … P5-4** at the end of this file.

## 1. MCP server end-to-end (debug binary, temp data dir)

Scenario: OpenCode-style MCP client spawns `cortex mcp` in a temp workspace; calls `initialize`, `tools/list`, `remember` (source, fact, invalid verified claim, dead end), `context_pack`, `checkpoint`, `verify` (fail → auto-rollback), `hygiene`.

| Step | Latency | Result |
|---|---|---|
| `initialize` round-trip | **3.4 ms** | serverInfo `cortex 0.1.0`; `instructions` 170 chars in this v0.1 run (current R15 value: 458 chars); protocol version negotiation: 2025-11-25 (default), 2025-06-18, 2025-03-26, 2024-11-05; unknown requests fall back to 2025-11-25; `server/discover` returns -32601 so OpenCode falls back to `initialize` in the same process (verified live by R17) |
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
