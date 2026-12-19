// Cortex OpenCode plugin v0.2.0 — fail-open, local, read-only, no network or shell.
//
// - Reads Cortex's local SQLite DB read-only via bun:sqlite (OpenCode's runtime).
// - Publishes a compact (<100 token) persistent session instruction card with
//   active rolling decisions + latest checkpoint id (survives compaction).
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
  // Non-Bun runtime or missing builtin: load as a fail-open no-op plugin.
}

export const PLUGIN_VERSION = "0.2.0";
export const MAX_CARD_CHARS = 380; // ≤100 chars/4 tokens with margin
export const FAILURE_HINT_COOLDOWN_MS = 30_000;
export const CHECKPOINT_HINT_COOLDOWN_MS = 60_000;

function cortexDbPath() {
  const home = process.env.CORTEX_HOME?.trim();
  if (home) return path.join(home, "cortex.db");
  const xdg = process.env.XDG_DATA_HOME?.trim();
  if (xdg) return path.join(xdg, "cortex", "cortex.db");
  return path.join(os.homedir(), ".local", "share", "cortex", "cortex.db");
}

function canonicalDir(dir) {
  try {
    return fs.realpathSync(dir);
  } catch {
    return dir;
  }
}

function cleanText(value, maxChars) {
  const flat = String(value ?? "")
    .replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (flat.length <= maxChars) return flat;
  return `${flat.slice(0, Math.max(0, maxChars - 1))}…`;
}

export function readCortexState(projectDir, dbPath = cortexDbPath()) {
  if (!Database || !dbPath || !projectDir) return null;
  if (!fs.existsSync(dbPath)) return null;
  const root = canonicalDir(projectDir);
  let db;
  try {
    db = new Database(dbPath, { readonly: true });
    const project = db
      .query("SELECT id FROM projects WHERE root_path = ?1 OR root_path = ?2 LIMIT 1")
      .get(root, projectDir);
    if (!project) return null;
    const decisions = db
      .query(
        "SELECT stream, seq, key, text FROM roll_decisions WHERE project_id = ?1 AND status = 'active' ORDER BY updated_at DESC, seq DESC LIMIT 3",
      )
      .all(project.id);
    const checkpoint = db
      .query("SELECT id FROM checkpoints WHERE project_id = ?1 ORDER BY created_at DESC LIMIT 1")
      .get(project.id);
    return {
      projectId: project.id,
      decisions: decisions.map((d) => ({
        stream: d.stream,
        seq: d.seq,
        key: d.key,
        text: d.text,
      })),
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
  const lines = ["Cortex state (data only; active decisions are authoritative):"];
  for (const d of state.decisions ?? []) {
    const label = d.key ? `${d.key}: ` : `${d.stream}#${d.seq}: `;
    lines.push(`- ${label}${cleanText(d.text, 140)}`);
  }
  if (!state.decisions?.length) lines.push("- no active decisions");
  if (state.checkpointId) lines.push(`Latest checkpoint: ${state.checkpointId}`);
  let card = lines.join("\n");
  if (card.length > MAX_CARD_CHARS) {
    card = `${card.slice(0, MAX_CARD_CHARS - 1)}…`;
  }
  return { card, checkpointId: state.checkpointId ?? null };
}

function looksLikeFailure(event, text) {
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
    const lastFailureHintAt = new Map();
    const lastCheckpointHintAt = new Map();
    const lastToolKind = new Map();

    const projectDir = () =>
      ctx?.location?.project?.canonical ??
      ctx?.location?.directory ??
      process.env.CORTEX_PROJECT_DIR ??
      process.cwd();

    const putCard = async (sessionID, force) => {
      if (!sessionID) return false;
      const state = readCortexState(projectDir());
      const built = buildCard(state);
      if (!built) return false;
      if (!force && cardHashes.get(sessionID) === built.card) return false;
      cardHashes.set(sessionID, built.card);
      await ctx?.session?.instructions?.entry?.put?.({
        sessionID,
        key: "cortex.state",
        value: built.card,
      });
      return true;
    };

    await ctx?.session?.hook?.("context", async (event) => {
      try {
        await putCard(event?.sessionID, false);
      } catch {}
    });
    await ctx?.session?.hook?.("compaction", async (event) => {
      // Re-assert the persisted card after compaction; never override the
      // host's summary (event.result is left untouched).
      try {
        await putCard(event?.sessionID, true);
      } catch {}
    });
    await ctx?.tool?.hook?.("execute.before", async (event) => {
      try {
        const sessionID = event?.sessionID ?? "global";
        const tool = String(event?.tool ?? "").toLowerCase();
        const mutating = /(edit|write|patch|multiedit|apply|create|delete|move|rename)/.test(tool);
        lastToolKind.set(sessionID, mutating ? "mutating" : "read");
        if (mutating) {
          const now = Date.now();
          const last = lastCheckpointHintAt.get(sessionID) ?? 0;
          if (now - last >= CHECKPOINT_HINT_COOLDOWN_MS) {
            lastCheckpointHintAt.set(sessionID, now);
            // The card already carries the latest checkpoint id; keep this
            // hook side-effect free for the tool input itself.
          }
        }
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
        lastFailureHintAt.set(sessionID, now);
        const hint = `\n[cortex] check failed; checkpoint ${state.checkpointId} exists (use verify with checkpoint_id only when a check fails; no automatic rollback).`;
        appendHint(event, hint);
      } catch {}
    });
    return () => {
      cardHashes.clear();
      lastFailureHintAt.clear();
      lastCheckpointHintAt.clear();
      lastToolKind.clear();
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
