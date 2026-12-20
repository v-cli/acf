import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { createHash } from "node:crypto";
import { isAbsolute } from "node:path";

const KEY = "acf-receipts";
const TTL = 30 * 60_000;
const AUTO_TTL = 10 * 60_000;
const AUTO_LIMIT = 8;
const TURN_LIMIT = 128;
const CALL_LIMIT = 256;
const TASK_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const BINDING = /^[a-f0-9]{64}$/;
const PREVIEW_TOKEN = /^[0-9]{1,20}\.[a-f0-9]{64}$/;
const SAVE_REJECTIONS = new Map([
  ["not_found", "task not found in this mount"],
  ["not_granted", "task or run evidence is restricted"],
  ["revision_conflict", "task revision changed; inspect the task before retrying"],
  ["review_required", "task evidence needs review"],
  ["event_conflict", "different data is already recorded for this event"],
  ["stale_preview", "preview expired or changed"],
]);

type AutoGrant = {
  revision: string;
  expires: number;
  remaining: number;
  controller: AbortController;
  timer: ReturnType<typeof setTimeout>;
  inFlight?: string;
};
type Turn = { index: number; calls: Set<string>; errors: number; notRun: number; failed: number; incomplete: boolean; auto?: AutoGrant };
type Pending = { turn: number; event: string; failed: number; uncertainRevision?: string };
type Reply = { data?: unknown; error?: string };
type Capture = {
  cwd: string;
  session: string;
  task: string;
  binding: string;
  expires: number;
  controller: AbortController;
  seen: Set<string>;
  turn?: Turn;
  pending?: Pending;
  saving?: boolean;
  auto?: AutoGrant;
  autoEpoch: number;
  last?: string;
  stop?: () => void;
};

function object(data: unknown): Record<string, unknown> | undefined {
  return data !== null && typeof data === "object" && !Array.isArray(data) ? data as Record<string, unknown> : undefined;
}

// Pi entry IDs aren't UUIDs. Use a versioned, deterministic mapping without sending raw IDs.
function opaqueId(domain: string, value: string) {
  const hex = createHash("sha256").update(JSON.stringify(["acf.pi.v1", domain, value])).digest("hex");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-8${hex.slice(13, 16)}-8${hex.slice(17, 20)}-${hex.slice(20, 32)}`;
}

function validRevision(value: string | undefined): value is string {
  return !!value && /^[1-9][0-9]{0,15}$/.test(value) && Number.isSafeInteger(Number(value));
}

function counts(value: unknown): string | undefined {
  const data = object(value);
  if (data?.schema !== "acf.overview" || data.schema_version !== 1) return;
  const parts = [];
  for (const kind of ["tasks", "memories", "runs"] as const) {
    const row = object(data[kind]);
    if (!row || typeof row.visible !== "number" || !Number.isSafeInteger(row.visible) || row.visible < 0 ||
        typeof row.complete !== "boolean" || typeof row.state !== "string" ||
        !["empty", "restricted", "incomplete", "available"].includes(row.state)) return;
    const value = row.state === "available" ? `${row.visible}${row.complete ? "" : "+"}` : row.state;
    parts.push(`${kind} ${value}`);
  }
  return parts.join(", ");
}

export default function acfReceipts(pi: ExtensionAPI) {
  let capture: Capture | undefined;
  let generation = 0;
  const binary = process.env.ACF_PI_BINARY || "acf";
  const now = () => performance.now();

  function clear(ctx: ExtensionContext, text?: string) {
    generation++;
    const old = capture;
    capture = undefined;
    old?.controller.abort();
    if (old?.auto) {
      clearTimeout(old.auto.timer);
      old.auto.controller.abort();
      if (text && old.auto.inFlight) text += `; verify in-flight run ${old.auto.inFlight}`;
    }
    old?.stop?.();
    ctx.ui.setStatus(KEY, text);
  }

  async function invoke(cwd: string, args: string[], signal?: AbortSignal): Promise<Reply> {
    if (signal?.aborted || (binary !== "acf" && !isAbsolute(binary))) return { error: "unavailable" };
    try {
      const result = await pi.exec(binary, ["--project", cwd, "--json", ...args], {
        cwd, signal, timeout: 2000, maxBuffer: 32 * 1024,
      });
      if (result.killed || result.truncated) return { error: "unavailable" };
      const reply = object(JSON.parse(result.stdout));
      if (reply?.protocolVersion !== "acf/1.0") return { error: "unavailable" };
      if (result.code === 0 && reply.ok === true) return { data: reply.data };
      const code = object(reply.error)?.code;
      if (reply.ok === false && result.code !== 0 && typeof code === "string") {
        if (["host_scope_changed", "mount_conflict", "not_attached"].includes(code)) return { error: "mount" };
        if (SAVE_REJECTIONS.has(code)) return { error: code };
      }
    } catch {
      // Never relay CLI stdout, stderr or exception details to the UI.
    }
    return { error: "unavailable" };
  }

  function query(cwd: string, options: string[], signal?: AbortSignal) {
    return invoke(cwd, ["overview", ...options], signal);
  }

  async function readBinding(ctx: ExtensionContext) {
    const reply = await query(ctx.cwd, ["--host-binding"]);
    const data = object(reply.data);
    return data?.schema === "acf.overview-host-binding" && data.schema_version === 1 &&
      typeof data.binding === "string" && BINDING.test(data.binding) ? data.binding : undefined;
  }

  function valid(s: Capture, ctx: ExtensionContext) {
    if (capture !== s) return false;
    if (ctx.cwd !== s.cwd || ctx.sessionManager.getSessionId() !== s.session || now() >= s.expires) {
      clear(ctx, "ACF: capture expired or session changed");
      return false;
    }
    return true;
  }

  function stopAuto(s: Capture, ctx: ExtensionContext, reason: string) {
    s.autoEpoch++;
    const old = s.auto;
    s.auto = undefined;
    if (old) {
      clearTimeout(old.timer);
      old.controller.abort();
    }
    ctx.ui.notify(`ACF: automatic run saving ${reason}${old?.inFlight ? `; verify in-flight run ${old.inFlight}` : ""}`);
  }

  function autoActive(s: Capture, ctx: ExtensionContext, grant: AutoGrant) {
    if (s.auto !== grant || grant.controller.signal.aborted) return false;
    if (now() >= grant.expires || grant.remaining <= 0) {
      stopAuto(s, ctx, now() >= grant.expires ? "expired" : "limit reached; disabled");
      return false;
    }
    return true;
  }

  function publish(s: Capture, ctx: ExtensionContext, receipt: string) {
    s.last = receipt;
    ctx.ui.setStatus(KEY, receipt);
  }

  function subscribe(s: Capture, owner: ExtensionContext) {
    const timer = setTimeout(() => {
      if (capture === s) clear(owner, "ACF: capture expired");
    }, TTL);
    timer.unref();
    const unsub = [
      pi.on("turn_start", (event, ctx) => {
        if (!valid(s, ctx)) return;
        if (s.seen.size >= TURN_LIMIT) {
          clear(ctx, "ACF: capture limit reached; enable again to continue");
          return;
        }
        const auto = s.auto && autoActive(s, ctx, s.auto) ? s.auto : undefined;
        s.turn = { index: event.turnIndex, calls: new Set(), errors: 0, notRun: 0, failed: 0, incomplete: false, auto };
      }),
      pi.on("tool_execution_end", (event, ctx) => {
        if (!valid(s, ctx) || !s.turn || event.parentToolCallId) return;
        const turn = s.turn;
        if (turn.calls.has(event.toolCallId)) return;
        if (turn.calls.size >= CALL_LIMIT || event.toolCallId.length > 512) {
          turn.incomplete = true;
          return;
        }
        turn.calls.add(event.toolCallId);
        if (event.isError) turn.errors++;
        if (event.durationMs === undefined) turn.notRun++;
        else if (event.isError) turn.failed++;
      }),
      pi.on("turn_end", async (event, ctx) => {
        if (!valid(s, ctx) || !s.turn || s.turn.index !== event.turnIndex) return;
        const turn = s.turn;
        s.turn = undefined;
        if (typeof event.messageEntryId !== "string" || !event.messageEntryId || event.messageEntryId.length > 512) {
          clear(ctx, "ACF: incompatible Pi turn event; capture disabled");
          return;
        }
        if (s.seen.has(event.messageEntryId)) return;
        s.seen.add(event.messageEntryId);
        const ordinal = s.seen.size;
        if (event.outcome !== "completed" || ctx.signal?.aborted) {
          const status = event.outcome === "aborted" || ctx.signal?.aborted ? "interrupted" : "failed";
          publish(s, ctx, `ACF: turn ${ordinal} ${status}; live overview skipped; nothing saved`);
          return;
        }
        const signal = ctx.signal ? AbortSignal.any([ctx.signal, s.controller.signal]) : s.controller.signal;
        const reply = await query(s.cwd, ["--expect-host-binding", s.binding], signal);
        if (!valid(s, ctx)) return;
        if (reply.error === "mount") {
          clear(ctx, "ACF: mount changed or unavailable; capture disabled");
          return;
        }
        const live = signal.aborted ? undefined : counts(reply.data);
        const limit = turn.incomplete ? "+" : "";
        const outcome = signal.aborted ? "interrupted" : "completed";
        const eligible = !signal.aborted && !turn.incomplete && turn.failed > 0;
        if (eligible && !s.pending?.uncertainRevision && !s.saving) {
          s.pending = { turn: ordinal, event: opaqueId("turn", event.messageEntryId), failed: turn.failed };
        }
        const pending = eligible && s.pending?.turn === ordinal ? s.pending : undefined;
        const auto = pending && turn.auto && autoActive(s, ctx, turn.auto) ? turn.auto : undefined;
        const receipt = `ACF: turn ${ordinal} ${outcome}; calls ${turn.calls.size}${limit}, errors ${turn.errors}, not run ${turn.notRun}; ${auto ? "automatic private run pending" : "nothing saved"}`;
        publish(s, ctx, receipt);
        // Do not retain overview counts in the footer or last-receipt state.
        const offer = pending && !auto ? `; review with /acf-capture save ${ordinal} <task revision>` : "";
        ctx.ui.notify(`${receipt}; ${live ? `live ${live}` : "live overview unavailable"}${offer}`);
        if (auto && pending) await saveRecord(s, pending, auto.revision, ctx, auto, signal);
      }),
      pi.on("agent_settled", (event, ctx) => {
        if (!valid(s, ctx) || !s.turn) return;
        s.turn = undefined;
        publish(s, ctx, event.aborted ? "ACF: run interrupted before turn end; nothing saved" :
          "ACF: turn end not observed; nothing saved");
      }),
    ];
    s.stop = () => { clearTimeout(timer); for (const unsubscribe of unsub) unsubscribe(); };
  }

  async function save(ctx: ExtensionContext, turn: string, revision: string) {
    const s = capture;
    if (!s || !valid(s, ctx)) {
      ctx.ui.notify("ACF: no active capture", "warning");
      return;
    }
    const pending = s.pending;
    if (!pending || String(pending.turn) !== turn) {
      ctx.ui.notify("ACF: that turn is not available for review", "warning");
      return;
    }
    if (pending.uncertainRevision && revision !== pending.uncertainRevision) {
      ctx.ui.notify(`ACF: retry this event with the original task revision ${pending.uncertainRevision}`, "warning");
      return;
    }
    if (s.saving || !ctx.isIdle()) {
      ctx.ui.notify("ACF: wait for the active run or save review to finish", "warning");
      return;
    }
    await saveRecord(s, pending, revision, ctx);
  }

  async function saveRecord(s: Capture, pending: Pending, revision: string, ctx: ExtensionContext, auto?: AutoGrant, turnSignal?: AbortSignal) {
    const turn = pending.turn;
    const args = ["run", "capture-failures", "--task", s.task, "--expected", revision,
      "--expect-host-binding", s.binding, "--session", opaqueId("session", s.session),
      "--event", pending.event, "--failed-tools", String(pending.failed)];
    const captureSignal = turnSignal ?? s.controller.signal;
    const signal = auto ? AbortSignal.any([captureSignal, auto.controller.signal]) : captureSignal;
    if (s.saving || signal.aborted) return;
    s.saving = true;
    try {
      const preview = await invoke(s.cwd, args, signal);
      if (!valid(s, ctx) || signal.aborted || (auto && !autoActive(s, ctx, auto))) return;
      if (preview.error === "mount") {
        clear(ctx, "ACF: mount changed or unavailable; capture disabled");
        return;
      }
      const plan = object(preview.data);
      const details = object(plan?.details);
      const token = plan?.preview_token;
      const runId = details?.run_id;
      const action = `Pi completed turn: failed tool calls = ${pending.failed}.`;
      if (plan?.operation !== "run.capture-failures" || plan.applied !== false ||
          details?.task_id !== s.task || details.expected_revision !== Number(revision) ||
          details.host_binding !== s.binding || details.action !== action ||
          details.visibility !== "private" || details.outcome !== "failed" ||
          typeof runId !== "string" || !TASK_ID.test(runId) ||
          typeof token !== "string" || !PREVIEW_TOKEN.test(token)) {
        ctx.ui.notify(`ACF: save not attempted; ${SAVE_REJECTIONS.get(preview.error ?? "") ?? "compatible preview unavailable"}`, "warning");
        if (auto && s.auto === auto) stopAuto(s, ctx, "disabled after preview rejection");
        return;
      }
      if (!auto) {
        if (!ctx.isIdle()) return;
        const accepted = await ctx.ui.confirm("Save one private ACF run?",
          `Turn ${turn} in ${s.cwd}\n${action}\nTask ${s.task} at revision ${revision}. Run ${runId}. ` +
          "Save only this record locally, with the task's evidence references. No transcript or shared file will be saved.",
          { timeout: 30_000 });
        if (!valid(s, ctx)) return;
        if (accepted !== true || !ctx.isIdle() || s.pending !== pending) {
          ctx.ui.notify("ACF: save not attempted; confirmation declined or session changed");
          return;
        }
      } else {
        if (!autoActive(s, ctx, auto) || s.pending !== pending || signal.aborted) return;
        auto.remaining--;
        auto.inFlight = runId;
      }
      const reply = await invoke(s.cwd, [...args, "--apply", token, "--yes"], signal);
      if (auto) auto.inFlight = undefined;
      if (!valid(s, ctx)) return;
      if (reply.error === "mount") {
        clear(ctx, "ACF: mount changed or unavailable; capture disabled");
        return;
      }
      const rejection = SAVE_REJECTIONS.get(reply.error ?? "");
      if (rejection) {
        ctx.ui.notify(`ACF: save rejected; ${rejection}`, "warning");
        if (auto && s.auto === auto) stopAuto(s, ctx, "disabled after save rejection");
        return;
      }
      const data = object(reply.data);
      if (data?.schema !== "acf.observed-run-receipt" || data.schema_version !== 1 ||
          data.run_id !== runId || data.revision !== 1 || (data.status !== "saved" && data.status !== "already_saved")) {
        pending.uncertainRevision = revision;
        publish(s, ctx, `ACF: turn ${turn} save result unknown`);
        ctx.ui.notify(`ACF: save result unknown for run ${runId}; retry /acf-capture save ${turn} ${revision} to check the same event`, "warning");
        if (auto && s.auto === auto) stopAuto(s, ctx, "disabled after unknown result");
        return;
      }
      s.pending = undefined;
      const result = data.status === "saved" ? "saved" : "already saved";
      publish(s, ctx, `ACF: turn ${turn} private run ${result}`);
      ctx.ui.notify(`ACF: private run ${result}: ${runId} (revision 1)${auto ? " under session approval" : ""}`);
      if (auto && s.auto === auto && auto.remaining === 0) stopAuto(s, ctx, "limit reached; disabled");
      // Never make the commit receipt contingent on this independent query.
      const live = await query(s.cwd, ["--expect-host-binding", s.binding], captureSignal);
      if (!valid(s, ctx)) return;
      const summary = counts(live.data);
      ctx.ui.notify(`ACF: post-save ${summary ? `live ${summary}` : "live overview unavailable"}`);
      if (live.error === "mount") clear(ctx, "ACF: mount changed or unavailable; capture disabled");
    } finally {
      s.saving = false;
    }
  }

  async function enableAuto(s: Capture, ctx: ExtensionContext, revision: string) {
    if (!ctx.isIdle() || s.saving || s.pending?.uncertainRevision || s.auto) {
      ctx.ui.notify("ACF: stop any existing automatic approval and resolve pending saves before enabling", "warning");
      return;
    }
    const epoch = ++s.autoEpoch;
    const target = ["run", "capture-target", "--task", s.task, "--expected", revision, "--expect-host-binding", s.binding];
    const stillCurrent = () => valid(s, ctx) && epoch === s.autoEpoch && ctx.isIdle() && !s.saving && !s.pending?.uncertainRevision;
    const verifyTarget = async () => {
      const reply = await invoke(s.cwd, target, s.controller.signal);
      if (!stillCurrent()) return false;
      if (reply.error === "mount") {
        clear(ctx, "ACF: mount changed or unavailable; capture disabled");
        return false;
      }
      const data = object(reply.data);
      if (data?.schema === "acf.run-capture-target" && data.schema_version === 1 &&
          data.task_id === s.task && data.revision === Number(revision) && data.host_binding === s.binding) return true;
      ctx.ui.notify(`ACF: automatic run saving not enabled; ${SAVE_REJECTIONS.get(reply.error ?? "") ?? "compatible target check unavailable"}`, "warning");
      return false;
    };
    if (!(await verifyTarget()) || !stillCurrent()) return;
    const accepted = await ctx.ui.confirm("Automatically save private ACF failure runs for this session?",
      `${s.cwd}\nTask ${s.task} at revision ${revision}. For up to 10 minutes, while capture is active, ` +
      `approve at most ${AUTO_LIMIT} future completed turns with executed tool failures. ` +
      "Only one private run per eligible turn will be saved, with the failure count and task evidence references. " +
      "No task updates, memory candidates, shared files or transcripts. Stop with /acf-capture auto off.",
      { timeout: 30_000 });
    if (!stillCurrent()) return;
    if (accepted !== true) {
      ctx.ui.notify("ACF: automatic run saving declined");
      return;
    }
    if (!(await verifyTarget()) || !stillCurrent()) return;
    const expires = Math.min(now() + AUTO_TTL, s.expires);
    const timer = setTimeout(() => {
      if (capture === s && s.auto === grant) stopAuto(s, ctx, "expired");
    }, expires - now());
    timer.unref();
    const grant = { revision, expires, remaining: AUTO_LIMIT, controller: new AbortController(), timer };
    s.auto = grant;
    ctx.ui.notify(`ACF: automatic run saving enabled for task ${s.task} revision ${revision}; at most ${AUTO_LIMIT} future runs`);
  }

  pi.registerCommand("acf-capture", {
    description: "ACF live receipts: on <task UUID> | status | off | save <turn> <revision> | auto on <revision> | auto off",

    handler: async (args, ctx) => {
      if (!ctx.hasUI) return;
      const [action, id, ...extra] = args.trim().split(/\s+/);
      if (action === "auto") {
        const s = capture;
        if (!s || !valid(s, ctx)) {
          ctx.ui.notify("ACF: no active capture", "warning");
        } else if (id === "off" && !extra.length) {
          stopAuto(s, ctx, "disabled");
        } else if (id === "on" && extra.length === 1 && validRevision(extra[0])) {
          await enableAuto(s, ctx, extra[0]);
        } else {
          ctx.ui.notify("Use /acf-capture auto on <task revision> or /acf-capture auto off", "warning");
        }
        return;
      }
      if (action === "save") {
        if (!id || !/^[1-9][0-9]{0,2}$/.test(id) || extra.length !== 1 || !validRevision(extra[0])) {
          ctx.ui.notify("Use /acf-capture save <turn> <task revision>", "warning");
          return;
        }
        await save(ctx, id, extra[0]);
        return;
      }
      if (action === "off" && !id) {
        clear(ctx, "ACF: capture disabled");
        return;
      }
      if (action === "status" && !id) {
        if (capture) valid(capture, ctx);
        const pending = capture?.pending;
        const review = pending ? `; /acf-capture save ${pending.turn} ${pending.uncertainRevision ?? "<task revision>"}` : "";
        const grant = capture?.auto;
        const automatic = grant && capture && autoActive(capture, ctx, grant) ?
          `; automatic runs on at revision ${grant.revision} (${grant.remaining} remaining)` : "; automatic runs off";
        ctx.ui.notify(capture ? `${capture.last ?? "ACF: capture enabled; no turn receipt yet"}; selected task ${capture.task}${review}${automatic}` : "ACF: capture not enabled");
        return;
      }
      if (action !== "on" || !id || !TASK_ID.test(id) || extra.length) {
        ctx.ui.notify("Use /acf-capture on <task UUID>, status, off, save <turn> <task revision>, auto on <revision>, or auto off", "warning");
        return;
      }
      if (!ctx.isIdle()) {
        ctx.ui.notify("ACF: wait for the current run to settle before enabling capture", "warning");
        return;
      }
      clear(ctx, "ACF: capture not enabled");
      const attempt = generation;
      const binding = await readBinding(ctx);
      if (attempt !== generation) return;
      if (!binding) {
        ctx.ui.notify("ACF: no active mount or compatible CLI; capture not enabled", "warning");
        return;
      }
      const accepted = await ctx.ui.confirm("Enable temporary ACF receipts?",
        `For this Pi session and current mount, associate live turn and tool status with task ${id.toLowerCase()} for up to 30 minutes. This approval does not save records or authorize writes.`,
        { timeout: 30_000 });
      if (attempt !== generation) return;
      if (!accepted) {
        ctx.ui.setStatus(KEY, "ACF: capture declined");
        return;
      }
      const checked = await readBinding(ctx);
      if (attempt !== generation) return;
      if (binding !== checked || !ctx.isIdle()) {
        ctx.ui.setStatus(KEY, "ACF: mount or run changed; capture not enabled");
        return;
      }
      capture = { cwd: ctx.cwd, session: ctx.sessionManager.getSessionId(), task: id.toLowerCase(), binding,
        expires: now() + TTL, controller: new AbortController(), seen: new Set(), autoEpoch: 0 };
      subscribe(capture, ctx);
      ctx.ui.setStatus(KEY, "ACF: capture enabled (session only; nothing is saved)");
    },
  });

  pi.on("session_tree", (_event, ctx) => clear(ctx, "ACF: capture disabled after branch change"));
  pi.on("session_shutdown", (_event, ctx) => clear(ctx));
}
