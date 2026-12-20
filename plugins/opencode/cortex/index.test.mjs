import test from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import assert from "node:assert/strict";
import {
  cortexDbPath,
  normalizeProjectPath,
  PLUGIN_VERSION,
  readCortexState,
  setupCortexPlugin,
} from "./index.js";

// Platform DB path matrix (mirrors crates/core/src/config.rs default_data_dir).
test("CORTEX_HOME wins on every platform", () => {
  for (const p of ["linux", "darwin", "win32"]) {
    assert.equal(cortexDbPath({ CORTEX_HOME: "/ch" }, p), path.normalize("/ch/cortex.db"));
  }
});

test("XDG_DATA_HOME second", () => {
  assert.equal(
    cortexDbPath({ XDG_DATA_HOME: "/xdg" }, "linux"),
    path.normalize("/xdg/cortex/cortex.db"),
  );
});

test("win32 APPDATA honoured", () => {
  assert.equal(
    cortexDbPath({ APPDATA: "C:/Users/u/AppData/Roaming", USERPROFILE: "C:/Users/u" }, "win32"),
    path.normalize("C:/Users/u/AppData/Roaming/cortex/cortex.db"),
  );
});

test("macOS Library/Application Support", () => {
  assert.equal(
    cortexDbPath({ HOME: "/Users/u" }, "darwin"),
    path.normalize("/Users/u/Library/Application Support/cortex/cortex.db"),
  );
});

test("Linux .local/share default", () => {
  assert.equal(
    cortexDbPath({ HOME: "/home/u" }, "linux"),
    path.normalize("/home/u/.local/share/cortex/cortex.db"),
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
  assert.equal(PLUGIN_VERSION, "0.3.1");
});

test("Windows project paths normalize case, slashes and verbatim prefixes", () => {
  assert.equal(
    normalizeProjectPath("C:\\Users\\Demo\\Repo\\", "win32"),
    "c:/users/demo/repo",
  );
  assert.equal(
    normalizeProjectPath("c:/users/demo/repo", "win32"),
    "c:/users/demo/repo",
  );
  assert.equal(
    normalizeProjectPath("\\\\?\\C:\\Users\\Demo\\Repo", "win32"),
    "c:/users/demo/repo",
  );
  assert.equal(
    normalizeProjectPath("\\\\?\\UNC\\Server\\Share\\Repo\\", "win32"),
    "//server/share/repo",
  );
});

test("POSIX project paths stay case-sensitive and trailing slash is ignored", () => {
  assert.equal(
    normalizeProjectPath("/definitely-missing-cortex-test/Home/Demo/Repo/", "linux"),
    "/definitely-missing-cortex-test/Home/Demo/Repo",
  );
});

test("readCortexState matches stored project root despite Windows path style", async (t) => {
  let sqlite;
  try {
    sqlite = await import("node:sqlite");
  } catch {
    t.skip("node:sqlite unavailable (plugin runtime uses bun:sqlite in OpenCode)");
    return;
  }
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cortex-plugin-"));
  const dbPath = path.join(dir, "cortex.db");
  try {
    const db = new sqlite.DatabaseSync(dbPath);
    db.exec(`
      CREATE TABLE projects (id TEXT PRIMARY KEY, root_path TEXT, updated_at INTEGER);
      CREATE TABLE roll_decisions (project_id TEXT, stream TEXT, seq INTEGER, key TEXT, text TEXT, status TEXT, updated_at INTEGER);
      CREATE TABLE checkpoints (id TEXT, project_id TEXT, created_at INTEGER);
    `);
    const storedRoot =
      process.platform === "win32"
        ? `${dir.replace(/\\/g, "/").toUpperCase()}/`
        : `${dir}/`;
    db.prepare("INSERT INTO projects VALUES (?, ?, ?)").run("p_test000000000001", storedRoot, 10);
    db.prepare("INSERT INTO roll_decisions VALUES (?, ?, ?, ?, ?, ?, ?)").run(
      "p_test000000000001",
      "work",
      1,
      "storage",
      "Use SQLite WAL for local storage",
      "active",
      11,
    );
    db.prepare("INSERT INTO checkpoints VALUES (?, ?, ?)").run(
      "c_test000000000001",
      "p_test000000000001",
      12,
    );
    db.close();
    const state = readCortexState(dir, dbPath);
    assert.equal(state?.projectId, "p_test000000000001");
    assert.equal(state?.decisions[0]?.text, "Use SQLite WAL for local storage");
    assert.equal(state?.checkpointId, "c_test000000000001");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
