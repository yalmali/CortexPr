import test from "node:test";
import assert from "node:assert/strict";
import { cortexDbPath, PLUGIN_VERSION, setupCortexPlugin } from "./index.js";

// Platform DB path matrix (mirrors crates/core/src/config.rs default_data_dir).
test("CORTEX_HOME wins on every platform", () => {
  for (const p of ["linux", "darwin", "win32"]) {
    assert.equal(cortexDbPath({ CORTEX_HOME: "/ch" }, p), "/ch/cortex.db");
  }
});

test("XDG_DATA_HOME second", () => {
  assert.equal(
    cortexDbPath({ XDG_DATA_HOME: "/xdg" }, "linux"),
    "/xdg/cortex/cortex.db",
  );
});

test("win32 APPDATA honoured", () => {
  assert.equal(
    cortexDbPath({ APPDATA: "C:/Users/u/AppData/Roaming", USERPROFILE: "C:/Users/u" }, "win32"),
    "C:/Users/u/AppData/Roaming/cortex/cortex.db",
  );
});

test("macOS Library/Application Support", () => {
  assert.equal(
    cortexDbPath({ HOME: "/Users/u" }, "darwin"),
    "/Users/u/Library/Application Support/cortex/cortex.db",
  );
});

test("Linux .local/share default", () => {
  assert.equal(
    cortexDbPath({ HOME: "/home/u" }, "linux"),
    "/home/u/.local/share/cortex/cortex.db",
  );
});

test("no home at all -> null (fail-open, never cwd)", () => {
  assert.equal(cortexDbPath({}, "linux", () => ""), null);
});

// Dead execute.before branch removed (SEC-4): only the failure-hint hook remains.
test("registers no execute.before hook (dead branch removed)", async () => {
  const toolHooks = [];
  const sessionHooks = [];
  const ctx = {
    location: { project: { canonical: "/tmp/does-not-exist-sec4" } },
    session: {
      hook: async (name) => sessionHooks.push(name),
      instructions: { entry: { put: async () => {} } },
    },
    tool: { hook: async (name) => toolHooks.push(name) },
  };
  const dispose = await setupCortexPlugin(ctx);
  assert.deepEqual(toolHooks, ["execute.after"]);
  assert.deepEqual(sessionHooks.sort(), ["compaction", "context"]);
  assert.equal(typeof dispose, "function");
  dispose();
});

test("plugin version bumped", () => {
  assert.equal(PLUGIN_VERSION, "0.3.0");
});
