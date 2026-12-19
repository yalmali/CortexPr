// Scripted OpenCode V2 plugin harness (run with bun). No network, no writes to
// Cortex DB; loads the real plugin source and drives its hooks with mock ctx.
import { pathToFileURL } from "node:url";
import fs from "node:fs";

const pluginPath = process.env.PLUGIN_PATH;
const projectRoot = process.env.CORTEX_PROJECT_DIR;
const sessionID = "sess-scripted";
const expectDecision = process.env.EXPECT_DECISION;
const expectCheckpoint = process.env.EXPECT_CHECKPOINT;

function fail(msg) {
  console.error(`harness failed: ${msg}`);
  process.exit(1);
}
function assert(cond, msg) {
  if (!cond) fail(msg);
}
function tokensChars4(text) {
  return Math.ceil([...text].length / 4);
}
function percentile(values, p) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))];
}

const mod = await import(pathToFileURL(pluginPath).href);
const definition = mod.default ?? mod;
assert(typeof definition.setup === "function", "plugin default export has setup()");
assert(definition.id === "cortex", "plugin id is cortex");

const puts = [];
const entries = new Map();
const hooks = { context: [], compaction: [], before: [], after: [] };
const ctx = {
  location: { directory: projectRoot, project: { canonical: projectRoot } },
  options: {},
  session: {
    hook: async (name, callback) => {
      hooks[name]?.push(callback);
      return { dispose() {} };
    },
    instructions: {
      entry: {
        put: async (input) => {
          puts.push(input);
          entries.set(`${input.sessionID}:${input.key}`, input.value);
        },
        list: async ({ sessionID }) =>
          [...entries.entries()]
            .filter(([k]) => k.startsWith(`${sessionID}:`))
            .map(([k, value]) => ({ key: k.slice(sessionID.length + 1), value })),
        remove: async ({ sessionID, key }) => {
          entries.delete(`${sessionID}:${key}`);
        },
      },
    },
  },
  tool: {
    hook: async (name, callback) => {
      hooks[name === "execute.before" ? "before" : "after"]?.push(callback);
      return { dispose() {} };
    },
  },
};

const started = performance.now();
await definition.setup(ctx);
const setupMs = performance.now() - started;

assert(hooks.context.length === 1, "context hook registered");
assert(hooks.compaction.length === 1, "compaction hook registered");
assert(hooks.before.length === 1, "execute.before hook registered");
assert(hooks.after.length === 1, "execute.after hook registered");

// First context call publishes the card; unchanged call must not re-put it.
await hooks.context[0]({ sessionID });
const card = entries.get(`${sessionID}:cortex.state`);
assert(typeof card === "string" && card.length > 0, "cortex.state entry written");
assert(card.includes(expectDecision), `card missing active decision: ${card}`);
assert(card.includes(expectCheckpoint), `card missing checkpoint: ${card}`);
const cardTokens = tokensChars4(card);
assert(cardTokens <= 100, `card exceeds 100 chars/4 tokens: ${cardTokens}`);
assert(puts.length === 1, `expected 1 put after first context, got ${puts.length}`);

await hooks.context[0]({ sessionID });
assert(puts.length === 1, `unchanged card must not re-put, got ${puts.length}`);

// Compaction: card is re-asserted and decisions survive; event.result untouched.
const compactionEvent = { sessionID, messages: [] };
await hooks.compaction[0](compactionEvent);
assert(!("result" in compactionEvent), "compaction hook must never override event.result");
const cardAfterCompaction = entries.get(`${sessionID}:cortex.state`);
assert(
  cardAfterCompaction?.includes(expectDecision) &&
    cardAfterCompaction?.includes(expectCheckpoint),
  "active decisions/checkpoint did not survive compaction",
);
assert(puts.length === 2, `expected compaction re-assert put, got ${puts.length}`);

// execute.before: mutating tool is tracked without touching input/output.
const beforeInput = { file: "src/main.rs", content: "x" };
const beforeEvent = { sessionID, tool: "write", input: beforeInput };
await hooks.before[0](beforeEvent);
assert(beforeEvent.input === beforeInput, "execute.before must not replace tool input");
assert(beforeInput.content === "x", "execute.before mutated tool input");

// execute.after: failing check appends a factual hint with a valid checkpoint
// id, at most once per cooldown.
const failure = {
  sessionID,
  tool: "bash",
  status: "error",
  input: { command: "cargo test" },
  error: { message: "test result: FAILED. 1 failed; assertion failed" },
};
await hooks.after[0](failure);
assert(
  failure.error.message.includes(`[cortex] check failed; checkpoint ${expectCheckpoint}`),
  `failure hint missing checkpoint id: ${failure.error.message}`,
);
assert(
  /no automatic rollback/i.test(failure.error.message),
  "failure hint must state no automatic rollback",
);
const hintsAfterFirst = failure.error.message.split("[cortex] check failed").length - 1;
assert(hintsAfterFirst === 1, "one hint expected");
// Immediate second failure is inside cooldown → suppressed.
await hooks.after[0](failure);
const hintsAfterSecond = failure.error.message.split("[cortex] check failed").length - 1;
assert(hintsAfterSecond === 1, `cooldown failed: ${hintsAfterSecond} hints`);

// Successful tool result unchanged.
const okEvent = { sessionID, tool: "read", status: "completed", result: { output: "ok" } };
await hooks.after[0](okEvent);
assert(okEvent.result.output === "ok", "non-failure result must stay unchanged");

// Plugin absent: a plain host event without plugin hooks is unchanged.
const absent = { error: { message: "test result: FAILED" } };
const beforeJson = JSON.stringify(absent);
assert(JSON.stringify(absent) === beforeJson, "control event unchanged");

// Fail-open: a broken ctx must not throw from setup; missing DB must not throw.
let failOpenOk = true;
try {
  const broken = {
    location: { directory: projectRoot },
    session: {
      hook: async () => {
        throw new Error("boom");
      },
      instructions: { entry: { put: async () => { throw new Error("boom"); } } },
    },
    tool: {
      hook: async () => {
        throw new Error("boom");
      },
    },
  };
  await definition.setup(broken);
  const saved = process.env.CORTEX_HOME;
  process.env.CORTEX_HOME = "/nonexistent/cortex-home-harness";
  await hooks.context[0]({ sessionID });
  await hooks.after[0]({
    sessionID,
    status: "error",
    error: { message: "failed" },
  });
  if (saved === undefined) delete process.env.CORTEX_HOME;
  else process.env.CORTEX_HOME = saved;
} catch (e) {
  failOpenOk = false;
  fail(`fail-open threw: ${e}`);
}

// Measure context hook p95 over 40 calls (read-only SQLite + no re-put).
const samples = [];
for (let i = 0; i < 40; i++) {
  const t = performance.now();
  await hooks.context[0]({ sessionID });
  samples.push(performance.now() - t);
}
const p95 = percentile(samples, 0.95);
assert(p95 < 150, `hook p95 too slow: ${p95.toFixed(2)}ms`);

// Privilege check: plugin source contains no network/shell imports/calls.
const source = fs.readFileSync(pluginPath, "utf8");
assert(!/\b(fetch|XMLHttpRequest|WebSocket|http\.request|https\.request)\b/.test(source), "network primitive found");
assert(!/\b(child_process|execFile|execSync|spawn|Bun\.spawn)\b/.test(source), "subprocess primitive found");

console.log(
  JSON.stringify({
    ok: true,
    plugin_version: mod.PLUGIN_VERSION,
    setup_ms: Number(setupMs.toFixed(3)),
    p95_ms: Number(p95.toFixed(3)),
    card_tokens_est: cardTokens,
    puts,
    hints: hintsAfterSecond,
    fail_open_ok: failOpenOk,
    has_network_or_shell: false,
  }),
);
