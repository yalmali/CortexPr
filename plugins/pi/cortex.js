// Installed by `cortex hook install --pi`. Local changes are replaced by the
// next install; remove it with `cortex hook uninstall --pi --yes`.
//
// Hands Pi's events to the same `cortex hook` commands that Claude Code uses.
// Fails open: an error or a timeout only means that there is no note. It never
// blocks or changes a tool call and starts no other program.

import { spawn } from "node:child_process";

const CORTEX = "__CORTEX_COMMAND__";
const MAX_OUTPUT = 64 * 1024;

export function runHook(event, input, timeoutMs, command = CORTEX) {
  return new Promise((resolve) => {
    let out = "";
    try {
      const child = spawn(command, ["hook", event], {
        cwd: input.cwd,
        stdio: ["pipe", "pipe", "ignore"],
        timeout: timeoutMs,
        killSignal: "SIGKILL",
        windowsHide: true,
      });
      child.on("error", () => resolve(null));
      child.on("close", () => {
        try {
          resolve(JSON.parse(out).hookSpecificOutput?.additionalContext ?? null);
        } catch {
          resolve(null);
        }
      });
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (chunk) => {
        if (out.length < MAX_OUTPUT) out += chunk;
      });
      child.stdin.on("error", () => {});
      child.stdin.end(JSON.stringify(input));
    } catch {
      resolve(null);
    }
  });
}

/// Pi's tool names and arguments in the shape of Claude Code's.
export function toolInput(event) {
  const input = event.input ?? {};
  switch (event.toolName) {
    case "bash":
      return { tool_name: "Bash", tool_input: { command: input.command } };
    case "write":
      return { tool_name: "Write", tool_input: { file_path: input.path, content: input.content } };
    case "edit": {
      const edits = (input.edits ?? []).map((e) => ({ old_string: e.oldText, new_string: e.newText }));
      return { tool_name: "MultiEdit", tool_input: { file_path: input.path, edits } };
    }
    default:
      return null;
  }
}

export function setup(pi, run = runHook) {
  // The brief waits for the first prompt, so that it is sent only when used.
  let source = null;

  const base = (ctx) => ({
    session_id: `pi-${ctx.sessionManager?.getSessionId?.() ?? "session"}`,
    cwd: ctx.cwd,
  });

  pi.on("session_start", (event) => {
    try {
      if (event.reason === "reload") return;
      source = ["resume", "fork"].includes(event.reason) ? event.reason : "startup";
    } catch {}
  });

  pi.on("session_compact", () => {
    try {
      source = "compact";
    } catch {}
  });

  pi.on("before_agent_start", async (event, ctx) => {
    try {
      if (event.messageType === "custom" || !event.prompt) return undefined;
      const notes = [];
      if (source) {
        notes.push(await run("session-start", { ...base(ctx), source }, 5000));
        source = null;
      }
      notes.push(await run("user-prompt-submit", { ...base(ctx), prompt: event.prompt }, 5000));
      const content = notes.filter(Boolean).join("\n");
      if (!content) return undefined;
      return { message: { customType: "cortex", content, display: false } };
    } catch {
      return undefined;
    }
  });

  // Waits for the backup, so that it exists before the command runs.
  pi.on("tool_call", async (event, ctx) => {
    try {
      if (event.toolName !== "bash") return undefined;
      await run("pre-tool-use", { ...base(ctx), tool_use_id: event.toolCallId, ...toolInput(event) }, 15000);
    } catch {}
    return undefined;
  });

  pi.on("tool_result", async (event, ctx) => {
    try {
      const tool = toolInput(event);
      if (!tool) return undefined;
      const content = Array.isArray(event?.content) ? event.content : [];
      const text = content
        .filter((part) => part.type === "text")
        .map((part) => part.text)
        .join("\n");
      const seen = { ...base(ctx), tool_use_id: event.toolCallId, ...tool };
      const note = event.isError
        ? await run("post-tool-use-failure", { ...seen, error: text }, 10000)
        : await run("post-tool-use", { ...seen, tool_response: { stdout: text } }, 10000);
      if (!note) return undefined;
      return { content: [...content, { type: "text", text: `\n${note}` }] };
    } catch {
      return undefined;
    }
  });
}

export default setup;
