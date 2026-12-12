#!/usr/bin/env node
// Protocol-only fixture. It neither opens a tunnel nor contacts the internet.
import { createServer } from "node:http";
import { once } from "node:events";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const raw = JSON.parse(readFileSync(process.env.T3_TEST_RELAY, "utf8"));
if (process.argv[2] === "--version") {
  console.log("cloudflared version " + raw.version + " (fixture)");
  process.exit(0);
}
assert.equal(process.argv[2], "tunnel");
assert.equal(process.argv.at(-1), "run");
assert.ok(process.argv.includes("--no-autoupdate"));
assert.equal(process.env.TUNNEL_TOKEN, "fake-tunnel");
assert.ok(!process.argv.includes("fake-tunnel"));
const metrics = createServer((req, res) => {
  const { origin } = JSON.parse(readFileSync(process.env.T3_TEST_RELAY, "utf8"));
  res.setHeader("Content-Type", "application/json");
  if (req.url === "/ready") return res.end(JSON.stringify({ readyConnections: 2 }));
  if (req.url === "/config")
    return res.end(
      JSON.stringify({ config: { ingress: [{ service: origin, hostname: "session.invalid" }] } }),
    );
  res.writeHead(404);
  res.end();
});
metrics.listen(0, "127.0.0.1");
await once(metrics, "listening");
console.error("Starting metrics server on 127.0.0.1:" + metrics.address().port + "/metrics");
console.error("Registered connection protocol=quic");
