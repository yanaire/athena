// A controlled collector, a fake package registry CLI and no external traffic.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { join, dirname } from "node:path";
import { readFile, writeFile, rm } from "node:fs/promises";

export async function diagnosticTest({ session, stop, Effect, root }) {
  const records = [];
  const collector = createServer(async (req, res) => {
    let data = "";
    for await (const part of req) data += part;
    records.push({ path: req.url, data: JSON.parse(data) });
    if (req.url === "/redirect") res.writeHead(307, { location: "/reject" });
    else res.writeHead(req.url === "/reject" ? 403 : 204);
    res.end();
  });
  collector.listen(0, "127.0.0.1");
  await once(collector, "listening");
  const base = "http://127.0.0.1:" + collector.address().port;
  const cli = join(root, "npm");
  await writeFile(
    cli,
    '#!/bin/sh\n[ "$4" = t3@nightly ] || exit 2\nprintf \'%s\' \'{"version":"1.1.0-nightly.1","t3code":{"databaseMigration":202}}\'\n',
    { mode: 0o700 },
  );
  try {
    await session(function* ({ client, cookie, origin }) {
      const result = yield* client["server.getNpmRelease"]({ spec: "nightly" });
      assert.deepEqual(result, { version: "1.1.0-nightly.1", databaseMigration: 202 });
      const { prompt } = yield* client["server.prepareTriage"]({
        client: { surface: "desktop", os: "linux", appVersion: "0.2.0" },
      });
      const path = decodeURIComponent(prompt.match(/\]\((.*)\)/)[1]);
      assert.ok(path.startsWith(join(root, "state", "triage") + "/"));
      assert.ok(path.endsWith("/triage-playbook.md"));
      const context = yield* Effect.promise(() =>
        readFile(join(dirname(path), "context.json"), "utf8"),
      );
      assert.equal(JSON.parse(context).client.surface, "desktop");
      assert.ok(!context.includes(cookie));
      const check = (url) => client["server.checkOtlpEndpoint"]({ signal: "traces", url });
      assert.deepEqual(yield* check(base + "/redirect"), { _tag: "Rejected", status: 307 });
      assert.equal(records.length, 1);
      assert.deepEqual(yield* check(base + "/reject"), { _tag: "Rejected", status: 403 });
      const observability = {
        otlpTracesUrl: base + "/traces?secret=private-test-123",
        otlpMetricsUrl: base + "/metrics",
        otlpLogsUrl: base + "/logs",
      };
      const saved = yield* client["server.updateSettings"]({ patch: { observability } });
      const redacted = saved.observability.otlpTracesUrl;
      assert.ok(!redacted.includes("private-test-123"));
      assert.equal((yield* check(redacted))._tag, "Accepted");
      assert.equal(records.at(-1).path, "/traces?secret=private-test-123");
      assert.deepEqual(records.at(-1).data, { resourceSpans: [] });
      const cfg = yield* client["server.getConfig"]({});
      assert.equal(cfg.observability.otlpMetricsEnabled, true);
      assert.ok(!JSON.stringify(cfg).includes("private-test-123"));
      yield* Effect.sleep("100 millis");
      const response = yield* Effect.promise(() =>
        fetch(origin + "/api/observability/v1/traces", {
          method: "POST",
          headers: { cookie, "content-type": "application/json", origin },
          body: JSON.stringify({
            resourceSpans: [
              {
                scopeSpans: [
                  {
                    spans: [
                      { name: "private-content", startTimeUnixNano: "10", endTimeUnixNano: "500" },
                    ],
                  },
                ],
              },
            ],
          }),
        }),
      );
      assert.equal(response.status, 204);
      yield* client["server.probe"]({});
      for (let i = 0; i < 90 && !records.find((v) => v.path === "/metrics"); i++)
        yield* Effect.sleep("100 millis");
      assert.ok(records.some((v) => v.data.resourceMetrics?.length));
      assert.ok(records.some((v) => v.data.resourceLogs?.length));
      const spans = records
        .flatMap((v) => v.data.resourceSpans ?? [])
        .flatMap((r) => r.scopeSpans)
        .flatMap((s) => s.spans);
      assert.ok(spans.some((v) => v.name === "browser.span"));
      assert.ok(spans.some((v) => v.name === "server.probe"));
      assert.ok(!JSON.stringify(records.map((r) => r.data)).includes("private-"));
      yield* client["server.updateSettings"]({
        patch: { observability: { otlpTracesUrl: "", otlpMetricsUrl: "", otlpLogsUrl: "" } },
      });
      console.log("OK  Triage, npm metadata, redacted endpoints, redirect denial and OTLP signals");
    });
  } finally {
    collector.close();
    collector.closeAllConnections();
    await rm(cli, { force: true });
    await stop();
  }
}
