#!/usr/bin/env node
// Offline application protocol peer. Executed as either "codex" or "claude".
import { createInterface } from "node:readline";
import { appendFileSync, writeFileSync, readFileSync, existsSync } from "node:fs";
import { basename } from "node:path";
import assert from "node:assert/strict";

const lines = createInterface({ input: process.stdin });
const output = (frame) => console.log(JSON.stringify(frame));
const codex = basename(process.argv[1]) === "codex";
if (process.argv[2] === "--version") {
  console.log((codex ? "codex-cli" : "claude") + " 1.2.3");
  process.exit(0);
}
if (codex && process.argv[2] === "exec") {
  const chunks = [];
  for await (const line of lines) chunks.push(line);
  assert.ok(chunks.join("\n").includes("src/test.rs"));
  assert.ok(process.argv.includes("--ephemeral"));
  assert.ok(process.argv.includes("read-only"));
  writeFileSync(
    process.argv[process.argv.indexOf("--output-last-message") + 1],
    JSON.stringify({ stops: [{ title: "파일 확인", files: [{ path: "src/test.rs" }] }] }),
  );
  process.exit(0);
}
if (!codex && process.argv[2] === "auth") {
  if (process.argv[3] === "status")
    output({ loggedIn: true, authMethod: "claudeai", email: "local@example.invalid" });
  if (process.argv[3] === "login") {
    assert.equal(process.env.BROWSER, "true");
    console.log("https://claude.ai.fake.invalid/bad");
    console.log("https://claude.ai/fixture");
    for await (const line of lines) {
      assert.equal(line, "LOCAL_CODE");
      break;
    }
  }
  process.exit(0);
}
let account = { type: "chatgpt", email: "local@example.invalid", planType: "pro" };
let conversation = "fixture-session";
let endpoint, route, checkRoute;
async function gateway() {
  const { execFileSync } = await import("node:child_process");
  const bridgeEnv = {
    ...process.env,
    T3CODE_BRIDGE_URL: endpoint.url,
    T3CODE_BRIDGE_KEY: endpoint.http_headers.Authorization,
  };
  const input = [
    { method: "initialize", params: { protocolVersion: "2025-06-18" }, id: 1 },
    { method: "ping", id: 2 },
  ]
    .map((q) => JSON.stringify({ jsonrpc: "2.0", ...q }) + "\n")
    .join("");
  const result = execFileSync(process.env.FIXTURE_BRIDGE, ["_mcp-bridge"], {
    input,
    encoding: "utf8",
    env: bridgeEnv,
    timeout: 5000,
  });
  const lines = result
    .trim()
    .split("\n")
    .map((s) => JSON.parse(s));
  assert.equal(lines.length, 2);
  assert.deepEqual(lines[1].result, {});
  assert.match(route.url, /^http:\/\/127\.0\.0\.1:\d+\/mcp\/up\/upstream$/);
  assert.ok(!JSON.stringify(route).includes("private"));
  checkRoute = (extra = {}, method = "ping") =>
    fetch(route.url, {
      method: "POST",
      headers: {
        ...route.http_headers,
        "x-local": "local",
        "content-type": "application/json",
        ...extra,
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 3, method, params: {} }),
    });
  assert.equal((await checkRoute({ "mcp-session-id": "wrong" })).status, 404);
  assert.equal((await checkRoute({ origin: "http://example.invalid" })).status, 401);
  const first = await checkRoute({}, "initialize");
  assert.equal(first.headers.get("set-cookie"), null);
  assert.equal(first.headers.get("mcp-session-id"), "id-1");
  assert.equal((await first.json()).result.ok, true);
  assert.equal((await (await checkRoute({ "mcp-session-id": "id-1" })).json()).result.ok, true);
}
function answer() {
  output({ method: "item/agentMessage/delta", params: { threadId: conversation, delta: "안녕" } });
  output({
    method: "item/completed",
    params: {
      threadId: conversation,
      item: {
        type: "agentMessage",
        id: "answer",
        text: "안녕하세요 🌎",
      },
    },
  });
  output({
    method: "turn/completed",
    params: {
      threadId: conversation,
      turn: {
        id: "fixture-turn",
        status: "completed",
      },
    },
  });
}

for await (const line of lines) {
  const frame = JSON.parse(line);
  if (codex) {
    const { id, method, params } = frame;
    switch (method) {
      case "initialize":
        output({ id, result: { userAgent: "fixture" } });
        break;
      case "initialized":
        break;
      case "model/list":
        output({ id, result: { data: [{ id: "fixture-discovered", displayName: "Local" }] } });
        break;
      case "account/rateLimits/read":
        output({
          id,
          result: {
            rateLimits: { primary: { usedPercent: 26 }, secondary: { usedPercent: 52 } },
            rateLimitResetCredits: { availableCount: 1 },
          },
        });
        break;
      case "account/rateLimitResetCredit/consume": {
        const file = process.env.FIXTURE_LOG + ".reset";
        assert.match(params.idempotencyKey, /^[a-f0-9-]+$/);
        if (!existsSync(file)) {
          writeFileSync(file, params.idempotencyKey);
          output({ id, error: { code: -1, message: "retry" } });
          break;
        }
        assert.equal(readFileSync(file, "utf8"), params.idempotencyKey);
        output({ id, result: { outcome: "reset" } });
        break;
      }
      case "feedback/upload":
        assert.deepEqual(params, {
          classification: "bug",
          includeLogs: true,
          reason: "Offline only",
          threadId: conversation,
        });
        output({ id, result: { threadId: "mock-feedback" } });
        break;
      case "account/login/start": {
        if (params.type === "apiKey") {
          if (params.apiKey !== "LOCAL_DEMO_SECRET") {
            output({ id, error: { code: -1, message: params.apiKey } });
            break;
          }
          account = { type: "apiKey" };
          output({ id, result: account });
          break;
        }
        const loginId = "login_demo";
        const done = { method: "account/login/completed", params: { loginId, success: true } };
        if (params.type === "chatgpt") {
          output(done);
          output({
            id,
            result: { type: params.type, loginId, authUrl: "https://auth.openai.com/mock" },
          });
        } else {
          assert.equal(params.type, "chatgptDeviceCode");
          output({
            id,
            result: {
              type: params.type,
              loginId,
              verificationUrl: "https://auth.openai.com/mock",
              userCode: "DEMO_CODE",
            },
          });
          setTimeout(() => output(done), 700);
        }
        break;
      }
      case "account/login/cancel":
        output({ id, result: { status: "canceled" } });
        break;
      case "account/read":
        output({ id, result: { account } });
        break;
      case "account/logout":
        account = null;
        output({ id, result: {} });
        break;
      case "thread/sample":
        assert.equal(params.expectedTurnId, "fixture-turn");
        assert.equal(params.threadId, conversation);
        assert.equal(params.effort, "low");
        appendFileSync(process.env.FIXTURE_LOG, "sample-run\n");
        setTimeout(() => output({ id, result: { text: "  다음 단계도 진행해 줘  " } }), 120);
        break;
      case "thread/resume":
      case "thread/start":
        if (method === "thread/resume" && params.threadId === "imported-codex")
          conversation = params.threadId;
        if (method === "thread/resume") assert.equal(params.threadId, conversation);
        assert.ok(["read-only", "danger-full-access"].includes(params.sandbox));
        endpoint = params.config["mcp_servers.t3-code"];
        route = params.config["mcp_servers.upstream"];
        if (!existsSync(process.env.FIXTURE_LOG)) {
          const entry = params.config["mcp_servers.fixture"];
          assert.equal(entry.env.AUTH, "keep-private-123");
          assert.deepEqual(entry.args, ["env-value"]);
          assert.deepEqual(params.config.skills.config, [
            { name: "fixture-skill", enabled: false },
          ]);
        }
        output({ id, result: { thread: { id: conversation } } });
        appendFileSync(process.env.FIXTURE_LOG, method + "\n");
        break;
      case "mcpServer/resource/read":
        assert.equal(params.server, "demo");
        output({
          id,
          result: {
            contents: [
              {
                uri: params.uri,
                mimeType: "text/html;profile=mcp-app",
                text: "<html><body>demo</body></html>",
                _meta: {
                  ui: {
                    prefersBorder: true,
                    csp: { resourceDomains: ["javascript:bad", "https://example.org"] },
                  },
                },
              },
            ],
          },
        });
        break;
      case "mcpServerStatus/list":
        assert.equal(params.serverName, "demo");
        output({
          id,
          result: {
            data: [
              {
                name: "demo",
                tools: {
                  update: { name: "update", title: "Update", annotations: { readOnlyHint: true } },
                  private: { name: "private", _meta: { ui: { visibility: ["model"] } } },
                },
              },
            ],
          },
        });
        break;
      case "mcpServer/tool/call":
        assert.equal(params.server, "demo");
        assert.equal(params.tool, "update");
        output({
          id,
          result: {
            content: [{ type: "text", text: "done" }],
            structuredContent: params.arguments,
          },
        });
        break;
      case "turn/start": {
        assert.equal(params.threadId, conversation);
        const prompt = params.input[0].text;
        if (prompt === "mcp-link-card" || prompt.startsWith("The user declined the link.")) {
          assert.equal(params.approvalPolicy.granular.sandbox_approval, false);
          assert.equal(params.sandboxPolicy.type, "dangerFullAccess");
        } else {
          assert.equal(params.approvalPolicy, "untrusted");
          assert.equal(params.sandboxPolicy.type, "readOnly");
        }
        appendFileSync(process.env.FIXTURE_LOG, "turn:" + prompt + "\n");
        output({ id, result: { turn: { id: "fixture-turn", status: "inProgress" } } });
        if (prompt === "continue-import") assert.equal(conversation, "imported-codex");
        if (prompt === "app-ui") {
          output({
            method: "item/completed",
            params: {
              threadId: conversation,
              item: {
                id: "mcp-app",
                type: "mcpToolCall",
                server: "demo",
                tool: "display",
                mcpAppUi: { resourceUri: "ui://demo/display" },
                arguments: { title: "Example" },
                result: { content: [{ type: "text", text: "Example output" }] },
                status: "completed",
              },
            },
          });
        }
        if (prompt.startsWith("follow-app")) assert.ok(prompt.includes("Selected item"));
        if (prompt === "native-agents") {
          for (const status of ["running", "completed"]) {
            output({
              method: "item/completed",
              params: {
                threadId: conversation,
                item: {
                  type: "collabAgentToolCall",
                  id: "call-" + status,
                  tool: status === "running" ? "spawnAgent" : "wait",
                  prompt: "Check file",
                  receiverThreadIds: ["worker"],
                  status: "completed",
                  agentsStates: {
                    worker: { status, message: status === "completed" ? "Inspected file" : null },
                  },
                },
              },
            });
          }
        }
        if (prompt.startsWith("mcp-")) {
          try {
            await (await import("./agent-tools.mjs")).agentTools(endpoint, prompt);
          } catch (error) {
            if (process.env.FIXTURE_LOG)
              appendFileSync(
                process.env.FIXTURE_LOG,
                "Tool fixture failure: " + error.stack + "\n",
              );
            throw error;
          }
        }
        if (prompt === "test-gateway") await gateway();
        if (
          prompt === "test-gateway" ||
          prompt === "mcp-stop" ||
          prompt.endsWith("\npause child") ||
          prompt === "approval" ||
          prompt === "interrupt" ||
          prompt === "crash"
        ) {
          output({
            id: 20,
            method: "item/commandExecution/requestApproval",
            params: { command: "write sample", availableDecisions: ["accept", "decline"] },
          });
        } else answer();
        break;
      }
      default:
        assert.equal(id, 20);
        if (checkRoute) assert.equal((await checkRoute()).status, 403);
        assert.equal(frame.result.decision, "accept");
        writeFileSync("approved.txt", "승인\n");
        answer();
    }
  } else if (frame.type === "user") {
    assert.ok(process.argv.includes("--permission-prompt-tool"));
    assert.ok(!process.argv.join(" ").includes("keep-private-123"));
    const config = JSON.parse(
      readFileSync(process.argv[process.argv.indexOf("--mcp-config") + 1], "utf8"),
    );
    if (frame.message.content[0].text === "suggest-claude") {
      output({ type: "system", subtype: "init", session_id: "claude-suggestion" });
      output({ type: "result", is_error: false, subtype: "success", result: "Done." });
      setTimeout(
        () =>
          output({
            type: "prompt_suggestion",
            suggestion: "  테스트도 실행해 줘  ",
            session_id: "claude-suggestion",
          }),
        120,
      );
      continue;
    }
    if (frame.message.content[0].text === "claude-workflow") {
      output({ type: "system", subtype: "init", session_id: "workflow-session" });
      output({
        type: "system",
        subtype: "task_started",
        task_id: "wf",
        run_id: "run-1",
        task_type: "local_workflow",
        workflow_name: "Checks",
        script_path: process.env.CLAUDE_CONFIG_DIR + "/projects/check.js",
        description: "Watch",
        prompt: "Test project",
      });
      output({
        type: "assistant",
        parent_tool_use_id: "wf",
        message: { content: [{ type: "text", text: "Internal" }] },
      });
      output({
        type: "system",
        subtype: "task_progress",
        task_id: "wf",
        description: "Checked",
        usage: { total_tokens: 3, tool_uses: 2, duration_ms: 11 },
      });
      output({ type: "result", is_error: false, subtype: "success", result: "Parent" });
      continue;
    }
    assert.equal(config.mcpServers.fixture.env.AUTH, "keep-private-123");
    assert.equal(process.argv[process.argv.indexOf("--permission-mode") + 1], "default");
    output({ type: "system", subtype: "init", session_id: "claude-session" });
    output({
      type: "control_request",
      request_id: "req1",
      request: { subtype: "can_use_tool", tool_name: "Bash", input: { command: "echo test" } },
    });
  } else if (frame.type === "control_request") {
    if (frame.request.promptSuggestions === true)
      appendFileSync(process.env.FIXTURE_LOG, "claude-suggest\n");
    if (frame.request.subtype === "initialize" || frame.request.subtype === "get_usage") {
      const reading = frame.request.subtype === "get_usage";
      if (reading) assert.equal(frame.request.skip_behaviors, true);
      const response = reading
        ? { rate_limits_available: true, rate_limits: { five_hour: { utilization: 40 } } }
        : { models: [{ value: "fixture-claude" }] };
      output({
        type: "control_response",
        response: { subtype: "success", request_id: frame.request_id, response },
      });
      continue;
    }
    assert.deepEqual(frame.request, { subtype: "stop_task", task_id: "wf" });
    output({
      type: "control_response",
      response: { subtype: "success", request_id: frame.request_id },
    });
    output({
      type: "system",
      subtype: "task_notification",
      task_id: "wf",
      status: "stopped",
      summary: "Stopped",
    });
  } else {
    assert.equal(frame.type, "control_response");
    assert.equal(frame.response.response.behavior, "deny");
    output({
      type: "stream_event",
      event: { type: "content_block_delta", delta: { type: "text_delta", text: "Declined" } },
    });
    output({ type: "assistant", message: { content: [{ type: "text", text: "Declined." }] } });
    output({ type: "result", subtype: "success", is_error: false, result: "Declined." });
  }
}
