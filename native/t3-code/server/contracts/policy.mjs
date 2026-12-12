// Compile the fork's schemas and static Group Policy resources once.
// The Rust host reads the embedded data without loading a JavaScript runtime.
import { readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import assert from "node:assert/strict";
const root = resolve(process.env.T3_SOURCE || "../..");
const load = (path) => import(pathToFileURL(resolve(root, path)));
const { ManagedPolicyDocument } = await load("packages/contracts/src/managedPolicy.ts");
const { ServerSettings, ProjectSettingsOverrides } = await load(
  "packages/contracts/src/settings.ts",
);
const { listManageableSettings } = await load("apps/server/src/policy/managedSettings.ts");
const { knownDriverLabels, makeManagedProviders } = await load(
  "apps/server/src/policy/managedProviders.ts",
);
const { windowsAdmx, windowsAdml } = await load("apps/server/src/policy/policyTemplates.ts");
const { WINDOWS_POLICY_VALUES, WINDOWS_POLICY_LISTS, WINDOWS_POLICY_GROUPS } = await load(
  "packages/shared/src/managedPolicyFile.ts",
);
const require = createRequire(resolve(root, "apps/server/package.json"));
const Schema = await import(pathToFileURL(require.resolve("effect/Schema")));
function compile(input, strict) {
  const { schema, definitions } = Schema.toJsonSchemaDocument(input);
  const doc = { ...schema, $defs: definitions };
  const walk = (x) => {
    if (!x || typeof x !== "object") return;
    if (strict && x.type === "object" && x.properties && x.additionalProperties === true)
      x.additionalProperties = false;
    for (const v of Object.values(x)) walk(v);
  };
  walk(doc);
  return doc;
}
const data = {
  policy: compile(ManagedPolicyDocument, true),
  settings: compile(ServerSettings, false),
  defaults: Object.fromEntries(listManageableSettings()),
  overrides: Object.keys(ProjectSettingsOverrides.fields),
  drivers: knownDriverLabels().map((v) => v.driver),
  launchFields: makeManagedProviders({}, "auto", "darwin").providers.lockedInstanceFields,
  windows: {
    values: WINDOWS_POLICY_VALUES,
    lists: WINDOWS_POLICY_LISTS,
    groups: WINDOWS_POLICY_GROUPS,
  },
};
for (const [name, contents] of Object.entries({
  "policy.json": JSON.stringify(data, null, 2) + "\n",
  "t3code.admx": windowsAdmx(),
  "t3code.adml": windowsAdml(),
})) {
  const target = new URL(name, import.meta.url);
  if (process.argv.includes("--check"))
    assert.equal(await readFile(target, "utf8"), contents, "Regenerate " + name);
  else await writeFile(target, contents);
}
console.log(
  "Verified " +
    Object.keys(data.defaults).length +
    " managed settings and " +
    data.drivers.length +
    " drivers",
);
