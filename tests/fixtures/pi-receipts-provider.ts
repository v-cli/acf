// Test-only in-process provider, deliberately incapable of network requests.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { createAssistantMessageEventStream, getCurrentTools, type AssistantMessage } from "@earendil-works/pi-ai";
import { Type } from "typebox";
import { readFile } from "node:fs/promises";

export default function fixture(pi: ExtensionAPI) {
  pi.registerTool({
    name: "acf_test_ok", label: "Synthetic success", description: "Return a test fixture",
    parameters: Type.Object({}),
    async execute() { return { content: [{ type: "text", text: "PRIVATE_TEST_TOOL_BODY" }], details: {} }; },
  });
  pi.registerTool({
    name: "acf_test_check", label: "Check fixture README", description: "Check the isolated project input",
    parameters: Type.Object({}),
    async execute() {
      const source = await readFile("README.md", "utf8");
      if (!/^Build check: [a-f0-9]{12}\n$/.test(source)) throw new Error("Unexpected synthetic input");
      return { content: [{type: "text", text: source.trim()}], details: {} };
    },
  });
  pi.registerTool({
    name: "acf_test_progress", label: "Check result", description: "Verify a separate synthetic result",
    parameters: Type.Object({}),
    async execute() {
      const source = await readFile("docs/check.md", "utf8");
      if (!/^Passed: [a-f0-9]{12}\n$/.test(source)) throw new Error("Unexpected synthetic check result");
      return { content: [{type: "text", text: source.trim()}], details: {} };
    },
  });
  pi.registerTool({
    name: "acf_test_procedure", label: "Review procedure", description: "Check the isolated procedure source",
    parameters: Type.Object({}),
    async execute() {
      const source = await readFile("docs/procedure.md", "utf8");
      if (!/^Check [a-f0-9]{12} before retrying\.\n$/.test(source)) throw new Error("Unexpected procedure fixture");
      return { content: [{type: "text", text: source.trim()}], details: {} };
    },
  });
  pi.registerTool({
    name: "acf_test_edge", label: "Check synthetic input", description: "Run the isolated empty-input regression check",
    parameters: Type.Object({}),
    async execute() {
      const input = await readFile("docs/input.txt", "utf8");
      if (!/^Input: [a-f0-9]{12}\n$/.test(input)) throw new Error("PRIVATE_TEST_EMPTY_INPUT");
      return { content: [{type: "text", text: input.trim()}], details: {} };
    },
  });
  pi.registerTool({
    name: "acf_test_failure", label: "Synthetic failure", description: "Fail while executing the test tool",
    parameters: Type.Object({}),
    async execute() { throw new Error("PRIVATE_TEST_TOOL_FAILURE"); },
  });
  pi.registerTool({
    name: "acf_test_wait", label: "Synthetic wait", description: "Wait for test cancellation",
    parameters: Type.Object({}),
    async execute(_id, _params, signal) {
      if (!signal?.aborted) await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, 5000);
        signal?.addEventListener("abort", () => { clearTimeout(timer); resolve(); }, { once: true });
      });
      return { content: [{ type: "text", text: "Finished waiting" }], details: {} };
    },
  });
  pi.registerProvider("acf-test", {
    api: "acf-test-api",
    apiKey: "synthetic-not-a-credential",
    baseUrl: "http://127.0.0.1:1",
    models: [{ id: "fixture", name: "Offline fixture", reasoning: false, input: ["text"],
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 32768, maxTokens: 4096 }],
    streamSimple(model, context) {
      const stream = createAssistantMessageEventStream();
      const latest = context.messages.at(-1);
      const tools = latest?.role === "user";
      const input = tools ? JSON.stringify(latest.content) : "";
      const names = input.includes("ABORT_FIXTURE") ? ["acf_test_wait"] : input.includes("FAIL_FIXTURE") ?
        ["acf_test_failure", "acf_test_unknown"] : ["acf_test_ok", "acf_test_unknown"];
      // Only generate these fixture calls when Pi actually declares the handoff tool.
      const enabled = getCurrentTools(context.messages).find(tool => tool.name === "acf_handoff");
      const progressEnabled = enabled && Object.hasOwn(enabled.parameters.properties, "progress");
      const candidateEnabled = enabled && Object.hasOwn(enabled.parameters.properties, "kind");
      const procedure = latest?.role === "toolResult" && latest.toolName === "acf_test_procedure" && !latest.isError;
      const progressChecked = latest?.role === "toolResult" && latest.toolName === "acf_test_progress" && !latest.isError;
      const checked = latest?.role === "toolResult" && latest.toolName === "acf_test_check" && !latest.isError;
      const resumed = latest?.role === "toolResult" && latest.toolName === "acf_handoff";
      const edgeChecked = latest?.role === "toolResult" && latest.toolName === "acf_test_edge" && !latest.isError;
      const result = checked || resumed || progressChecked || procedure || edgeChecked ? latest.content.find(c => c.type === "text")?.text ?? "" : "";
      const lastUser = context.messages.findLast(message => message.role === "user");
      const finish = !!lastUser && JSON.stringify(lastUser.content).includes("完成边界复核");
      const proposal = !enabled ? undefined : edgeChecked && finish ? {action: "next", next: []} :
        edgeChecked && progressEnabled ? {action: "progress", progress: `输入复测通过 ${result.split(": ")[1]}`, sources: ["docs/input.txt"]} : procedure && candidateEnabled ? {
        action: "candidate", kind: "procedure", title: "重试前的检查", body: `仅在隔离测试重试时核对 ${result.split(" ")[1]}。`, sources: ["docs/procedure.md"],
      } : progressChecked ? {
        action: "progress", progress: `边界检查通过 ${result.split(": ")[1]}`, sources: ["docs/check.md"],
      } : checked ? {
        action: "start", goal: `核对构建说明 ${result.split(": ")[1]}`, next: ["补空输入用例"], sources: ["README.md"],
        ...(progressEnabled ? {progress: "构建说明检查通过"} : {}),
      } : input.includes("继续上次任务") ? {action: "resume"} :
        input.includes("更改下一步") ? {action: "next", next: ["复核边界测试"]} :
        input.includes("清空下一步") ? {action: "next", next: []} : undefined;
      const calls = proposal ? ["acf_handoff"] : input.includes("核对构建说明") ? ["acf_test_check"] :
        input.includes("检查边界结果") ? ["acf_test_progress"] : input.includes("核对重试流程") ? ["acf_test_procedure"] :
        /运行空输入检查|复测已修复的输入|完成边界复核/.test(input) ? ["acf_test_edge"] : names;
      const useTool = tools || !!proposal;
      const output: AssistantMessage = {
        role: "assistant", api: model.api, provider: model.provider, model: model.id,
        timestamp: Date.now(), stopReason: useTool ? "toolUse" : "stop",
        usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
        content: useTool ? calls.map((name, i) => ({
          type: "toolCall", id: `fixture_${context.messages.length}_${i}`, name, arguments: proposal ?? {},
        })) : [{ type: "text", text: resumed ? result : "Synthetic final reply" }],
      };
      stream.push({ type: "start", partial: output });
      if (output.stopReason === "toolUse" || output.stopReason === "stop") {
        stream.push({ type: "done", reason: output.stopReason, message: output });
      }
      stream.end();
      return stream;
    },
  });
}
