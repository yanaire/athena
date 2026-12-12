import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

export async function setupTest({ session, root, Effect, stop }) {
  const hidden = "SHOULD_NEVER_PERSIST";
  await session(function* ({ client, first }) {
    const auth = (op, input) => client["provider.auth." + op](input);
    const state = (instanceId, phase) =>
      first("provider.auth.subscribe", { instanceId }, (s) => !phase || s.phase === phase);
    const c = { instanceId: "codex" };
    const a = { instanceId: "claudeAgent" };
    const {
      providers: [refreshed],
    } = yield* client["server.refreshProviders"]({ ...c, refreshModels: true });
    assert.equal(refreshed.version, "1.2.3");
    assert.equal(refreshed.usageLimits.windows[1].usedPercent, 52);
    assert.ok(refreshed.models.some((x) => x.slug === "fixture-discovered"));
    assert.ok(yield* Effect.isFailure(client["provider.consumeResetCredit"](c)));
    assert.equal((yield* client["provider.consumeResetCredit"](c)).outcome, "reset");
    const profile = (usageAccess) =>
      client["server.updateSettings"]({
        patch: {},
        providerInstanceMutation: {
          instanceId: "claudeAgent",
          operation: "upsert",
          instance: { driver: "claudeAgent", enabled: true, usageAccess },
        },
      });
    yield* profile("allowed");
    const claude = yield* client["server.refreshProviders"]({ ...a, refreshModels: true });
    assert.equal(claude.providers[0].usageLimits.windows[0].usedPercent, 40);
    yield* profile("denied");
    assert.equal(
      (yield* client["server.refreshProviders"]({ ...a, limitsOnly: true })).providers[0]
        .usageLimits.needsUsageAccess,
      true,
    );
    yield* client["server.updateSettings"]({
      patch: {},
      providerInstanceMutation: { instanceId: "claudeAgent", operation: "remove" },
    });
    console.log("OK  Provider model discovery, limits permission, credit retry");
    const local = yield* first("provider.install.subscribe", c);
    assert.equal(local.source, "local");
    assert.equal(local.canRemove, false);
    assert.ok(yield* Effect.isFailure(client["provider.install.remove"](c)));
    assert.ok(
      yield* Effect.isFailure(client["provider.install.cancel"]({ ...c, operationId: "stale" })),
    );
    assert.ok(
      yield* Effect.isFailure(
        client["server.updateProvider"]({ provider: "codex", targetVersion: "../../oops" }),
      ),
    );
    assert.deepEqual(
      (yield* state(c.instanceId)).methods.map((v) => v.id),
      ["chatgpt", "apiKey"],
    );
    const start = yield* auth("start", c);
    assert.ok(start.flowId);
    const device = yield* state("codex", "waiting");
    assert.equal(device.interaction.userCode, "DEMO_CODE");
    assert.ok(yield* Effect.isFailure(auth("start", c)));
    assert.ok(yield* Effect.isFailure(auth("cancel", { ...c, flowId: "stale" })));
    assert.equal((yield* auth("cancel", { ...c, flowId: start.flowId })).phase, "cancelled");
    yield* Effect.sleep("200 millis");
    yield* auth("start", { ...c, callbackMode: "server" });
    const early = yield* state("codex", "succeeded");
    assert.equal(early.authorizationUrl, null);
    const status = Effect.gen(function* () {
      const config = yield* client["server.getConfig"]({});
      return config.providers.find((p) => p.instanceId === "codex").auth;
    });
    assert.equal((yield* status).email, "local@example.invalid");
    for (const apiKey of [hidden, "LOCAL_DEMO_SECRET"]) {
      const { flowId } = yield* auth("start", { ...c, methodId: "apiKey" });
      const { interaction } = yield* state("codex", "waiting");
      assert.ok(interaction.fields[0].secret);
      const submit = {
        ...c,
        flowId,
        interactionId: interaction.id,
        response: { type: "credentials", values: { apiKey } },
      };
      assert.ok(yield* Effect.isFailure(auth("respond", { ...submit, interactionId: "stale" })));
      yield* auth("respond", submit);
      assert.ok(yield* Effect.isFailure(auth("respond", submit)));
      const result = yield* state("codex", apiKey === hidden ? "failed" : "succeeded");
      assert.equal(result.interaction, null);
      assert.ok(!JSON.stringify(result).includes(apiKey));
    }
    assert.equal((yield* status).type, "apiKey");
    yield* auth("logout", c);
    yield* state("codex", "succeeded");
    assert.equal((yield* status).status, "unauthenticated");
    yield* auth("start", { ...a, methodId: "claudeai" });
    const { authorizationUrl, flowId } = yield* state("claudeAgent", "waiting");
    assert.equal(authorizationUrl, "https://claude.ai/fixture");
    assert.ok(
      yield* Effect.isFailure(auth("complete", { ...a, flowId, callbackUrl: "code\ninjection" })),
    );
    yield* auth("complete", { ...a, flowId, callbackUrl: "LOCAL_CODE" });
    yield* state("claudeAgent", "succeeded");
    yield* auth("logout", a);
    yield* state("claudeAgent", "succeeded");
  });
  await stop();
  const db = await readFile(join(root, "state", "t3-code.sqlite"));
  for (const value of [
    hidden,
    "LOCAL_DEMO_SECRET",
    "LOCAL_CODE",
    "DEMO_CODE",
    "https://auth.openai.com/mock",
  ]) {
    assert.ok(!db.includes(value), "Sign-in details must not be written to SQLite");
  }
  console.log(
    "OK  Codex and Claude sign-in, cancellation, early completion, logout, credential redaction",
  );
}
