// Test-only in-process provider, deliberately incapable of network requests.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { createAssistantMessageEventStream, type AssistantMessage } from "@earendil-works/pi-ai";
import { Type } from "typebox";

export default function fixture(pi: ExtensionAPI) {
  pi.registerTool({
    name: "acf_test_ok", label: "Synthetic success", description: "Return a test fixture",
    parameters: Type.Object({}),
    async execute() { return { content: [{ type: "text", text: "PRIVATE_TEST_TOOL_BODY" }], details: {} }; },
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
      const output: AssistantMessage = {
        role: "assistant", api: model.api, provider: model.provider, model: model.id,
        timestamp: Date.now(), stopReason: tools ? "toolUse" : "stop",
        usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
        content: tools ? names.map((name, i) => ({
          type: "toolCall", id: `fixture_${i}`, name, arguments: {},
        })) : [{ type: "text", text: "Synthetic final reply" }],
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
