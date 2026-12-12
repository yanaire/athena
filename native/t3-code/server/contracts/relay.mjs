// The binary allowlist belongs to the fork release. The Rust host has no
// runtime dependency on the TypeScript workspace.
import { readFile, writeFile } from "node:fs/promises";
import { strict as assert } from "node:assert";
import { resolve } from "node:path";
const base = resolve(process.env.T3_SOURCE || "../..");
const code = await readFile(resolve(base, "packages/shared/src/relayClient.ts"), "utf8");
const [, version] = code.match(/CLOUDFLARED_VERSION = "([0-9.]+)"/);
const [, minimum] = code.match(/CLOUDFLARED_MIN_VERSION = "([0-9.]+)"/);
const targets = {};
for (const [, target, url, sha256, archive] of code.matchAll(
  /"([a-z0-9]+-(?:arm64|x64))":\s*\{\s*url:\s*"([^"]+)",\s*sha256:\s*"([a-f0-9]{64})",\s*archive:\s*"(tgz|binary)"/g,
)) {
  assert.ok(
    url.startsWith(
      "https://github.com/cloudflare/cloudflared/releases/download/" + version + "/cloudflared-",
    ),
  );
  targets[target] = { url, sha256, archive };
}
assert.equal(Object.keys(targets).length, 6);
const file = new URL("./relay.json", import.meta.url);
const out = JSON.stringify({ version, minimum, targets }, null, 2) + "\n";
if (process.argv.includes("--check")) assert.equal(await readFile(file, "utf8"), out);
else await writeFile(file, out);
