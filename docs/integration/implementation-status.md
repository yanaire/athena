# Native desktop integration

Athena 0.0.1 opens its shared research workspace with the legacy engine by default. To exercise the isolated Rust desktop, quit the app, set `ATHENA_DESKTOP_ENGINE=native` and launch its executable. Pick a project, a conversation and an installed model. New native projects have a Chief and four persistent specialist profiles. A chat request can use a selected bot alone or let the lead delegate. The model's tool choice determines whether workers actually run.

## Source branches

| Source | Revision | Integration |
| --- | --- | --- |
| main | `de1b59050d3a8501672412e8e049f131a0d9e04e` | Release base, existing Pi workflows and data path |
| [Antigravity #42](https://github.com/yanaire/athena/pull/42) | `5631c019c5d4af9faa3e4d5faf1f2f446be666f9` | Research Inspector, theme, responsive layout, palette and manuscript surfaces |
| [Rust #43](https://github.com/yanaire/athena/pull/43) | `65e7e30037e0e888f3868f49f8c5530b70f530ff` | Tauri IPC, event journal, provider and research crates, private store and existing host tests |
| Common parent | `0d5aaa1ea40571aa863ad96070b4e737939bee6c` | Native UI readiness (#41), includes the #37–41 dependency chain |

The integration starts with #43 and merges #42 with both parents. In `build.py` the native bundle and preview share the editable shell and design styles. The native entry loads the real Rust bridge. In `engine-adapter.js` the renderer validates event identities, filters private streaming text, hydrates replay gaps and projects team handoffs. In `research-team.js` registry profiles and host capabilities determine which controls are available. The generated HTML, CSS and JavaScript follow those source edits. The #28–30 desktop-control and FreeCAD branches and #31 Code Mode branch were inspected separately. The fixed FreeCAD helper is taken from the reviewed API branch. General input injection and executable plugins retain their own acceptance gates.

## Research and permissions

Users start in the main conversation. Team and Flow show admitted runs and their actual receipts. Results opens an exact edition with its project, name, version and digest. The project can contain a research plan, EMG measurements and figures, knowledge records, literature search results and several revisions of a manuscript. Selecting another artifact is an explicit action. Tools exposes the installed host's available operations. The underlying research and paper implementations, provenance and upstream revisions are documented in [research workflows](../native-engine/research-workflows.md) and [third-party notices](../../THIRD_PARTY_NOTICES.md).

The operator stages a condition-labelled EMG CSV through the native file picker, labels its provenance, registers the experimental target and approves a proposed mission. Independent numeric checks, a model-authored paper review, citation metadata comparison and compiler success each have distinct outcomes. The PDF viewer reads the SHA-256-pinned edition from SQLite and renders its pages locally. An explicit engineering operation runs a fixed ngspice measurement or creates a parametric FreeCAD part and reopens both the document and its STEP export. Each external process requires host confirmation. Generated publications stay scoped to the selected project.

## Parity and cutover

| Area | Current boundary |
| --- | --- |
| Providers | Local Ollama has live inference evidence. The native catalog baseline has 43 legacy provider IDs and 1,698 static entries. A trusted startup configuration selects one of 14 adapters or adapter aliases for desktop chat. Model selections are bound to the provider endpoint. Local-only limits disallow metered API calls. Hosted protocol fixtures and authenticated account acceptance are tracked separately in the [provider matrix](../native-engine/provider-matrix.md). |
| Tool execution | The desktop can run a reviewed Python script or QuickJS Code Mode body over a single pinned CSV in the bundled WASI runtime. It publishes source, output and grant provenance. Scoped MCP and pinned declarative skills also have native implementations. Arbitrary external extensions, general Jupyter and application-wide desktop control still require implementation and host acceptance. |
| Browser | The desktop opens approved public references and can acquire a bounded PDF from a recognized public literature host after confirmation. It publishes the file and acquisition record together. Unattended DOM navigation, general harvesting and cross-app user takeover remain outstanding. |
| Memory and scheduling | Research Books, searchable project and bot notes, pinned sources, reminders and recurring numeric measurements are durable. The native scheduler works while Athena runs. General autonomous scheduling and a background service are outstanding. |
| Data migration | WAL-aware backup, read-only Pi archives, selected complete text branches, recovery and guarded undo have separate coverage. Whole-project migration of private credentials, MCP grants, plugins, assets and all branched histories remains open. [Migration instructions](../native-engine/migration-plan.md) |
| Distribution | A dual-engine package is eligible for candidate testing. Changing the default and removing the legacy sidecar depend on supported-OS acceptance, real accounts, release signing and recovery evidence. |

See the [acceptance report](acceptance-report.md) for measurements, test scope, artifacts and the release decision.

## Upstream review regression coverage

| Review | Verification on the integration branch |
| --- | --- |
| #42 knowledge and manuscript status | The knowledge view reads the store’s sources. The manuscript stage requires actual completed evidence. |
| #42 focus and editing | The palette and Settings coordinate keyboard focus, scheduler drafts survive updates and closing the expanded manuscript restores the conversation. |
| #43 nested Markdown | Blockquotes have a recursion limit and escaped overflow. The same renderer handles streamed and restored text. |
| #43 SQLite backup | The original records schema is accepted with or without the later optional index. WAL, source immutability and unsupported schemas have regression tests. |
