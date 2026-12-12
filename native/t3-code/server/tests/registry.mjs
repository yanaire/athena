import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

export async function registryTest({ session, root, Effect, dispatch, stop }) {
  const instanceId = "offline_acp";
  const scope = { instanceId };
  const marker = "offline-registry-secret";
  const peer = fileURLToPath(new URL("./registry-peer.mjs", import.meta.url));
  let threadId;
  await session(function* ({ client, first, projectId }) {
    const instance = {
      driver: "acpRegistry",
      enabled: true,
      displayName: "Test ACP",
      config: {
        source: "local",
        commandPath: process.execPath,
        commandArgs: [peer],
      },
    };
    yield* client["server.updateSettings"]({
      patch: {},
      providerInstanceMutation: { instanceId, operation: "create", instance },
    });
    const state = (phase, predicate = () => true) =>
      first("provider.auth.subscribe", scope, (v) => (!phase || v.phase === phase) && predicate(v));
    const start = (methodId) => client["provider.auth.start"]({ ...scope, methodId });
    const respond = ({ flowId, interaction }, response) =>
      client["provider.auth.respond"]({
        ...scope,
        flowId,
        interactionId: interaction.id,
        response,
      });
    const logout = () => client["server.logoutAcpRegistry"](scope);
    const accept = (elicitationId) =>
      client["server.acceptAcpRegistryUrlAuth"]({ ...scope, elicitationId });
    assert.deepEqual(
      (yield* state()).methods.map((v) => v.id),
      ["web", "api", "pty"],
    );
    assert.equal(
      (yield* client["server.refreshProviders"](scope)).providers[0].auth.status,
      "unauthenticated",
    );
    yield* start("web");
    const wait = yield* state("waiting");
    assert.equal(wait.interaction.requiresConsent, true);
    assert.equal((yield* accept("stale")).accepted, false);
    assert.equal((yield* accept("consent")).accepted, true);
    yield* state("succeeded");
    assert.equal((yield* logout()).loggedOut, true);
    yield* start("pty");
    const terminal = yield* state("waiting", (v) => v.interaction.output.includes("Terminal code"));
    yield* respond(terminal, { type: "terminal", data: "1234\r", size: { cols: 100, rows: 28 } });
    yield* state("succeeded");
    yield* logout();
    yield* start("api");
    const form = yield* state("waiting");
    assert.equal(form.interaction.fields[0].secret, true);
    yield* respond(form, { type: "credentials", values: { FIXTURE_ACP_KEY: marker } });
    yield* state("succeeded");
    const refreshed = yield* client["server.refreshProviders"](scope);
    assert.ok(refreshed.providers[0].models.some((m) => m.slug === "demo-model"));
    console.log("OK  ACP sign-in through consent, terminal and encrypted credentials");
    const project = { ...scope, projectId };
    const providers = (yield* client["server.listAcpRegistryProviders"](project)).providers;
    assert.equal(providers[0].current.baseUrl, "https://example.invalid/");
    assert.ok(!JSON.stringify(providers).includes("hidden"));
    const data = {
      ...project,
      providerId: "fixture",
      apiType: "openai",
      baseUrl: "https://example.invalid/",
      headers: { Authorization: "Bearer testing" },
    };
    assert.ok(
      yield* Effect.isFailure(
        client["server.setAcpRegistryProvider"]({ ...data, baseUrl: "file:///tmp" }),
      ),
    );
    assert.ok((yield* client["server.setAcpRegistryProvider"](data)).configured);
    assert.ok(
      (yield* client["server.disableAcpRegistryProvider"]({ ...project, providerId: "fixture" }))
        .disabled,
    );
    const list = yield* client["server.listAcpRegistrySessions"](project);
    assert.equal(list.sessions.length, 1);
    assert.equal(list.nextCursor, null);
    assert.equal(list.longNextCursor.length, 2050);
    const page = yield* client["server.listAcpRegistrySessions"]({
      ...project,
      cursor: list.longNextCursor,
    });
    assert.equal(page.sessions[0].sessionId, "other");
    assert.ok(
      yield* Effect.isFailure(
        client["server.deleteAcpRegistrySession"]({ ...project, sessionId: "outside" }),
      ),
    );
    assert.ok(
      (yield* client["server.deleteAcpRegistrySession"]({ ...project, sessionId: "other" }))
        .deleted,
    );
    const session = { ...project, sessionId: "acp-1" };
    const imported = yield* client["server.importAcpRegistrySession"](session);
    assert.equal(imported.imported, true);
    threadId = imported.threadId;
    assert.equal((yield* client["server.importAcpRegistrySession"](session)).imported, false);
    assert.ok(yield* Effect.isFailure(client["server.deleteAcpRegistrySession"](session)));
    const projection = yield* client["orchestration.getThreadProjection"]({ threadId });
    assert.deepEqual(
      projection.messages.map((m) => m.text),
      ["Hi", "Hello!"],
    );
    assert.equal(
      (yield* client["server.listAcpRegistrySessions"](project)).sessions[0].importedThreadId,
      threadId,
    );
    assert.equal(
      (yield* client["server.uninstallAcpRegistryManagedBinary"]({ agentId: "offline-acp" }))
        .removed,
      false,
    );
    assert.ok(!JSON.stringify(yield* client["server.getConfig"]({})).includes(marker));
  });
  await stop();
  assert.ok(!(await readFile(join(root, "state", "t3-code.sqlite"))).includes(marker));
  await session(function* ({ client, send, wait }) {
    yield* send(threadId, dispatch("continue"));
    const after = yield* wait(threadId, (p) => p.runs[0]?.completedAt);
    assert.equal(after.runs[0].status, "completed");
    assert.deepEqual(
      after.messages.map((m) => m.text),
      ["Hi", "Hello!", "continue", "Resumed"],
    );
    yield* client["server.logoutAcpRegistry"](scope);
    yield* client["server.updateSettings"]({
      patch: {},
      providerInstanceMutation: { instanceId, operation: "remove" },
    });
    console.log("OK  ACP backend settings, scoped pagination, deletion, import and restart");
  });
  await stop();
}
