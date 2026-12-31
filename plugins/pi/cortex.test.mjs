import test from "node:test";
import assert from "node:assert/strict";
import { runHook, setup, toolInput } from "./cortex.js";

function start(answers = {}) {
  const handlers = {};
  const calls = [];
  setup({ on: (name, fn) => (handlers[name] = fn) }, async (event, input) => {
    calls.push([event, input]);
    return answers[event] ?? null;
  });
  const ctx = { cwd: "/repo", sessionManager: { getSessionId: () => "s1" } };
  return { calls, fire: (name, event) => handlers[name](event, ctx) };
}

test("the brief comes once, with the first prompt, and again after compaction", async () => {
  const pi = start({ "session-start": "BRIEF", "user-prompt-submit": "SKILLS" });
  await pi.fire("session_start", { reason: "startup" });
  const first = await pi.fire("before_agent_start", { messageType: "user", prompt: "fix it" });
  assert.equal(first.message.content, "BRIEF\nSKILLS");
  const second = await pi.fire("before_agent_start", { messageType: "user", prompt: "go on" });
  assert.equal(second.message.content, "SKILLS");
  await pi.fire("session_compact", {});
  await pi.fire("before_agent_start", { messageType: "user", prompt: "next" });
  assert.equal(pi.calls.at(-2)[1].source, "compact");
  assert.equal(pi.calls.at(-2)[1].session_id, "pi-s1");
});

test("a command is backed up first and never blocked", async () => {
  const pi = start({ "pre-tool-use": "ignored" });
  const answer = await pi.fire("tool_call", { toolName: "bash", toolCallId: "t1", input: { command: "rm a" } });
  assert.equal(answer, undefined);
  assert.deepEqual(pi.calls[0][1].tool_input, { command: "rm a" });
  assert.equal(pi.calls[0][1].tool_use_id, "t1");
  await pi.fire("tool_call", { toolName: "read", toolCallId: "t2", input: { path: "a" } });
  assert.equal(pi.calls.length, 1);
});

test("a note is added after the result, which stays as it was", async () => {
  const pi = start({ "post-tool-use-failure": "NOTE" });
  const content = [{ type: "text", text: "1 failed" }];
  const event = { toolName: "bash", toolCallId: "t", input: { command: "npm test" }, content, isError: true };
  const answer = await pi.fire("tool_result", event);
  assert.deepEqual(answer.content, [content[0], { type: "text", text: "\nNOTE" }]);
  assert.equal(pi.calls[0][1].error, "1 failed");
  assert.equal(await pi.fire("tool_result", { ...event, isError: false }), undefined);
});

test("edits are translated", () => {
  const edit = toolInput({ toolName: "edit", input: { path: "a.js", edits: [{ oldText: "a", newText: "b" }] } });
  assert.deepEqual(edit.tool_input.edits, [{ old_string: "a", new_string: "b" }]);
  assert.equal(toolInput({ toolName: "grep", input: {} }), null);
});

test("a missing or slow program gives no note", async () => {
  assert.equal(await runHook("session-start", { cwd: process.cwd() }, 1000, "/nope/cortex"), null);
});

test("handlers fail open when content or an event field is missing", async () => {
  const pi = start({ "post-tool-use": "NOTE", "user-prompt-submit": "SKILLS" });
  const answer = await pi.fire("tool_result", {
    toolName: "bash",
    toolCallId: "t",
    input: { command: "echo ok" },
    isError: false,
  });
  assert.deepEqual(answer.content, [{ type: "text", text: "\nNOTE" }]);
  assert.equal(pi.calls.at(-1)[1].tool_response.stdout, "");
  assert.equal(await pi.fire("before_agent_start", undefined), undefined);
  assert.equal(await pi.fire("tool_result", undefined), undefined);
  assert.equal(await pi.fire("session_start", undefined), undefined);
});
