# Native plugins and skills

Each native project starts with the 12 Athena research skills enabled. Core embeds the reviewed catalog and Markdown, checks the catalog digest and each skill's SHA-256, and uses the same package revision digest as Athena's legacy host. New custom packages are project-local and start disabled. A version identifies exact manifest bytes after canonicalization. Use a new version for content changes, then enable it separately.

```sh
athena-native extension list --db WORKSPACE --project PROJECT
athena-native extension search --db WORKSPACE --project PROJECT --role child --query 품질
athena-native extension install --db WORKSPACE --project PROJECT --manifest lab.json
athena-native extension enable --db WORKSPACE --project PROJECT --plugin lab
athena-native extension pin --db WORKSPACE --project PROJECT
athena-native extension load --db WORKSPACE --project PROJECT --role child --skill lab/sample --pin PIN
```

A manifest uses the legacy schema with inline skill bodies. Native Core accepts declarative skills and empty MCP declarations. An example package is shown below.

```json
{
  "schemaVersion": 1,
  "id": "lab",
  "name": "Lab procedures",
  "description": "Local research procedures",
  "version": "1.0.0",
  "skills": [{
    "id": "sample",
    "name": "Inspect a sample",
    "description": "Check a pinned input before drawing a conclusion",
    "version": "1.0.0",
    "body": "Record what evidence was supplied and which checks were possible.",
    "roles": ["parent", "child"],
    "requiredCapabilities": ["read_file"]
  }]
}
```

Open **Skills** in the desktop research inspector to manage packages, toggle procedures, or add a skill to the current request. The panel shows recent skill use for the selected conversation.

A project conversation accepts explicit mentions such as `$athena-data-quality` or `$lab/sample`. The desktop and `athena-native run --project PROJECT` use the parent role. Directed bots use the child role. Isolated study and writing stages keep their fixed context. The run journal records the selected skill, role, digest, project pin, and capability gaps. Changing settings affects future selections. Current and historical reads both enforce their project and role.

A CLI skill can describe the host's pinned edition-read and literature-search commands. In a conversation, only tools available to that run count. A procedure with missing capabilities is marked limited, and its instructions report those gaps. Skill loading preserves the host's tool grants.

The CLI integration tests verify the legacy revision digest, Korean catalog search, the project approval and update lifecycle across process restarts, historical pin isolation, and rejection of external execution or permission fields. A fixture provider verifies the instructions and original tool list that reach project, directed, and isolated runs.

A synthetic acceptance run exported the approved numeric method edition, installed and enabled it in a fresh native project, then loaded the exact pin in a fixture-backed CLI conversation. The native statistics tool returned a count of 3 and mean of 4 for the inputs 2, 4, and 6. [Recorded method and tool receipts](evidence/generated-method-extension.json).

The native CLI also has a separate operator-approved Streamable HTTP registry. [Register and call an MCP tool](streamable-http-mcp.md).
