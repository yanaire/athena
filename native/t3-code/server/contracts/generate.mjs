// Keep the local host aligned with the exact checkout used to build its web UI.
import { readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { strict as assert } from "node:assert";

const fork = resolve(process.env.T3_SOURCE || "../..");
const load = (file) => import(pathToFileURL(resolve(fork, file)));
const { RPC_REQUIRED_SCOPES: scopes } = await load("apps/server/src/auth/RpcAuthorization.ts");
const { DEFAULT_RESOLVED_KEYBINDINGS: bindings } = await load("packages/shared/src/keybindings.ts");
const { WsRpcGroup } = await load("packages/contracts/src/rpc.ts");
const { ORCHESTRATION_PROTOCOL_VERSION: protocol } = await load(
  "packages/contracts/src/environment.ts",
);
const { version } = JSON.parse(await readFile(resolve(fork, "apps/server/package.json"), "utf8"));
const { providers, currentModels } = JSON.parse(
  await readFile(resolve(fork, "apps/server/src/provider/model-manifest.json"), "utf8"),
);
const models = Object.fromEntries(
  ["codex", "claudeAgent", "antigravity"].map((driver) => [
    driver,
    currentModels[driver].map((slug) => ({
      slug,
      name: providers[driver].models.find((model) => model.slug === slug)?.name ?? slug,
      isCustom: false,
      capabilities: null,
    })),
  ]),
);
assert.equal(protocol, 2, "Review the Rust transport before changing the protocol");
assert.deepEqual(Object.keys(scopes).sort(), Array.from(WsRpcGroup.requests.keys()).sort());

const dir = new URL("./", import.meta.url);
for (const [name, contents] of Object.entries({
  "wire.json": JSON.stringify({ protocol, version, scopes, models }, null, 2),
  "keybindings.json": "[\n  " + bindings.map((b) => JSON.stringify(b)).join(",\n  ") + "\n]",
})) {
  const file = new URL(name, dir);
  if (process.argv.includes("--check")) {
    assert.equal(await readFile(file, "utf8"), contents + "\n", "Outdated " + name);
  } else {
    await writeFile(file, contents + "\n");
  }
}
console.log(
  "Verified T3 protocol %d, %d RPC scopes, %d shortcuts",
  protocol,
  WsRpcGroup.requests.size,
  bindings.length,
);
