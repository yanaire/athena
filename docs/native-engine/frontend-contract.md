# Desktop and native host contract

The default Tauri application opens the existing Node/Pi host. Setting `ATHENA_DESKTOP_ENGINE=native` when launching the desktop executable opens Antigravity's shared shell with the M1 Tauri bridge.

## Native desktop bridge

The local `native.html` entry uses the same shell, composer, transcript, and Team inspector as Antigravity. Regenerate its checked-in assets with `python3 athena-backend-handoff/athena-codex-ui/build.py --native` and verify them with `--check-native`. The webview uses only bundled assets and Tauri IPC.

The bridge lists installed Ollama models and persists project, conversation, and project model selections. It accepts a scoped prompt, returns the admitted run ID, and streams `{projectId,event}` on `athena-native-event` to the native window. The UI subscribes before bootstrap, repairs sequence gaps with bounded `native_replay` pages, and reconciles active runs if a terminal callback is missed. It restores the selected conversation from the journal when reopened. Cancellation binds the project, session, and run IDs.

The host advertises descriptive statistics and the selected model's tool support separately. The inspector displays a tool result when its completion receipt matches the original run, round, and call ID. Results lists saved editions for the selected project in bounded pages. Read and Save verify the requested project, name, version, and SHA-256 against the stored bytes. Read previews up to 64 KiB of UTF-8 text and shows verified metadata for binary editions. Save uses the system dialog and writes a new file.

When the host advertises `bot_registry` and `bot_direct`, the Team inspector lists saved profiles for the selected project. A profile has its own local model, role, instructions, and enabled state. Selecting a saved profile puts the composer in direct mode for the current conversation. The send binds the profile ID and revision so a stale profile selection cannot route work to a different bot. Return to Chief to resume ordinary conversation. Direct runs use the same scoped cancellation and journal replay as Chief runs.

With `mention_routing`, the composer can attach one bot chip from the current project's enabled profiles. The picker pins the project, bot ID, and profile revision. Text typed into the prompt is passed as text. A chip whose profile changed must be removed or selected again before sending.

Results reads registered experiment plans, published verification, and PaperOrchestra writing receipts from their verified project editions. Verification shows the recorded reproduction and hypothesis decisions separately. Writing shows the recorded outcome, including rejection or incomplete stages, and identifies published stage editions. With `researchBoard`, open **Research board** beside a published plan to read the live projection of its registered attempts and recorded knowledge decisions. The desktop requests the selected plan's project, version and SHA-256.

With `paperDiscovery`, open **Paper discovery** in the sidebar, select Crossref, PubMed, or Europe PMC, and submit a query for the current project. Athena displays the returned metadata and links to the exact published search edition in Results, where you can read or save it.

With `system_web_links` on macOS or Windows, **Browser** opens a typed public DOI, PubMed, PMC, or arXiv reference. From a verified discovery edition in **Results**, choose **Browse references** to read the saved citation metadata, save the edition, or open one reference. The host resolves saved references within the selected project using the edition name, version, and SHA-256. Each navigation requires confirmation of the canonical HTTPS address. The system browser opens the site and handles article reading or download. Athena keeps the saved metadata in its local research workspace.

With `citationVerification`, choose **Check DOI metadata with Crossref** on a saved reference. Athena sends the DOI to Crossref and compares title, year, and ordered author names. **Open citation report** opens the exact saved `citation-verification.json` edition in Results. The report distinguishes a match, a partial match, differences, and a DOI absent from Crossref. Its scope is bibliographic metadata.

With `reminderManagement`, Reminders lists repeating schedules for the selected project and lets the user schedule or stop them. The native scheduler records reminders while Athena is open.

With `measurementScheduling`, **Measurement schedules** opens from an experiment plan edition in Results or its Research Board. The dialog shows the frozen observations and units before approval, then lists schedules and pages their committed receipts. The host checks the selected project and exact plan digest for each operation. Athena records due results while open and processes overdue occurrences when it reopens. [Scheduler behavior](reminders.md)

With `team_mode`, choose Team mode in the execution selector and select one to four enabled project bots. The project model must support tools. A member can use the project model or explicitly bind the same model. The desktop sends stable profile IDs and expected revisions with the scoped prompt. Chief can delegate one wave with at most two concurrent members. The Team inspector shows the recorded child outputs and failures attached to that wave. A delegated member without a matching result receipt remains unreported. A new or reopened conversation starts in Single Agent mode.

## Current desktop interface

`src-tauri/src/{main,sidecar}.rs` starts the packaged host, exchanges the desktop bootstrap token and opens its loopback origin. The current web bridge is `athena-backend-handoff/athena-codex-ui/integrations/athena-host.js`; method and snapshot types live in `task-manager.d.ts` in the same directory. Preserve desktop token, origin and request-body validation in any replacement.

| Operation | Wire contract |
| --- | --- |
| Bootstrap | `GET /api/bootstrap` returns snapshot, execution, cursor, connection, capabilities, piCapabilities and inputContract. |
| RPC | `POST /api/rpc` accepts JSON `{method,args}`, returning `{result}` or a bounded error with optional code. Keep existing project/session IDs, model profiles, cancellation and approval semantics. |
| Event subscription | `GET /api/events` provides SSE frames with `id: epoch:sequence`. Subscribe with Last-Event-ID or epoch/after. On reset or expired cursor re-fetch bootstrap and hydrate history. Legacy replay is bounded to 512 frames or 4 MiB and one host lifetime. |
| Artifact read | `GET /api/artifacts/{id}/{id}` resolves a scoped handle in the host and streams verified bytes. A file mentioned in model text has no download handle until publication. |

## Native v1 surface

The executable is `athena-native` in package `athena-cli`. `models` returns the provider's installed local model names. `capabilities --model MODEL` reports the intersection of adapter and model support. `run --db FILE --session ID --model MODEL` reads a UTF-8 prompt on stdin or from `--prompt`, emits NDJSON on stdout and supplies a fresh run UUID. `--no-tools` selects text-only operation. `replay --db FILE --session ID --after N` reads committed events after the exclusive cursor. A normal completion exits zero. Runtime failures exit nonzero with a sanitized JSON error on stderr; any admitted run persists its terminal disposition where the database is writable. Command-line usage errors come from the argument parser.

Each event has `version` (1), `session_id`, `bot_id`, `run_id`, `task_id`, `seq`, `kind` and `payload`. For the M1 single-agent run, `bot_id` is `chief` and `task_id` equals the run ID. Durable bot deliveries use their recorded profile and delivery IDs in the same envelope. The M1 desktop can replay these entries without enabling bot dispatch. The per-session sequence starts at 1 and survives process restarts. The database is the scope of these identities. The desktop host authorizes the project/session association before serving events. Users who choose a session ID in the CLI also choose its conversation history.

| Kind | Payload and consumer behavior |
| --- | --- |
| `run.started` | `message` is the committed user message object with `role: "user"` and text `content`. Start the recorded actor's task. |
| `skill.loaded` | Project-scoped selection receipt with the run and task identity, package pin, body hash, role, and capability gaps. The project Skills panel retrieves the recorded receipt. |
| `model.requested` | `provider`, `model`, one-based `round`. Record the attempted provider request. |
| `model.text_delta` | `round`, `text`. Append once to the draft for that run and round. Partial text remains attributable on failure. |
| `tool.started`, `tool.completed` | `round`, `id`, `name`, and `result` on completion. Identify a call by run, round and ID. A tool start can be followed by run failure. |
| `tool.failed` | `round`, `id`, `name`, `code` when an admitted call fails argument validation. The enclosing run also gets a terminal event. |
| `model.turn_completed` | `round`, `tool_calls` count, `usage` with optional input/output counts. The call and result messages for this tool-producing turn have committed. |
| `run.completed` | Final assistant message committed, `round`, last-turn `usage`, `tool_calls` zero. Aggregate usage across successful turns only when counters exist. Missing usage and price stay unknown. |
| `run.failed`, `run.cancelled` | `code` identifies the failure or cancellation. Preserve the existing partial trace. |
| `run.interrupted` | `reason` records writer loss detected at the next admission. No inference or tool action is replayed automatically. |

Deduplicate by database identity, session and sequence. Apply contiguous events in order, ignore already applied events, and repair a gap with replay from the last applied sequence. After reopening the host, replay first and then join the live feed with the same cursor discipline. Each CLI replay fixes the high-water mark at startup, pages through that prefix and exits. A slow or disconnected stdout reader may receive an output error; reconnect using the last observed cursor. A consumer that loses a callback must repair from SQLite. Live run callbacks cover the selected run; recovery can also append events to the previous run. The desktop's epoch cursor addresses a different, workspace-wide feed and cannot be converted to a native sequence. An opt-in future bridge can bootstrap a durable native high-water mark, subscribe, then replay any gap into the existing SSE wrapper.

The CLI's `schema` command derives JSON Schema from the Rust event envelope. The kind-specific payloads above form the v1 contract; the envelope schema alone does not validate their contents. A generated TypeScript discriminated union and a verifier against the downstream UI fixtures belong in the first native bridge PR. Keep unknown version/kind handling explicit in consumers.

## Research Inspector bindings

| Tab | M1 data available to a bridge | Dependency for more data |
| --- | --- | --- |
| Team | The Chief's messages, run lifecycle and tool receipts | M3 bot identities, scoped participation, delegation and approvals |
| Flow | Actual rounds for the single task and their tool events | M3 DAG nodes/edges, M4 trials, review identity and decision |
| Results | No published artifact in the numeric tool case. Its structured result is a tool receipt. | M4/M5 verified edition, MIME type, digest, producer and scoped artifact handle |
| Tools | Active Ollama model capability result and the single allowed numeric tool when enabled | M2 verified per-project MCP/plugin/skill/Code Mode grants and M6 OS permissions |

Show partial input, missing review, provider errors and unavailable features explicitly. Results require actual output bytes and a successful publication receipt. Development fixtures belong to controlled tests and must never populate production inspector state.

### Phase 2 handoff from PR #39

Inspected head `cc257cb138ffbd6e23b36ca187fe1345c4186dc7`, targeting PR #37 at `0f44e6a`. The open PR changes the UI and adds a Markdown handoff. Its `HostEvent` declaration still accepts `snapshot`, `connection` and `pi`, plus `reset` in the sequenced wrapper. `HostRpcRequest` and the runtime do not yet implement the proposed bot RPCs or `bot_message`. Hosted composer selections return an empty metadata array. Choosing a bot inserts its display name in the prompt. Direct focus, browser-local bot presets and the `single | team | autonomous` selector currently affect UI state. [PR #39 handoff](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/docs/phase2-research-team-backend-contract.md) · [Wire declarations](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/athena-backend-handoff/athena-codex-ui/integrations/host-wire.d.ts)

| Inspector surface | Native v1 projection for an opt-in host |
| --- | --- |
| Team/chat | Map the committed user prompt to `speakerBotId: null` and assistant text to `speakerBotId: "chief"`. Group ordered deltas by session, run and round. Only single-agent execution is available. Other bot cards, role names and task-title matches cannot establish who actually ran. Registry CRUD, targeted direct sessions, explicit mention dispatch, steering, approvals, per-bot memory and schedules need host capabilities. |
| Flow | One root task per native run. Project `run.started` as `running`, `run.completed` as desktop `succeeded` (proposed bot status `completed`), and preserve failure/cancellation. Display interrupted work explicitly. A blocked task alone cannot prove a pending approval. Rounds and tool calls are timeline entries. Delegation edges, peer handoffs and independent reviews need distinct receipts. |
| Results / Tools | `tool.completed` can show the structured statistics result. Only a separately published, authorized artifact can populate `artifactRefs[{id,version,name}]`. Bind tool availability to the run grant and the selected model. The Phase 2 MCP, Plugins, Skills and browser labels describe the legacy host. Native M1 provides no grants for those or for Files, Device, Computer Use or Code Mode. |

A bridge must bind a native database/session to an authorized desktop `projectId` before supplying the required `Scope`. `run_id` maps to `runId` and `task_id` to `taskId`. Keep them as machine identifiers. A tool call is scoped by run and round. Proposed `BotMessageEvent` requires its own stable `messageId`, targets, handoff kind, public summary and timestamp. V1 has no peer-dispatch receipt or event timestamp. Never synthesize a handoff from a text delta, tool call or user-typed mention. Only project approved public text and scoped references into chat. Keep credentials, hidden reasoning, raw tool JSON and internal identifiers out of display summaries.

Resolve aliases at the bridge before enabling any of these controls. The declared worker role type is `WorkerRoleKey`. Phase 2 adds proposed coordinator/custom bot roles. The desktop capability token is `decide_approval`, the UI tests `decideApproval`, and the existing optional method accepts `approved | rejected`. The proposal uses `allow_once | reject` as decisions and `approved | rejected` as receipt statuses. Proposed `steerRun` uses `steer | follow_up`, while the Pi prompt's `streamingBehavior` uses `steer | followUp`. Native M1 has neither queue. Preserve this distinction until the host persists requests and acknowledges delivery. [Task manager declarations](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/athena-backend-handoff/athena-codex-ui/integrations/task-manager.d.ts) · [Pi bridge declarations](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/athena-backend-handoff/athena-codex-ui/integrations/pi-bridge-contracts.d.ts)

## Typed desktop wire contract

The native Tauri host serializes the Core definitions for the handshake, live project envelopes, admitted run IDs and replay pages. The generated declarations preserve the wire's casing and explicit null fields. Event-specific payloads require the projector's runtime validation. The Rust contract test compares the committed schema to the current serialization types. Browser CI checks that the declarations agree with that schema. [JSON Schema](desktop-v1.schema.json) · [TypeScript](../../athena-backend-handoff/athena-codex-ui/integrations/native-desktop.d.ts)

Regenerate after changing a wire type.

```sh
cargo run --locked -q -p athena-core --example desktop_schema > docs/native-engine/desktop-v1.schema.json
node scripts/native-desktop-types.mjs
```
