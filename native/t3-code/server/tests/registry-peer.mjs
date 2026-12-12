// Deterministic ACP peer. No requests leave the test host.
import { createInterface } from "node:readline";
import assert from "node:assert/strict";
import { join } from "node:path";
import { existsSync, writeFileSync, rmSync } from "node:fs";

const login = join(process.env.HOME, "acp-account");
const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
if (process.argv.includes("--login")) {
  console.log("Terminal code");
  for await (const line of lines) {
    assert.equal(line, "1234");
    writeFileSync(login, "yes");
    process.exit(0);
  }
}
const hello = {
  protocolVersion: 1,
  agentInfo: { name: "fixture", version: "1.3.5" },
  agentCapabilities: {
    loadSession: true,
    sessionCapabilities: { list: {}, delete: {}, resume: {} },
    providers: {},
    auth: { logout: {} },
  },
  authMethods: [
    { id: "web", name: "Browser" },
    { id: "api", type: "env_var", name: "Secret", vars: [{ name: "FIXTURE_ACP_KEY" }] },
    { id: "pty", name: "Local", type: "terminal", args: ["--login"] },
  ],
};
const models = {
  currentModelId: "demo-model",
  availableModels: [{ modelId: "demo-model", name: "Offline" }],
};
const emit = (fields) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...fields }) + "\n");
let active;
const cursor = "a".repeat(2050);
for await (const line of lines) {
  const { id, method, params: p, result } = JSON.parse(line);
  const done = (result = {}) => emit({ id, result });
  const update = (sessionId, user, text) =>
    emit({
      method: "session/update",
      params: {
        sessionId,
        update: {
          sessionUpdate: user ? "user_message_chunk" : "agent_message_chunk",
          content: { type: "text", text },
        },
      },
    });
  if (id === "login") {
    if (result.action === "accept") {
      writeFileSync(login, "yes");
      emit({ id: active, result: {} });
    } else emit({ id: active, error: { code: -32000, message: "Cancelled" } });
    continue;
  }
  switch (method) {
    case "initialize":
      done(hello);
      break;
    case "session/new":
      if (!existsSync(login) && process.env.FIXTURE_ACP_KEY !== "offline-registry-secret")
        emit({ id, error: { code: -32000, message: "Not signed in" } });
      else done({ sessionId: "probe", models });
      break;
    case "authenticate":
      assert.equal(p.methodId, "web");
      active = id;
      emit({
        id: "login",
        method: "elicitation/create",
        params: { mode: "url", url: "https://example.invalid/login", elicitationId: "consent" },
      });
      break;
    case "logout":
      rmSync(login, { force: true });
      done();
      break;
    case "session/list":
      if (p.cursor !== undefined) {
        assert.equal(p.cursor, cursor);
        done({ sessions: [{ sessionId: "other", cwd: p.cwd, title: "Other" }] });
      } else
        done({
          sessions: [
            {
              sessionId: "acp-1",
              cwd: p.cwd,
              title: "ACP history",
              updatedAt: "2025-09-02T00:00:00Z",
            },
            { sessionId: "outside", cwd: process.env.HOME, title: "Other project" },
          ],
          nextCursor: cursor,
        });
      break;
    case "session/load":
      assert.equal(p.sessionId, "acp-1");
      update(p.sessionId, true, "Hi");
      update("outside", false, "Do not copy");
      update(p.sessionId, false, "Hello");
      update(p.sessionId, false, "!");
      done({ models });
      break;
    case "session/prompt":
      assert.equal(p.sessionId, "acp-1");
      assert.equal(process.env.FIXTURE_ACP_KEY, "offline-registry-secret");
      update(p.sessionId, false, "Resumed");
      done({ stopReason: "end_turn" });
      break;
    case "session/delete":
      assert.ok(["other", "probe"].includes(p.sessionId));
      done();
      break;
    case "providers/list":
      done({
        providers: [
          {
            providerId: "fixture",
            supported: ["openai"],
            required: false,
            current: {
              apiType: "openai",
              baseUrl: "https://example.invalid/?secret=1",
              headers: { Authorization: "hidden" },
            },
          },
        ],
      });
      break;
    case "providers/set":
      assert.equal(p.headers.Authorization, "Bearer testing");
      done();
      break;
    case "providers/disable":
      assert.equal(p.providerId, "fixture");
      done();
      break;
    default:
      emit({ id, error: { code: -32601, message: "unsupported" } });
      break;
  }
}
