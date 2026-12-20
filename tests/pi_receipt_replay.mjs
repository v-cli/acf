import assert from "node:assert/strict";
import test from "node:test";
import extension from "../integrations/pi/acf-receipts.ts";

process.env.ACF_PI_BINARY = "/synthetic/acf";

function fixture(execAdditional) {
  const listeners = new Map();
  const notifications = [];
  const statuses = [];
  let command;
  let overviewCalls = 0;
  const wrapped = (data) => ({ code: 0, stdout: JSON.stringify({ protocolVersion: "acf/1.0", ok: true, data }) });
  const ctx = {
    cwd: "/synthetic",
    hasUI: true,
    isIdle: () => true,
    sessionManager: { getSessionId: () => "synthetic-session" },
    ui: { notify: (x) => notifications.push(x), setStatus: (_key, x) => statuses.push(x), confirm: async () => true },
  };
  const empty = { visible: 0, complete: true, state: "empty" };
  const pi = {
    registerCommand: (_name, options) => { command = options.handler; },
    on: (event, handler) => { listeners.set(event, handler); return () => listeners.delete(event); },
    exec: async (_file, args) => {
      if (args.includes("--host-binding")) return wrapped({ schema: "acf.overview-host-binding", schema_version: 1, binding: "a".repeat(64) });
      if (args.includes("run") && execAdditional) return execAdditional(args, wrapped);
      assert.equal(args.at(-2), "--expect-host-binding");
      assert.equal(args.at(-1), "a".repeat(64));
      overviewCalls++;
      return wrapped({ schema: "acf.overview", schema_version: 1, tasks: empty, memories: empty, runs: empty });
    },
  };
  extension(pi);
  return { ctx, listeners, notifications, statuses, get calls() { return overviewCalls; },
    command: (arg) => command(arg, ctx), emit: (type, event) => listeners.get(type)?.(event, ctx) };
}

test("replayed completions and turns do not produce extra receipts or queries", async () => {
  const f = fixture();
  assert.equal(f.listeners.has("tool_execution_end"), false);
  await f.command("on 01234567-89ab-4def-8123-0123456789ab");
  try {
    const tool = { toolCallId: "sample", isError: false, durationMs: 0 };
    const turn = { turnIndex: 0, messageEntryId: "same-entry", outcome: "completed" };
    for (let i = 0; i < 2; i++) {
      await f.emit("turn_start", turn);
      await f.emit("tool_execution_end", tool);
      await f.emit("tool_execution_end", tool);
      await f.emit("turn_end", turn);
    }
    assert.equal(f.calls, 1);
    assert.equal(f.notifications.length, 1);
    assert.match(f.notifications[0], /calls 1, errors 0, not run 0/);
    assert.doesNotMatch(f.statuses.at(-1), /live tasks/);
  } finally {
    await f.command("off");
  }
  assert.equal(f.listeners.has("tool_execution_end"), false);
});

test("consent denial never subscribes", async () => {
  const f = fixture();
  f.ctx.ui.confirm = async () => false;
  await f.command("on 01234567-89ab-4def-8123-0123456789ab");
  assert.equal(f.listeners.has("turn_end"), false);
  assert.match(f.statuses.at(-1), /declined/);
  assert.equal(f.calls, 0);
});

test("revoking automatic approval during a preview prevents dispatching an apply", async () => {
  const task = "01234567-89ab-4def-8123-0123456789ab";
  const binding = "a".repeat(64);
  let applyCalls = 0;
  const previewStarted = Promise.withResolvers();
  const allowPreviewReply = Promise.withResolvers();
  const f = fixture(async (args, wrap) => {
    if (args.includes("capture-target")) {
      return wrap({ schema: "acf.run-capture-target", schema_version: 1, revision: 1, task_id: task, host_binding: binding });
    }
    if (args.includes("--apply")) {
      applyCalls++;
      return wrap({});
    }
    previewStarted.resolve();
    await allowPreviewReply.promise;
    return wrap({ operation: "run.capture-failures", applied: false, preview_token: `123.${binding}`, details: {
      task_id: task, expected_revision: 1, host_binding: binding, action: "Pi completed turn: failed tool calls = 1.",
      visibility: "private", outcome: "failed", run_id: "22222222-2222-8222-8222-222222222222",
    } });
  });
  await f.command(`on ${task}`);
  try {
    await f.command("auto on 1");
    assert.match(f.notifications.at(-1), /automatic run saving enabled/);
    await f.emit("turn_start", { turnIndex: 0 });
    await f.emit("tool_execution_end", { toolCallId: "sample", isError: true, durationMs: 0 });
    const result = f.emit("turn_end", { turnIndex: 0, messageEntryId: "with-revocation", outcome: "completed" });
    await previewStarted.promise;
    await f.command("auto off");
    allowPreviewReply.resolve();
    await result;
    assert.equal(applyCalls, 0);
  } finally {
    allowPreviewReply.resolve();
    await f.command("off");
  }
});

test("session approval expires before observation and leaves manual review available", async (t) => {
  const task = "01234567-89ab-4def-8123-0123456789ab";
  const binding = "a".repeat(64);
  let now = 1;
  t.mock.method(performance, "now", () => now);
  let recordCalls = 0;
  const f = fixture((args, wrap) => {
    if (args.includes("capture-target")) {
      return wrap({ schema: "acf.run-capture-target", schema_version: 1, revision: 1, task_id: task, host_binding: binding });
    }
    recordCalls++;
    return wrap({});
  });
  await f.command(`on ${task}`);
  try {
    await f.command("auto on 1");
    assert.match(f.notifications.at(-1), /automatic run saving enabled/);
    now += 10 * 60_000 + 1;
    await f.emit("turn_start", { turnIndex: 0 });
    await f.emit("tool_execution_end", { toolCallId: "sample", isError: true, durationMs: 0 });
    await f.emit("turn_end", { turnIndex: 0, messageEntryId: "after-expiration", outcome: "completed" });
    assert.equal(recordCalls, 0);
    assert.ok(f.notifications.some((m) => m.includes("automatic run saving expired")));
    assert.match(f.notifications.at(-1), /review with \/acf-capture save 1/);
  } finally {
    await f.command("off");
  }
});

test("nested, unexecuted, interrupted, and truncated events cannot be offered for save", async () => {
  const f = fixture();
  await f.command("on 01234567-89ab-4def-8123-0123456789ab");
  try {
    const tool = { toolCallId: "sample", isError: true, durationMs: 0 };
    const start = { turnIndex: 0 };
    await f.emit("turn_start", start);
    await f.emit("tool_execution_end", { ...tool, parentToolCallId: "parent" });
    await f.emit("tool_execution_end", { ...tool, durationMs: undefined });
    await f.emit("turn_end", { ...start, messageEntryId: "not-run", outcome: "completed" });
    assert.doesNotMatch(f.notifications.at(-1), /review with/);
    await f.emit("turn_start", start);
    await f.emit("tool_execution_end", tool);
    await f.emit("turn_end", { ...start, messageEntryId: "not-completed", outcome: "aborted" });
    assert.match(f.statuses.at(-1), /interrupted/);
    await f.emit("turn_start", start);
    for (let i = 0; i < 257; i++) await f.emit("tool_execution_end", { ...tool, toolCallId: String(i) });
    await f.emit("turn_end", { ...start, messageEntryId: "truncated", outcome: "completed" });
    assert.match(f.statuses.at(-1), /calls 256\+/);
    assert.doesNotMatch(f.notifications.at(-1), /review with/);
    await f.command("save 3 1");
    assert.match(f.notifications.at(-1), /not available for review/);
  } finally {
    await f.command("off");
  }
});
