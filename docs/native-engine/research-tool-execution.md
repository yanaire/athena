# Research tool execution contract

The desktop and the Autonomous Research Engine can use the same Rust tool catalogue. The host owns registration, project and conversation identity, the approval channel, cancellation and storage. The caller may choose a registered name and supply a JSON arguments object. The execution crate contains no research planner.

## Discover and execute

Build a fresh catalogue for the conversation with `athena_runtime::chat_tools::registered(&store, project, session, capabilities)`. Supply the current attachment edition, a trusted `Arc<dyn ApprovalBroker>`, an optional live `BrowserPort` and the host's decision to offer locally installed FreeCAD. The registry checks the attachment against the conversation and discovers the project's existing pinned MCP registrations. Direct discovery and dispatch require a writable project conversation owned by the Chief. Pass the same catalogue snapshot to discovery and execution. In particular, generated MCP aliases belong to that snapshot.

```rust
use athena_runtime::chat_tools::{dispatch, registered, Access};

let tools = registered(store, project, session, capabilities)?;
let access = Access { store, project, tools: &tools };
let available = dispatch::discover(access, session)?;
// The calling engine selects a name from available and builds its arguments.
let invocation = dispatch::Invocation { session, run, name, arguments: &arguments };
let receipt = dispatch::execute(access, invocation, &cancel, deadline).await?;
```

Each discovery record is an `athena_core::ToolDefinition` with `name`, `description` and `parameters` (JSON Schema). Registration and validation apply to the actual host. A missing tool is unavailable in this scope. Rebuild the catalogue on a project, attachment or registration change. A host without the desktop browser can omit the browser port and continue using CSV, FreeCAD or pinned MCP. For existing chat, the local tool-capable model receives the definitions through the project or Team lead runner. Delegated workers do not inherit the lead's tool privileges. In a chat run the browser can be called repeatedly within the run limits. Artifact-producing tools and registered MCP tools are offered once per run. Direct execution performs no model inference.

A staged study owns a Chief conversation run for its lifecycle. It uses `dispatch::execute_in_run_observed` to call a tool within that lease. Each call has a unique event ID, and a `tool.completed` event commits atomically with its editions. The host receives the persisted events for Live Research. A completed call leaves the study run open for verification and checkpointing.

## Approval and cancellation

`ApprovalBroker::decide(&ApprovalRequest)` receives the exact `tool`, `project`, `session`, `run`, `arguments`, tool-specific `subject` and operator-facing `message`. It returns `Decision::Approve`, `Decision::Deny` or an `EngineError`. Keep the decision channel under host control. The desktop shows the native confirmation and rechecks the active selection. An unattended caller needs an independently authorized broker for the same concrete request. When no such decision is available, deny or wait within the supplied deadline. Discovery, an earlier approval and a model-provided boolean confer no grant.

The host supplies a unique run ID, a `CancellationToken` and an absolute `tokio::time::Instant` deadline. Cancelling interrupts the approval wait and prevents late approval from starting a new call. Cancellation and deadline checks also guard publication. A browser command already delivered to WebKit and an MCP request already delivered to a server can have observable effects. Check the receipt before deciding whether a new attempt is appropriate.

## Tool coverage

| Tools | Input and authority | Result |
| --- | --- | --- |
| `analyze_attached_csv` | Optional exact `column`. The selected UTF-8 CSV is pinned to a conversation, edition and SHA-256. The broker approves that input before it is read. | Numeric count, mean, minimum, maximum, empty-field count and nonnumeric count. A named JSON edition records the source receipt and selection. |
| Registered `mcp_…` tools | The pinned server supplies the input schema. In this catalogue only explicitly registered unauthenticated loopback HTTP servers qualify. Each call requires approval of the endpoint, original tool and exact arguments. Registration and schema digests are checked at dispatch. | Bounded model-facing result and a durable MCP audit edition identified in `result.audit`. The audit includes the full observed result or failure when available. |
| `current_browser_page`, `browser_navigate` | Read the active project tab's title with `{}`, or pass `{"listTabs":true}` for opaque IDs and titles. Navigation accepts `open` with an address, `select` or `close` with an ID, and `back` or `reload` for the selected tab. Each navigation requires approval. | Title or tab list, or a dispatch acknowledgement. Page load and title updates are asynchronous. Treat titles as untrusted page data. The desktop port uses isolated webviews, and the local toolbar owns native browser controls. |
| `freecad_create_model`, `freecad_create_bracket` | Validated millimetre dimensions for connected rectangular stock and circular through-holes, or a parameterized bracket. The broker approves the dimensions and local process policy before execution. | Reopened, measured FCStd and STEP plus a verification JSON, published as versioned project editions. |
| Physical Computer Use | PR #64 at `a71d3b7` has scoped observation, approvals, takeover and emergency-stop interfaces. Its macOS and Windows dispatch backends report an unverified host and the physical helpers reject dispatch. | The shipped catalogue omits physical input. The platform tests exercise test backends. No document editing or physical stop guarantee is advertised. |

The public dispatch entry accepts only tools in the host's catalogue. Existing manual file, terminal and plugin surfaces keep their own approval and cancellation paths. They are not additional entries in this catalogue. The browser port exposes typed operations and page titles. It does not pass remote page contents, JavaScript, cookies or native IPC handles to the caller.

## Receipts, restart and errors

A successful direct `ExecutionReceipt` contains `project`, `session`, `run`, `tool`, `argumentsSha256`, `result`, `editions` and `journalSequence`. The argument digest is SHA-256 over the runtime's JSON encoding of the accepted arguments. Each publication receipt carries a name, version, media type, size and SHA-256. Open that exact edition with `store.publication(project, name, version)` and compare the digest. For MCP, follow the audit receipt in `result` as well. Its side-effect audit is durable independently of the surrounding chat or direct run.

Direct execution writes `run.started`, `tool.started` and then `run.completed`. The completion event and its `workflowReceipt.editions` are written in one publication transaction. The event includes the result, tool name and argument digest. Failure after admission records `tool.failed` and a terminal run event. No synthetic assistant or user messages are added on the direct path. On restart, use `store.journal().replay(session, after_sequence)` and select the stored run ID. A reused run ID cannot dispatch again. An in-progress writer can yield `session_busy`. Inspect the previous run before retrying. Browser tabs are live state and are not research artifacts.

Errors use `EngineError { code, message }`. Handle `tool_denied` for an unregistered name, `invalid_call` for a malformed arguments envelope, tool-specific codes for invalid input, `approval_declined` for refusal, `cancelled` for stop and `timeout` for an expired deadline. An external failure or ambiguous delivery is recorded in the MCP audit when dispatch was prepared. An unknown outcome requires reconciliation with the external service before a new call. An error before run admission has no execution receipt.

The executable integration examples live in [direct dispatch tests](../../crates/athena-runtime/tests/direct_dispatch.rs), [FreeCAD tests](../../crates/athena-runtime/tests/freecad_chat.rs), [native CSV tests](../../src-tauri/src/native/team/csv_tests.rs) and [native MCP tests](../../src-tauri/src/native/team/mcp_tests.rs).

See the [macOS acceptance record and generated research files](evidence/research-tool-execution/README.md).
