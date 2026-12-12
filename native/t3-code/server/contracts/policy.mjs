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
const { ThreadEnvMode } = await load("packages/contracts/src/environment.ts");
const { UsageModelFilter } = await load("packages/contracts/src/usage.ts");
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
const manageable = listManageableSettings();
const settings = compile(ServerSettings, false);
// Effect's optional/forward-compatible wrappers describe these as {}. Policy
// values must survive an encode/decode round trip, not be silently dropped.
settings.properties.defaultThreadEnvMode = compile(ThreadEnvMode, true);
const usageFilter = compile(UsageModelFilter, true);
// The wire codec also accepts null or padded model IDs by discarding or
// trimming them. A managed setting must retain the administrator's value.
for (const key of ["include", "exclude"]) {
  const list = usageFilter.properties[key].anyOf.find((v) => v.type === "array");
  const fields = list.items.properties;
  const selector = { type: "string", pattern: "^\\S(?:[\\s\\S]*\\S)?$" };
  fields.provider = selector;
  fields.model = selector;
  usageFilter.properties[key] = list;
}
settings.properties.usageModelFilter = usageFilter;
const data = {
  policy: compile(ManagedPolicyDocument, true),
  settings,
  defaults: Object.fromEntries(manageable.filter(([, value]) => value !== undefined)),
  // JSON.stringify drops undefined entries, but they are still manageable.
  noDefault: manageable.filter(([, value]) => value === undefined).map(([name]) => name),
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
    (Object.keys(data.defaults).length + data.noDefault.length) +
    " managed settings and " +
    data.drivers.length +
    " drivers",
);
