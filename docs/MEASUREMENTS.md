# Measurements & verification log

All numbers below were measured in this workspace on **18 December 2026** on Linux (14 GiB RAM, Rust 1.100.1, debug builds unless noted). They are engineering sanity checks on the prototype, not independent production benchmarks. Token figures are estimates (`ceil(chars/4)`) unless stated otherwise. Re-run with your own data before making cost decisions.

## 1. MCP server end-to-end (debug binary, temp data dir)

Scenario: OpenCode-style MCP client spawns `cortex mcp` in a temp workspace; calls `initialize`, `tools/list`, `remember` (source, fact, invalid verified claim, dead end), `context_pack`, `checkpoint`, `verify` (fail → auto-rollback), `hygiene`.

| Step | Latency | Result |
|---|---|---|
| `initialize` round-trip | **3.4 ms** | serverInfo `cortex 0.1.0`; `instructions` now 170 chars; protocol version negotiation: 2025-11-25 (default), 2025-06-18, 2025-03-26, 2024-11-05; unknown requests fall back to 2025-11-25; `server/discover` returns -32601 so OpenCode falls back to `initialize` in the same process (verified live by R17) |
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
- Direct `tools/list` cost is 4,170 bytes JSON (~952 o200k tokens, ~1,043 by chars/4) when full schemas are exposed; in OpenCode Code Mode the tools are listed compactly in the catalog (R17 live measurement: ~9 marginal tokens on 2.5.0, ~2 on 2.6.3), so the per-request cost is far lower. The skill description is ~35–50 tokens; the ~3.6 KB skill body (~900 o200k tokens) loads only on invocation.

## 5. Frontend and Tauri checks

- `npm run build` in `apps/desktop` (`tsc` strict + Vite 8): passes with zero TypeScript errors. Production bundle (mock excluded via dynamic import): JS 1,027.93 kB (gzip 270.13 kB), CSS 82.60 kB (gzip 15.81 kB), built in ~0.45 s.
- Browser-development verification (Playwright Chromium 161, software WebGL): all 8 views navigated (Overview, Brain Map, Context Lab, Truth Ledger, Checkpoints, Workspace, Connect, Settings) with **0 console/page errors**; Brain Map rendered a WebGL canvas with instanced neurons/synapses; search selected a node and opened the inspector; Context Lab generated a pack; EN↔TR switch worked. Screenshots in `docs/screenshots/`.
- Tauri backend: `cargo check -p cortex-gui` and `cargo clippy -p cortex-gui -- -D warnings` clean; `cargo build -p cortex-gui --features tauri/custom-protocol` succeeded (debug, ~1m10s) and the binary launched with a temp `CORTEX_HOME` demo project for 12 s with no stderr errors. Release build (`--release --features tauri/custom-protocol`) succeeded in ~3m27s on the first build (1m08s incremental rebuild after the final frontend build); output binary `target/release/cortex-desktop` is **11 MB** (stripped).
- **Final release launch:** the rebuilt release binary ran for 10 s against a temp `CORTEX_HOME` demo project with `RUST_LOG=warn`; no stderr output and exit was only the external `timeout` (124).
- Not yet verified in this environment: native window interaction/screenshots inside WebKitGTK (only process launch with embedded assets + browser WebGL rendering), production CSP behavior inside a real WebKitGTK window, macOS/Windows builds, signed installers, and 10k-node 3D FPS.

## 6. What is intentionally *not* claimed

- Token counts are estimates, not tokenizer counts for a specific model.
- Latency was measured on tiny datasets (single-user prototype); performance at 10k–100k nodes requires the planned benchmarks (column-projected queries, ANN vector index, incremental snapshots).
- The independent research/audit findings (user's OpenCode usage, token/Go/DeepSeek economics, halo/accuracy/context/quality research, security audit) live in `` and ``; numbers there are from those reports and their cited sources, not from this prototype.
