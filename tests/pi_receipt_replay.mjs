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
  const tools = new Map();
  let active = ['other'];
  const pi = {
    registerTool: (tool) => tools.set(tool.name, tool),
    getAllTools: () => Array.from(tools.values()),
    getActiveTools: () => active,
    setActiveTools: (names) => { active = names; },
    registerCommand: (_name, options) => { command = options.handler; },
    on: (event, handler) => { listeners.set(event, handler); return () => listeners.delete(event); },
    exec: async (_file, args) => {
      if (args.includes("--host-binding")) return wrapped({ schema: "acf.overview-host-binding", schema_version: 1, binding: "a".repeat(64) });
      if (args.includes("capabilities")) return wrapped({commands: ["task start", "task resolve --expect-host-binding", "task amend-next --expect-host-binding", "run capture-target", "run capture-success", "task resolve --include-progress", "memory propose --expect-host-binding"].map(name=>({name}))});
      if ((args.includes("task") || args.includes("run") || args.includes("memory") || args.includes("view-auto")) && execAdditional) return execAdditional(args, wrapped);
      assert.equal(args.at(-2), "--expect-host-binding");
      assert.equal(args.at(-1), "a".repeat(64));
      overviewCalls++;
      return wrapped({ schema: "acf.overview", schema_version: 1, tasks: empty, memories: empty, runs: empty });
    },
  };
  extension(pi);
  return { ctx, listeners, notifications, statuses, get calls() { return overviewCalls; },
    get active() { return active; },
    handoff: (payload) => tools.get('acf_handoff').execute('call',payload,undefined,undefined,ctx),
    command: (arg) => command(arg, ctx), emit: (type, event) => listeners.get(type)?.(event, ctx) };
}

const draft = {action:'start', goal:'核对构建说明', next:['补空输入用例'], sources:['README.md']};
const finished = {turnIndex: 0, messageEntryId:'turn', outcome:'completed',
  toolResults:[{toolName:'acf_handoff', toolCallId:'call', isError:false}]};
const taskId = '01234567-89ab-4def-8123-0123456789ab';
function startPreview(wrap) {
  return wrap({operation:'task.start', applied:false, preview_token:`1.${'e'.repeat(64)}`,
    details:{task_id:taskId, host_binding:'a'.repeat(64), visibility:'private', goal:draft.goal,
      next_actions:draft.next, sources:[{path:'README.md',sha256:'f'.repeat(64)}]}});
}

const stopArgs = ['view-auto','stop'];
const stopToken = `1.${'f'.repeat(64)}`;
function stopPreview(wrap) {
  return wrap({operation:'view-auto.stop',applied:false,preview_token:stopToken,details:{change:'stop',binding:'b'.repeat(64)}});
}

test('without confirmation UI no capture or handoff starts', async () => {
  const f = fixture(() => assert.fail('no task/run/view operation without UI'));
  f.ctx.hasUI = false;
  f.ctx.ui.confirm = async () => assert.fail('confirmation UI is not available');
  await f.command('tasks on --progress --candidates');
  await f.command(`on ${taskId}`);
  await f.command('off --with-view');
  assert.deepEqual(f.active, ['other']);
  assert.equal(f.listeners.has('turn_start'), false);
  assert.deepEqual(f.statuses, []);
  assert.deepEqual(f.notifications, []);
  assert.equal(f.calls, 0);
});

test('current capture rejects ambiguity and rechecks the selected revision after approval', async () => {
  let state = 'ambiguous';
  let revision = 1;
  const f = fixture((args, wrap) => {
    assert.deepEqual(args.slice(3), ['task', 'resolve', '--expect-host-binding', 'a'.repeat(64)]);
    return wrap({schema: 'acf.task-resolution', schema_version: 1, host_binding: 'a'.repeat(64), state,
      ...(state === 'available' ? {record: {task_id: taskId, revision, goal: 'private goal'}} : {})});
  });
  f.ctx.ui.confirm = async () => assert.fail('ambiguous tasks must not be offered');
  await f.command('on current');
  assert.match(f.notifications.at(-1), /no unique current task/);
  assert.equal(f.listeners.has('turn_start'), false);
  state = 'available';
  f.ctx.ui.confirm = async (_title, message) => {
    assert.match(message, /revision 1/);
    assert.ok(!message.includes('private goal'));
    revision = 2;
    return true;
  };
  await f.command('on current');
  assert.match(f.statuses.at(-1), /changed; capture not enabled/);
  assert.equal(f.listeners.has('turn_start'), false);
});

test('combined stop clears Pi first and requires exact independent approval', async () => {
  const calls = [];
  const f = fixture((args,wrap) => {
    calls.push(args.slice(3));
    return args.includes('--apply') ? wrap({operation:'view-auto.stop',applied:true,state:'off'}) : stopPreview(wrap);
  });
  await f.command('tasks on');
  f.ctx.ui.confirm = async title => {
    assert.match(title,/Stop automatic/);
    assert.deepEqual(f.active,['other']);
    assert.equal(f.listeners.has('turn_start'),false);
    await f.command('tasks on');
    assert.match(f.notifications.at(-1), /pending stop/);
    return false;
  };
  await f.command('off --with-view');
  assert.match(f.notifications.at(-1), /authorization unchanged/);
  await f.command('off');
  assert.deepEqual(calls,[stopArgs]);
  f.ctx.ui.confirm = async () => true;
  await f.command('off --with-view');
  assert.deepEqual(calls,[stopArgs,stopArgs,[...stopArgs,'--apply',stopToken,'--yes']]);
  assert.match(f.notifications.at(-1),/capture and automatic local views stopped/);
});

test('switching sessions during stop confirmation aborts before apply', async () => {
  let applications = 0;
  const f = fixture((args,wrap) => {
    if (args.includes('--apply')) applications++;
    return stopPreview(wrap);
  });
  f.ctx.ui.confirm = async (_title,_text,options) => {
    await f.emit('session_shutdown',{});
    assert.equal(options.signal.aborted,true);
    return true;
  };
  await f.command('off --with-view');
  assert.equal(applications,0);
  assert.ok(!f.notifications.some(s=>s.includes('views stopped')));
});

test('combined stop cannot claim success on changed preview, legacy CLI or missing reply', async () => {
  for (const [problem, expected, writes] of [
    ['legacy',/stop unavailable/,0], ['stale_preview',/stop rejected/,1], ['lost',/stop result unknown/,1],
  ]) {
    let applies = 0;
    const f = fixture((args,wrap) => {
      if (problem==='legacy') return {code:2,stdout:''};
      if (!args.includes('--apply')) return stopPreview(wrap);
      applies++;
      return problem==='lost' ? {code:1,stdout:''} : {code:3, stdout:JSON.stringify({protocolVersion:'acf/1.0',ok:false,error:{code:problem}})};
    });
    await f.command('tasks on');
    await f.command('off --with-view');
    assert.deepEqual(f.active,['other']);
    assert.equal(applies,writes);
    assert.match(f.notifications.at(-1),expected);
  }
});

test('handoff is opt-in, isolated from ordinary receipts and cleared on branch change', async () => {
  const f = fixture();
  f.ctx.ui.confirm = async () => false;
  await f.command('tasks on');
  assert.deepEqual(f.active,['other']);
  assert.equal(f.listeners.has('turn_start'), false);
  f.ctx.ui.confirm = async () => true;
  await f.command('tasks on');
  assert.deepEqual(f.active,['other','acf_handoff']);
  await f.emit('turn_start',finished);
  await assert.rejects(f.handoff({...draft,goal:'unsafe\u001b[0m'}));
  await f.emit('session_tree',{});
  assert.deepEqual(f.active,['other']);
  await assert.rejects(f.handoff(draft));
  await f.command(`on ${taskId}`);
  await f.command('tasks on');
  assert.deepEqual(f.active,['other']);
  await f.command('off');
});

test('no task write from an aborted, mixed, failed or replayed tool result', async () => {
  const calls = [];
  const f = fixture((args,wrap) => {
    calls.push(args);
    return args.includes('--apply') ? wrap({schema:'acf.task-start-receipt',schema_version:1,task_id:taskId,status:'saved',revision:1}) : startPreview(wrap);
  });
  await f.command('tasks on');
  for (const [i, patch] of [{outcome:'aborted'}, {toolResults:[...finished.toolResults,{}]},
      {toolResults:[{...finished.toolResults[0],isError:true}]}, {toolResults:[]}].entries()) {
    await f.emit('turn_start',finished);
    await f.handoff(draft);
    await f.emit('turn_end',{...finished,messageEntryId:`invalid-${i}`,...patch});
  }
  assert.equal(calls.length,0);
  await f.emit('turn_start',finished);
  await f.handoff(draft);
  await f.emit('turn_end',finished);
  assert.equal(calls.length,2);
  assert.ok(calls[1].includes('--apply'));
  await f.emit('turn_start',finished);
  await f.handoff({action:'next',next:[]});
  await f.emit('turn_end',finished);
  assert.equal(calls.length,2);
  await f.command('off');
});

test('revocation during handoff confirmation cancels dispatch; unknown apply disables retries', async () => {
  let applies = 0;
  const f = fixture((args,wrap) => {
    if (!args.includes('--apply')) return startPreview(wrap);
    applies++;
    return {code:1,stdout:''};
  });
  await f.command('tasks on');
  f.ctx.ui.confirm = async () => {await f.command('off');return true;};
  await f.emit('turn_start',finished);
  await f.handoff(draft);
  await f.emit('turn_end',finished);
  assert.equal(applies,0);
  f.ctx.ui.confirm = async () => true;
  await f.command('tasks on');
  await f.emit('turn_start',finished);
  await f.handoff(draft);
  await f.emit('turn_end',finished);
  assert.equal(applies,1);
  assert.deepEqual(f.active,['other']);
  assert.match(f.notifications.at(-1),/result unknown/);
});

test('expired task consent cannot carry a pending review across the time limit', async (t) => {
  let now = 1;
  t.mock.method(performance, 'now', () => now);
  const f = fixture((args, wrap) => {
    assert.ok(!args.includes('--apply'));
    return startPreview(wrap);
  });
  await f.command('tasks on');
  f.ctx.ui.confirm = async () => { now += 30 * 60_000; return true; };
  await f.emit('turn_start', finished);
  await f.handoff(draft);
  await f.emit('turn_end', finished);
  assert.deepEqual(f.active, ['other']);
  assert.match(f.statuses.at(-1), /expired/);
});

const candidate = {action:'candidate', kind:'procedure', title:'Retry rule', body:'Check evidence first.', sources:['README.md']};
function proposal(wrap) {
  return wrap({operation:'memory.propose', applied:false, preview_token:`1.${'e'.repeat(64)}`,
    details:{host_binding:'a'.repeat(64), visibility:'private', status:'candidate', kind:candidate.kind,
      title:candidate.title, body:candidate.body, sources:[{path:'README.md',sha256:'f'.repeat(64)}]}});
}

test('candidate is independently opt-in and must be a single clean proposal', async () => {
  let calls = 0;
  const f = fixture(() => {calls++;});
  for (const mode of ['tasks on', 'tasks on --progress']) {
    await f.command(mode);
    await f.emit('turn_start',finished);
    await assert.rejects(f.handoff(candidate));
    await f.command('off');
  }
  await f.command('tasks on --candidates');
  for (const patch of [{sources:[]}, {body:'raw\nlog'}, {title:'字'.repeat(86)}, {kind:'verified'}, {approve:true}]) {
    await f.emit('turn_start',finished);
    await assert.rejects(f.handoff({...candidate,...patch}));
  }
  await f.emit('turn_start',finished);
  await f.handoff(candidate);
  await f.emit('turn_end',{...finished,toolResults:[...finished.toolResults,{}]});
  await f.emit('turn_start',finished);
  await f.handoff(candidate);
  await f.emit('turn_end',{...finished,messageEntryId:'aborted',outcome:'aborted'});
  assert.equal(calls,0);
  await f.command('off');
});

test('candidate duplicate stays verified; changed previews and revoked consent cannot dispatch an apply', async () => {
  let request = 0;
  const f = fixture((args,wrap) => {
    assert.ok(args.includes('propose') && args.includes('--expect-host-binding') && !args.includes('--apply'));
    if (++request === 1) return wrap({schema:'acf.private-candidate-receipt',schema_version:1,status:'already_present',
      record_status:'verified',memory_id:taskId,revision:2});
    if (request === 2) {
      const altered = JSON.parse(proposal(wrap).stdout).data;
      altered.details.body = 'Changed';
      return wrap(altered);
    }
    return proposal(wrap);
  });
  await f.command('tasks on --candidates --progress');
  let confirms = 0;
  f.ctx.ui.confirm = async () => { confirms++; await f.command('off'); return true; };
  for (let i=0; i<3; i++) {
    await f.emit('turn_start',finished);
    const staged = await f.handoff(candidate);
    assert.doesNotMatch(JSON.stringify(staged), /verified|01234567/);
    await f.emit('turn_end',{...finished,messageEntryId:`candidate-${i}`});
  }
  assert.match(f.notifications[0], /already present; unchanged/);
  assert.match(f.notifications[1], /not saved/);
  assert.equal(request,3);
  assert.equal(confirms,1);
  assert.deepEqual(f.active,['other']);
});

test('lost candidate receipt disables the mode instead of retrying or publishing', async () => {
  const calls=[];
  const f = fixture((args,wrap) => {
    calls.push(args);
    return args.includes('--apply') ? {code:1,stdout:''} : proposal(wrap);
  });
  await f.command('tasks on --candidates');
  await f.emit('turn_start',finished);
  await f.handoff(candidate);
  await f.emit('turn_end',finished);
  assert.equal(calls.length,2);
  assert.deepEqual(calls[1], [...calls[0],'--apply',`1.${'e'.repeat(64)}`,'--yes']);
  assert.match(f.notifications.at(-1),/candidate result unknown/);
  assert.deepEqual(f.active,['other']);
});

test('success requires opt-in and an immediately preceding, fully executed clean turn', async () => {
  const f = fixture();
  const proposal = {...draft, progress:'One check passed'};
  const work = {toolCallId:'work', toolName:'check', durationMs:1, isError:false};
  const stage = async (index, event, patch = {}) => {
    await f.emit('turn_start', {turnIndex:index});
    if (event) await f.emit('tool_execution_end', event);
    await f.emit('turn_end', {turnIndex:index, messageEntryId:`work-${index}`, outcome:'completed', toolResults:[work], ...patch});
    await f.emit('turn_start', {turnIndex:index+1});
  };
  await f.command('tasks on');
  await stage(0, work);
  await assert.rejects(f.handoff(proposal));
  await f.command('off');
  await f.command('tasks on --progress');
  let index = 1;
  for (const event of [undefined, {...work,isError:true}, {...work,durationMs:undefined}, {...work,parentToolCallId:'nested'},
      {...work,toolName:'acf_handoff'}, {...work,toolCallId:'mismatch'}]) {
    await stage(index++, event);
    await assert.rejects(f.handoff(proposal));
  }
  await stage(index++,work,{outcome:'aborted'});
  await assert.rejects(f.handoff(proposal));
  await stage(index++,work,{toolResults:[work,{...work,toolCallId:'missing'}]});
  await assert.rejects(f.handoff(proposal));
  await stage(index++,work);
  await f.emit('agent_settled',{});
  await f.emit('turn_start',{turnIndex:index});
  await assert.rejects(f.handoff(proposal));
  await stage(index++,work);
  assert.match((await f.handoff(proposal)).content[0].text,/staged/);
  await f.command('off');
});

test('progress approval is independent, and losing its reply stops further writes', async () => {
  const runId = '11234567-89ab-4def-8123-0123456789ab';
  const calls = [];
  const f = fixture((args,wrap) => {
    if (args.includes('task')) return args.includes('--apply') ?
      wrap({schema:'acf.task-start-receipt',schema_version:1,task_id:taskId,status:'saved',revision:1}) : startPreview(wrap);
    calls.push(args);
    assert.ok(args.includes('capture-success'));
    if (args.includes('--apply')) return {code:1,stdout:''};
    return wrap({operation:'run.capture-success', applied:false, preview_token:`1.${'e'.repeat(64)}`,
      details:{task_id:taskId,run_id:runId,host_binding:'a'.repeat(64),visibility:'private',expected_revision:1,
        action:'One check passed',outcome:'succeeded',task_anchor:'d'.repeat(64),task_source_count:1,sources:[{path:'README.md',sha256:'f'.repeat(64)}]}});
  });
  await f.command('tasks on --progress');
  await f.emit('turn_start',finished);
  await f.handoff(draft);
  await f.emit('turn_end',finished);
  const work = {toolCallId:'work',toolName:'check',durationMs:1,isError:false};
  let asks = 0;
  f.ctx.ui.confirm = async title => {assert.match(title,/success report/); return ++asks === 2;};
  for (const i of [1,2]) {
    await f.emit('turn_start',{turnIndex:i});
    await f.emit('tool_execution_end',work);
    await f.emit('turn_end',{turnIndex:i,messageEntryId:`check-${i}`,outcome:'completed',toolResults:[work]});
    await f.emit('turn_start',finished);
    await f.handoff({action:'progress',progress:'One check passed',sources:['README.md']});
    await f.emit('turn_end',{...finished,messageEntryId:`review-${i}`});
    if (i === 1) assert.equal(calls.length,1);
  }
  assert.equal(calls.length,3);
  assert.equal(calls.filter(args=>args.includes('--apply')).length,1);
  assert.deepEqual(f.active,['other']);
  assert.match(f.notifications.at(-1), /progress result unknown/);
});

test('resume withholds a changed report during model approval and default mode excludes reports', async () => {
  let version = 1;
  const f = fixture((_args, wrap) => wrap({schema:'acf.task-resolution',schema_version:1,state:'available',
    host_binding:'a'.repeat(64),record:{task_id:taskId,revision:2,goal:'GOAL',next_actions:['NEXT']},
    progress:{state:'available',task_revision:1,reported_success:`PRIVATE_REPORT_${version}`}}));
  await f.command('tasks on');
  await f.emit('turn_start',finished);
  let response = await f.handoff({action:'resume'});
  assert.match(JSON.stringify(response),/GOAL/);
  assert.doesNotMatch(JSON.stringify(response),/PRIVATE_REPORT/);
  await f.command('off');
  await f.command('tasks on --progress');
  f.ctx.ui.confirm = async (_title, message) => {assert.match(message,/PRIVATE_REPORT_1/); version++; return true;};
  await f.emit('turn_start',finished);
  response = await f.handoff({action:'resume'});
  assert.doesNotMatch(JSON.stringify(response),/PRIVATE_REPORT|GOAL/);
  await f.command('off');
});

test('resume never releases a stale or unapproved task to the model', async () => {
  let revision = 1;
  const f = fixture((_args,wrap) => wrap({schema:'acf.task-resolution',schema_version:1,state:'available',
    host_binding:'a'.repeat(64),record:{task_id:taskId,revision,goal:'PRIVATE_GOAL',next_actions:['PRIVATE_NEXT']}}));
  await f.command('tasks on');
  for (const approve of [false,true]) {
    f.ctx.ui.confirm = async () => {revision++;return approve;};
    await f.emit('turn_start',finished);
    const response = await f.handoff({action:'resume'});
    assert.doesNotMatch(JSON.stringify(response),/PRIVATE_|01234567/);
  }
  await f.command('off');
});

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
