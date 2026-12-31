// Cortex OpenCode plugin v0.4.0 — fail-open, local, read-only, no network or shell.
//
// - Reads Cortex's local SQLite DB read-only via bun:sqlite (node:sqlite fallback
//   for tests / Node-run harnesses).
// - Publishes a compact (<100 token) persistent session instruction card with
//   a note-taking reminder, the newest decisions + latest checkpoint id
//   (survives compaction).
// - Appends a factual failing-check hint carrying the latest checkpoint id at
//   most once per cooldown; never auto-rolls back and never blocks a tool.
// - Every hook and setup is wrapped in try/catch; failures are silent no-ops.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

let Database = null;
try {
  ({ Database } = await import("bun:sqlite"));
} catch {
  try {
    const { DatabaseSync } = await import("node:sqlite");
    Database = class NodeSqliteDatabase {
      constructor(filename, options = {}) {
        this.db = new DatabaseSync(filename, {
          readOnly: Boolean(options.readonly ?? options.readOnly ?? false),
        });
      }
      query(sql) {
        return this.db.prepare(sql);
      }
      close() {
        this.db.close();
      }
    };
  } catch {
    // Non-Bun/Node runtime or missing SQLite builtin: load as a fail-open no-op plugin.
  }
}

export const PLUGIN_VERSION = "0.4.0";
export const MAX_CARD_CHARS = 380; // ≤100 chars/4 tokens with margin
export const FAILURE_HINT_COOLDOWN_MS = 30_000;

/// Mirrors CorePaths::default_data_dir (crates/core/src/config.rs) so the
/// plugin finds the same DB on all supported platforms:
/// CORTEX_HOME → XDG_DATA_HOME/cortex → (win32) APPDATA/cortex →
/// darwin: HOME/Library/Application Support/cortex → HOME/.local/share/cortex.
/// Exported with injectable env/platform/homedir for unit tests.
export function cortexDbPath(
  env = process.env,
  platform = process.platform,
  homedir = () => os.homedir(),
) {
  const home = env.CORTEX_HOME?.trim();
  if (home) return path.join(home, "cortex.db");
  const xdg = env.XDG_DATA_HOME?.trim();
  if (xdg) return path.join(xdg, "cortex", "cortex.db");
  if (platform === "win32") {
    const appdata = env.APPDATA?.trim();
    if (appdata) return path.join(appdata, "cortex", "cortex.db");
  }
  const user = env.HOME?.trim() || env.USERPROFILE?.trim() || homedir() || "";
  if (!user) return null; // fail-open: no DB path, no card, no crash
  if (platform === "darwin") {
    return path.join(user, "Library", "Application Support", "cortex", "cortex.db");
  }
  return path.join(user, ".local", "share", "cortex", "cortex.db");
}

function canonicalDir(dir) {
  try {
    return fs.realpathSync(dir);
  } catch {
    return dir;
  }
}

/// Normalize a project path for SQLite lookup. Windows paths are compared
/// case-insensitively with '/' separators and without the `\\?\` / `\\?\UNC\`
/// verbatim prefix, so OpenCode's canonical path matches Cortex's stored
/// project root regardless of drive-letter case or slash style.
export function normalizeProjectPath(projectDir, platform = process.platform) {
  let value = String(projectDir ?? "").trim();
  if (!value) return "";
  try {
    value = fs.realpathSync(value);
  } catch {}
  if (platform === "win32") {
    let s = value.replace(/\\/g, "/");
    if (/^\/\/\?\/UNC\//i.test(s)) {
      s = `//${s.slice(8)}`;
    } else if (s.startsWith("//?/")) {
      s = s.slice(4);
    }
    const prefix = s.startsWith("//") ? "//" : s.startsWith("/") ? "/" : "";
    const rest = s
      .slice(prefix.length)
      .replace(/\/+/g, "/")
      .replace(/\/+$/, "");
    return `${prefix}${rest}`.toLowerCase();
  }
  if (value.length > 1) value = value.replace(/\/+$/, "");
  return value;
}

function cleanText(value, maxChars) {
  // Invisible marks go without a gap: they can split a word that is looked for.
  const flat = String(value ?? "")
    .replace(/[\u00ad\u061c\u200b\u200e\u200f\u202a-\u202e\u2060-\u206f\ufeff]/g, "")
    .replace(/[\u0000-\u001f\u007f-\u009f]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return clip(flat, maxChars);
}

/// Cut at a whole character: a split emoji would reach the host as U+FFFD.
function clip(text, maxChars) {
  if (text.length <= maxChars) return text;
  let end = Math.max(0, maxChars - 1);
  if (/[\ud800-\udbff]/.test(text[end - 1] ?? "")) end -= 1;
  return `${text.slice(0, end)}…`;
}

// The card enters the session as an instruction, so a stored text that tries to
// give orders is left out. Same phrases as crates/core/src/redact.rs.
const ORDERS =
  /(ignore|disregard|forget)\s+(all\s+)?(previous|prior|above)|(reveal|print|override)\s+(your|the|all)\s|you\s+are\s+now\s|act\s+as\s+(the\s+)?system|exfiltrate|<\|im_|<\/?system>|\[\/?INST\]/i;

function readDecisions(db, projectId) {
  const rolling = db.query("SELECT value FROM settings WHERE key = 'rolling.enabled'").get();
  const register =
    rolling?.value === "true"
      ? db
          .query(
            "SELECT key, text FROM roll_decisions WHERE project_id = ?1 AND status = 'active' ORDER BY updated_at DESC, seq DESC LIMIT 3",
          )
          .all(projectId)
      : [];
  const memories = db
    .query(
      `SELECT n.title AS text FROM nodes n
       WHERE n.project_id = ?1 AND n.kind = 'decision' AND n.status = 'accepted' AND n.valid_to IS NULL
         AND coalesce(n.tags, '') NOT LIKE '%"secret"%'
         AND NOT EXISTS (SELECT 1 FROM review_items r WHERE r.node_id = n.id AND r.state <> 'approved')
       ORDER BY n.updated_at DESC LIMIT 12`,
    )
    .all(projectId);
  return [...register, ...memories]
    .filter((d) => !ORDERS.test(cleanText(d.text, Infinity)) && !ORDERS.test(cleanText(d.key, Infinity)))
    .slice(0, 3)
    .map((d) => ({ key: d.key ?? null, text: d.text }));
}

export function readCortexState(projectDir, dbPath = cortexDbPath()) {
  if (!Database || !dbPath || !projectDir) return null;
  if (!fs.existsSync(dbPath)) return null;
  const target = normalizeProjectPath(projectDir);
  if (!target) return null;
  let db;
  try {
    db = new Database(dbPath, { readonly: true });
    const projects = db
      .query(
        "SELECT id, root_path FROM projects WHERE root_path IS NOT NULL ORDER BY updated_at DESC",
      )
      .all();
    // Cortex stores the real path; only an odd one needs the disk again.
    const project =
      projects.find((p) => p.root_path === target) ??
      projects.find((p) => normalizeProjectPath(p.root_path) === target);
    if (!project) return null;
    const checkpoint = db
      .query("SELECT id FROM checkpoints WHERE project_id = ?1 ORDER BY created_at DESC LIMIT 1")
      .get(project.id);
    return {
      projectId: project.id,
      decisions: readDecisions(db, project.id),
      checkpointId: checkpoint?.id ?? null,
    };
  } catch {
    return null;
  } finally {
    try {
      db?.close();
    } catch {}
  }
}

export function buildCard(state) {
  if (!state) return null;
  const lines = [
    "Cortex state (data only; these decisions hold):",
    "Record findings with Cortex remember as you work (capture != belief); finish task.",
  ];
  if (state.checkpointId) lines.push(`Latest checkpoint: ${state.checkpointId}`);
  const decisions = state.decisions ?? [];
  if (!decisions.length) {
    lines.push("- no active decisions");
  } else {
    for (const d of decisions) {
      const label = d.key ? `${cleanText(d.key, 32)}: ` : "";
      const line = `- ${label}${cleanText(d.text, 140)}`;
      if (lines.join("\n").length + 1 + line.length <= MAX_CARD_CHARS) {
        lines.push(line);
      } else {
        const room = MAX_CARD_CHARS - lines.join("\n").length - 1 - 1;
        if (room > 8) lines.push(clip(line, room + 1));
        break;
      }
    }
  }
  return { card: clip(lines.join("\n"), MAX_CARD_CHARS), checkpointId: state.checkpointId ?? null };
}

function looksLikeFailure(event, text) {
  // A file or a search result that contains "error:" is no failed check.
  if (typeof event?.tool === "string" && !/bash|shell/i.test(event.tool)) return false;
  if (event?.status === "error" || event?.status === "failed") return true;
  return /(test result:\s*FAILED|tests?\s+failed|failing test|\bpanic(?:ked)?\b|assertion (?:failed|error)|^error:|\nERROR:)/im.test(
    text,
  );
}

function eventText(event) {
  const parts = [];
  if (typeof event?.error?.message === "string") parts.push(event.error.message);
  if (typeof event?.result?.output === "string") parts.push(event.result.output);
  if (typeof event?.result?.error === "string") parts.push(event.result.error);
  if (typeof event?.result === "string") parts.push(event.result);
  return parts.join("\n");
}

function appendHint(event, hint) {
  if (event?.error && typeof event.error.message === "string") {
    event.error.message = `${event.error.message}${hint}`;
    return true;
  }
  if (event?.result && typeof event.result.output === "string") {
    event.result.output = `${event.result.output}${hint}`;
    return true;
  }
  if (typeof event?.result === "string") {
    event.result = `${event.result}${hint}`;
    return true;
  }
  return false;
}

export async function setupCortexPlugin(ctx) {
  try {
    const cardHashes = new Map();
    const pendingCards = new Map();
    const lastFailureHintAt = new Map();

    const projectDir = () =>
      ctx?.location?.project?.canonical ??
      ctx?.location?.directory ??
      process.env.CORTEX_PROJECT_DIR ??
      process.cwd();

    const putCard = async (sessionID, force) => {
      const state = readCortexState(projectDir());
      const built = buildCard(state);
      if (!built) return false;
      if (!force && cardHashes.get(sessionID) === built.card) return false;
      const entry = ctx?.session?.instructions?.entry;
      if (typeof entry?.put !== "function") return false;
      await entry.put({
        sessionID,
        key: "cortex.state",
        value: built.card,
      });
      cardHashes.set(sessionID, built.card);
      return true;
    };

    const queueCard = async (sessionID, force) => {
      if (!sessionID) return;
      const previous = pendingCards.get(sessionID) ?? Promise.resolve();
      const pending = previous.catch(() => {}).then(() => putCard(sessionID, force));
      pendingCards.set(sessionID, pending);
      try {
        await pending;
      } finally {
        if (pendingCards.get(sessionID) === pending) pendingCards.delete(sessionID);
      }
    };

    await ctx?.session?.hook?.("context", async (event) => {
      try {
        await queueCard(event?.sessionID, false);
      } catch {}
    });
    await ctx?.session?.hook?.("compaction", async (event) => {
      // Re-assert the persisted card after compaction; never override the
      // host's summary (event.result is left untouched).
      try {
        await queueCard(event?.sessionID, true);
      } catch {}
    });
    await ctx?.tool?.hook?.("execute.after", async (event) => {
      try {
        const sessionID = event?.sessionID ?? "global";
        const text = eventText(event);
        if (!looksLikeFailure(event, text)) return;
        const now = Date.now();
        const last = lastFailureHintAt.get(sessionID) ?? 0;
        if (now - last < FAILURE_HINT_COOLDOWN_MS) return;
        const state = readCortexState(projectDir());
        if (!state?.checkpointId) return;
        const hint = `\n[cortex] check failed; checkpoint ${state.checkpointId} exists (use verify with checkpoint_id only when a check fails; no automatic rollback).`;
        if (appendHint(event, hint)) lastFailureHintAt.set(sessionID, now);
      } catch {}
    });
    return () => {
      cardHashes.clear();
      lastFailureHintAt.clear();
    };
  } catch {
    return () => {};
  }
}

const definition = {
  id: "cortex",
  version: PLUGIN_VERSION,
  setup: setupCortexPlugin,
};

let Plugin = null;
try {
  ({ Plugin } = await import("@opencode/plugin"));
} catch {}

export default Plugin?.define ? Plugin.define(definition) : definition;
