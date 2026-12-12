// Maintenance only. The Rust executables embed the fork's tool descriptions
// and schemas. No JS build or network lookup is needed at application startup.
import { createRequire } from "node:module";
import { readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { strict as assert } from "node:assert";
const source = resolve(process.env.T3_SOURCE || "../..", "apps/server");
const require = createRequire(resolve(source, "package.json"));
const load = (file) => import(pathToFileURL(resolve(source, "src/mcp", file)));
const { advertisedJsonSchema } = await load("advertisedJsonSchema.ts");
const { Tool } = await import(pathToFileURL(require.resolve("effect/ai")));
const Context = await import(pathToFileURL(require.resolve("effect/Context")));
const groups =
  "Attachment Device Environment Feedback Html Issues Message Orchestrator Preview PreviewControls Project PullRequests Theme Thread ToolSearch Workflow Worktree".split(
    " ",
  );
const out = [];
for (const group of groups) {
  const file = group[0].toLowerCase() + group.slice(1);
  const mod = await load("toolkits/" + file + "/tools.ts");
  for (const tool of Object.values(mod[group + "Toolkit"].tools)) {
    const title = Context.getOption(tool.annotations, Tool.Title);
    const annotations = {
      title: title.value,
      readOnlyHint: Context.get(tool.annotations, Tool.Readonly),
      destructiveHint: Context.get(tool.annotations, Tool.Destructive),
      idempotentHint: Context.get(tool.annotations, Tool.Idempotent),
    };
    const item = {
      name: tool.name,
      description: Tool.getDescription(tool),
      inputSchema: advertisedJsonSchema(tool),
      annotations,
    };
    assert.ok(!out.some((v) => v.name === tool.name));
    out.push(item);
  }
}
const file = new URL("tools.json", import.meta.url);
const text = "[\n" + out.map((v) => "  " + JSON.stringify(v)).join(",\n") + "\n]\n";
if (process.argv.includes("--check"))
  assert.equal(await readFile(file, "utf8"), text, "Refresh tool catalog");
else await writeFile(file, text);
console.log("Checked " + out.length + " MCP tool declarations");
