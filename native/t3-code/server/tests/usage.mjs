import { createServer } from "node:http";
import assert from "node:assert/strict";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

export async function usageTest({ session, root, Effect, stop }) {
  const redeemed = [];
  let cleared = 0;
  const marker = "offline-source-key-not-for-storage";
  const service = createServer(async (req, res) => {
    assert.equal(req.headers.authorization, "Bearer " + marker);
    const url = new URL(req.url, "http://localhost");
    const send = (data) => {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify(data));
    };
    if (url.pathname === "/quota") {
      return send({
        version: 1,
        accounts: [
          {
            id: "demo",
            label: "Local",
            windows: [{ id: "session", label: "Session", kind: "session", usedPercent: 35 }],
          },
        ],
      });
    }
    if (url.pathname === "/demo/v0/management/auth-files") {
      return send({
        files: [
          {
            id: "demo",
            provider: "codex",
            auth_index: "a1",
            email: "demo@example.invalid",
            id_token: { chatgpt_account_id: "orgA" },
          },
          { id: "unavailable", provider: "codex", auth_index: "a2", disabled: true },
        ],
      });
    }
    if (url.pathname.endsWith("/auth-files/models")) {
      assert.equal(url.searchParams.get("name"), "demo");
      return send({ models: [{ id: "demo-1" }] });
    }
    let body = "";
    for await (const chunk of req) body += chunk;
    const data = JSON.parse(body);
    assert.equal(data.auth_index, "a1");
    if (url.pathname.endsWith("/reset-quota")) {
      cleared++;
      return send({ ok: true });
    }
    assert.equal(url.pathname, "/demo/v0/management/api-call");
    assert.equal(data.header.Authorization, "Bearer $TOKEN$");
    assert.equal(data.header["Chatgpt-Account-Id"], "orgA");
    const result = (value) => send({ status_code: 200, body: JSON.stringify(value) });
    if (data.url.endsWith("/usage")) {
      return result({
        plan_type: "plus",
        rate_limit: { primary_window: { used_percent: 25, limit_window_seconds: 18000 } },
      });
    }
    if (data.url.endsWith("/rate-limit-reset-credits")) {
      return result({
        credits: [
          {
            id: "old",
            status: "available",
            expires_at: "2001-01-01T00:00:00Z",
            reset_type: "codex_rate_limits",
          },
          {
            id: "avail",
            status: "available",
            expires_at: "2099-01-01T00:00:00Z",
            reset_type: "codex_rate_limits",
          },
        ],
      });
    }
    assert.equal(data.url, "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume");
    const value = JSON.parse(data.data);
    assert.equal(value.credit_id, "avail");
    redeemed.push(value.redeem_request_id);
    return result({ code: redeemed.length === 1 ? "reset" : "already_redeemed" });
  });
  service.listen(0, "127.0.0.1");
  await once(service, "listening");
  const origin = "http://127.0.0.1:" + service.address().port;
  try {
    await session(function* ({ client }) {
      const save = (usageLimitSources) =>
        client["server.updateSettings"]({ patch: { usageLimitSources } });
      const clip = {
        kind: "cliproxy",
        url: origin + "/demo/management.html",
        enabled: true,
        managementKey: marker,
      };
      const settings = yield* save({
        clip,
        custom: { kind: "http", url: origin + "/quota", managementKey: marker, enabled: true },
      });
      assert.ok(!JSON.stringify(settings).includes(marker));
      assert.ok(
        yield* Effect.isFailure(
          save({
            clip: {
              ...clip,
              managementKey: settings.usageLimitSources.clip.managementKey,
              url: origin + "/other",
            },
          }),
        ),
      );
      yield* client["server.refreshProviders"]({ limitsOnly: true, omitProviders: true });
      const config = yield* client["server.getConfig"]({});
      assert.ok(!JSON.stringify(config).includes(marker));
      const sources = config.usageLimitSources;
      assert.equal(
        sources.find((s) => s.id === "custom").quotaAccounts[0].windows[0].usedPercent,
        35,
      );
      const { accounts } = sources.find((s) => s.id === "clip");
      assert.equal(accounts.length, 1);
      assert.equal(accounts[0].models[0], "demo-1");
      assert.equal(accounts[0].usageLimits.windows[0].usedPercent, 25);
      const creditId = accounts[0].usageLimits.resetCredits.nextCreditId;
      assert.equal(creditId, "avail");
      const consume = (accountId) =>
        client["provider.consumeResetCredit"]({ sourceId: "clip", accountId, creditId });
      assert.ok(yield* Effect.isFailure(consume("unavailable")));
      assert.equal((yield* consume("demo")).outcome, "reset");
      assert.equal((yield* consume("demo")).outcome, "alreadyRedeemed");
      assert.equal(cleared, 2);
      assert.equal(redeemed[0], redeemed[1]);
      assert.match(redeemed[0], /^[0-9a-f]{8}-[0-9a-f]{4}-5/);
      yield* save({ clip: null, custom: null });
      assert.equal((yield* client["server.getConfig"]({})).usageLimitSources.length, 0);
    });
    await stop();
    assert.ok(!(await readFile(join(root, "state", "t3-code.sqlite"))).includes(marker));
    console.log(
      "OK  HTTP quota and CLIProxy, sealed keys, stale grant filtering and idempotent reset",
    );
  } finally {
    service.closeAllConnections();
    service.close();
  }
}
