// Offline Codex peer for the browser test. Only the model is scripted. Discovery,
// approval, computation, and manuscript publication use the running T3 server.
import { randomUUID } from "node:crypto";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { delimiter, join } from "node:path";
import { createInterface } from "node:readline";

export function setupCodex(home, temp) {
  const bin = join(temp, "bin");
  const codexHome = join(temp, "codex-home");
  const user = join(home, "userdata");
  for (const path of [bin, codexHome, user]) mkdirSync(path, { recursive: true });
  const binaryPath = join(bin, "codex");
  writeFileSync(
    binaryPath,
    `#!/usr/bin/env node\nprocess.env.HOME = ${JSON.stringify(temp)};\nimport(${JSON.stringify(import.meta.url)}).then(m => m.serve());\n`,
    { mode: 0o700 },
  );
  writeFileSync(
    join(user, "settings.json"),
    JSON.stringify({
      providerInstances: { codex: { driver: "codex", enabled: true, config: { binaryPath } } },
    }),
  );
  return {
    PATH: bin + delimiter + process.env.PATH,
    CODEX_HOME: codexHome,
    OPENAI_API_KEY: "",
    CODEX_API_KEY: "",
    ATHENA_TEST_CODEX_LOG: join(temp, "codex.log"),
  };
}

const report = {
  title: "Synthetic Signal Study of Grouped Classification and Independent Verification",
  abstract:
    "We compared classifiers on generated signals and checked the saved predictions independently.",
  introduction:
    "Signals from the same group can resemble each other. A useful test keeps those groups together.",
  related_work:
    "This controlled exercise uses a baseline for context and makes no claims about published work.",
  methods:
    "The experiment held out complete groups and used the same split to evaluate each classifier.",
  results_analysis:
    "The saved measurements show how the proposed classifier compared with the baseline on held out groups.",
  discussion:
    "Independent verification checks that the reported comparison follows from the saved predictions.",
  limitations:
    "The generated signals omit many sources of variation that occur in measurements from real sensors.",
  conclusion:
    "The comparison documents a reproducible synthetic exercise. Transfer to measured signals requires further study.",
};

const name = "athena_research";
const version = "2026-07-28";
const write = (frame) => process.stdout.write(JSON.stringify(frame) + "\n");
const log = (event) => {
  if (process.env.ATHENA_TEST_CODEX_LOG)
    appendFileSync(process.env.ATHENA_TEST_CODEX_LOG, event + "\n");
};

// Sessionless MCP sends elicitation requests in the result. Only the app's
// actual answer goes into the continuation. Keep the provider token in memory.
async function mcp(server, method, params, signal) {
  const url = new URL(server.url);
  if (
    url.protocol !== "http:" ||
    !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname) ||
    url.pathname !== "/mcp"
  )
    throw Error("Expected the isolated T3 MCP endpoint");
  const response = await fetch(url, {
    method: "POST",
    headers: {
      Authorization: server.http_headers.Authorization,
      accept: "application/json, text/event-stream",
      "content-type": "application/json",
      "mcp-method": method,
      "mcp-protocol-version": version,
      ...(params.name ? { "mcp-name": params.name } : {}),
    },
    redirect: "error",
    signal,
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: randomUUID(),
      method,
      params: {
        ...params,
        _meta: {
          "io.modelcontextprotocol/protocolVersion": version,
          "io.modelcontextprotocol/clientCapabilities": { elicitation: { form: {} } },
          "io.modelcontextprotocol/clientInfo": { name: "athena-browser-test", version: "1.0.0" },
        },
      },
    }),
  });
  log(`${method} ${params.arguments?.action ?? ""} ${response.status}`);
  if (!response.ok) throw Error(`MCP HTTP ${response.status}`);
  const { result, error } = await response.json();
  if (error || !result || result.isError) {
    const reason = error?.message ?? result?.content?.find((item) => item.type === "text")?.text;
    if (typeof reason === "string") {
      log(reason.replace(/Bearer\s+\S+|[A-Za-z0-9_=-]{32,}/gi, "[redacted]").slice(0, 500));
    }
    throw Error(`MCP rejected ${params.arguments?.action ?? method}`);
  }
  return result;
}

async function study(server, ask, signal, message) {
  const list = await mcp(server, "tools/list", {}, signal);
  if (!list.tools.some((t) => t.name === name)) throw Error("Missing Athena research tool");
  const call = async (action, input) => {
    const params = { name, arguments: { action, input } };
    let result = await mcp(server, "tools/call", params, signal);
    if (result.resultType === "input_required") {
      const form = result.inputRequests.athena;
      if (form.method !== "elicitation/create" || form.params.mode !== "form")
        throw Error("Unexpected approval request");
      const reply = await ask(form.params);
      log(reply.action === "accept" ? "UI accepted" : "UI did not accept");
      result = await mcp(
        server,
        "tools/call",
        {
          ...params,
          inputResponses: { athena: { action: reply.action } },
          requestState: result.requestState,
        },
        signal,
      );
    } else if (action === "compare") throw Error("Missing comparison approval");
    if (!result.structuredContent || result.structuredContent.error)
      throw Error(`Missing Athena result for ${action}`);
    return result.structuredContent;
  };
  // The offline peer knows these scenarios. Assertions here exercise the real
  // broker and renderer, not the research judgement of a commercial model.
  const selection = message.match(/CSV-[a-f0-9]{24}\b/)?.[0];
  if (selection) {
    const source = selection;
    const done = await call("analyze_csv", { source, column: "score" });
    const stats = done.measurements?.statistics;
    if (
      !done.measurements?.sha256.startsWith(source.slice(4)) ||
      stats?.rowCount !== 10000 ||
      stats?.statistics?.[0]?.mean !== 6
    )
      throw Error("Selected edition was not analyzed exactly");
    return "CSV verified across 10000 rows";
  }
  if (message.includes("FreeCAD local fixture") || message.includes("ngspice local fixture")) {
    const cad = message.includes("FreeCAD local fixture");
    const pluginId = cad ? "freecad" : "ngspice";
    const toolId = cad ? "freecad_create_bracket" : "ngspice_rc_analysis";
    const catalog = await call("catalog", {});
    if (
      !catalog.canApprove ||
      !catalog.tools.some((entry) => entry.pluginId === pluginId && entry.toolId === toolId)
    )
      throw Error("Missing approval support or " + pluginId);
    const parameters = cad
      ? { widthMm: 48, baseDepthMm: 30, wallHeightMm: 22, thicknessMm: 4, holeDiameterMm: 4 }
      : { resistance_ohms: 1000, capacitance_farads: 1e-6 };
    const done = await call("engineering", { pluginId, toolId, parameters });
    if (done.saved?.length !== 3 || done.status !== "completed")
      throw Error("Missing tool artifacts");
    return pluginId + " local outputs ready";
  }
  if (message.includes("상자 설계")) {
    const catalog = await call("catalog", {});
    if (!catalog.tools.some((tool) => tool.pluginId === "python_cad" && tool.toolId === "box"))
      throw Error("CAD missing");
    const done = await call("engineering", {
      pluginId: "python_cad",
      toolId: "box",
      parameters: { lengthMm: 30, widthMm: 10, heightMm: 20 },
    });
    if (done.data?.volumeMm3 !== 6000 || !done.data?.verified) throw Error("Box was not verified");
    return "상자 설계 완료";
  }
  await call("begin", {
    goal: "Synthetic signal study with independent verification of grouped classification.",
  });
  const trial = await call("compare", { dataset: "signal", seed: 42, minimum: 0.1 });
  if (trial.trials[0].inlineResult !== "{{trial-1.result}}") throw Error("Missing bound result");
  const rejected = await call("report", {
    ...report,
    results_analysis:
      "The proposed classifier achieved 99.99% accuracy, a gain of 75 percentage points.",
  });
  if (
    rejected.status !== "needs_revision" ||
    !rejected.saved.some((file) => file.name === "manuscript-draft.md")
  )
    throw Error("Expected revision before publication");
  const done = await call("report", {
    ...report,
    results_analysis: report.results_analysis + " " + trial.trials[0].inlineResult,
  });
  if (done.status !== "completed" || !done.saved.some((item) => item.name === "manuscript.md"))
    throw Error("Missing saved manuscript");
  return "Research complete";
}

export async function serve() {
  if (process.argv.includes("--version")) return console.log("codex-cli 0.156.1");
  if (!process.argv.includes("app-server")) return console.log("Athena fixture");
  const wire = JSON.parse(
    readFileSync(
      new URL(
        "../../target/athena-t3/apps/server/src/provider/testFixtures/codexMultiAgentWire.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ).responses;
  const threads = new Map();
  const waiting = new Map();
  let requestId = 10000;
  const turn = async (id, params, thread) => {
    const current = { ...wire.turnStart.turn, id: randomUUID() };
    const scope = { threadId: params.threadId, turnId: current.id };
    const controller = new AbortController();
    thread.active = controller;
    const notify = (method, fields) => write({ method, params: { ...scope, ...fields } });
    write({ id, result: { turn: current } });
    notify("turn/started", { turn: current });
    const ask = (form) =>
      new Promise((resolve) => {
        const key = requestId++;
        waiting.set(key, resolve);
        controller.signal.addEventListener(
          "abort",
          () => {
            waiting.delete(key);
            resolve({ action: "cancel" });
          },
          { once: true },
        );
        write({
          id: key,
          method: "mcpServer/elicitation/request",
          params: { ...form, ...scope, serverName: "t3-code" },
        });
      });
    const message = params.input
      .filter((part) => part.type === "text")
      .map((part) => part.text)
      .join("\n");
    const match =
      /Synthetic signal study|합성 신호 연구|상자 설계|FreeCAD local fixture|ngspice local fixture|CSV-[a-f0-9]{24}/.test(
        message,
      );
    let text = "Offline fixture ready";
    if (match && !thread.ephemeral && params.collaborationMode?.mode !== "plan") {
      try {
        text = await study(thread.server, ask, controller.signal, message);
      } catch (error) {
        log(error.message);
        text = "Research stopped";
      }
    }
    const item = {
      type: "agentMessage",
      phase: "final_answer",
      memoryCitation: null,
      id: randomUUID(),
      text,
    };
    if (!controller.signal.aborted) {
      notify("item/started", { item: { ...item, text: "" }, startedAtMs: Date.now() });
      notify("item/agentMessage/delta", { itemId: item.id, delta: text });
      notify("item/completed", { item, completedAtMs: Date.now() });
    }
    notify("turn/completed", {
      turn: { ...current, status: controller.signal.aborted ? "interrupted" : "completed" },
    });
    thread.active = undefined;
  };

  for await (const line of createInterface({ input: process.stdin })) {
    const { id, method, params, result } = JSON.parse(line);
    if (!method) {
      waiting.get(id)?.(result ?? { action: "decline" });
      waiting.delete(id);
      continue;
    }
    if (id === undefined) continue;
    log(method);
    const respond = (value) => write({ id, result: value });
    switch (method) {
      case "initialize":
        respond({
          userAgent: "codex/0.156.1",
          codexHome: process.env.CODEX_HOME,
          platformFamily: "unix",
          platformOs: process.platform === "darwin" ? "macos" : "linux",
        });
        break;
      case "account/read":
        respond({ account: { type: "apiKey" }, requiresOpenaiAuth: false });
        break;
      case "account/rateLimits/read":
        respond({ rateLimits: {} });
        break;
      case "model/list":
        respond({
          nextCursor: null,
          data: [
            {
              id: "gpt-5.4",
              model: "gpt-5.4",
              displayName: "GPT-5.4",
              hidden: false,
              isDefault: true,
              description: "Offline test peer",
              defaultReasoningEffort: "medium",
              supportedReasoningEfforts: [{ reasoningEffort: "medium", description: "Medium" }],
            },
          ],
        });
        break;
      case "config/read":
        respond({ config: {}, origins: {} });
        break;
      case "thread/start":
      case "thread/resume": {
        const key = params.threadId ?? randomUUID();
        threads.set(key, {
          server: params.config?.["mcp_servers.t3-code"],
          ephemeral: params.ephemeral,
        });
        const cwd = params.cwd ?? process.cwd();
        respond({
          ...wire.threadStart,
          cwd,
          model: params.model ?? "gpt-5.4",
          runtimeWorkspaceRoots: [cwd],
          instructionSources: [],
          approvalsReviewer: "user",
          thread: { ...wire.threadStart.thread, id: key, sessionId: key, cwd },
        });
        break;
      }
      case "turn/start":
        void turn(id, params, threads.get(params.threadId));
        break;
      case "turn/interrupt":
        threads.get(params.threadId)?.active?.abort();
        respond({});
        break;
      default:
        respond(method.endsWith("/list") ? { data: [], nextCursor: null } : {});
    }
  }
}
