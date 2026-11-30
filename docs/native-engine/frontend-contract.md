# Desktop and native host contract

The default Tauri application opens the existing Node/Pi host. Setting `ATHENA_DESKTOP_ENGINE=native` when launching the desktop executable opens Antigravity's shared shell with the Rust host's Tauri bridge.

## Native desktop bridge

The local `native.html` entry uses the same shell, composer, transcript, and Team inspector as Antigravity. Regenerate its checked-in assets with `python3 athena-backend-handoff/athena-codex-ui/build.py --native` and verify them with `--check-native`. The webview uses only bundled assets and Tauri IPC.

The bridge lists models from the provider configured by the trusted launcher and persists the selected project, conversation and project model. The host binds the model selection to the provider and its endpoint. Ollama is the default provider. [Provider and capability matrix](provider-matrix.md)

The bridge accepts a scoped prompt, returns the admitted run ID, and streams `{projectId,event}` on `athena-native-event` to the native window. The UI subscribes before bootstrap, repairs sequence gaps with bounded `native_replay` pages, and reconciles active runs if a terminal callback is missed. It restores the selected conversation from the journal when reopened. Cancellation binds the project, session, and run IDs.

The host advertises descriptive statistics and the selected model's tool support separately. The inspector displays a tool result when its completion receipt matches the original run, round, and call ID. Results lists saved editions for the selected project in bounded pages. Selecting a published edition in chat opens it in Results. Read and Save check the project, name, version and SHA-256 against the store. Read previews up to 64 KiB of UTF-8 text. With `pdfPreview` or `figurePreview`, the renderer requests the selected PDF, PNG or SVG from the host, checks its byte length and SHA-256, and displays it locally. The binary preview limit is 8 MiB. PDFs have page navigation through bundled PDF.js. A late response for a previous selection is discarded. New workflow events preserve the currently selected edition. Save uses the system dialog and writes a new file. [Results implementation](../../athena-backend-handoff/athena-codex-ui/ui/native-results.js)

When the host advertises `bot_registry` and `bot_direct`, the Team inspector lists saved profiles for the selected project. New native projects have five persistent profiles. They are Chief, Paper Explorer, Data Analyst, Engineering Bot and Research Verifier. Profiles carry a role, instructions, enabled state and optional model override. Selecting a bot makes it the lead for the current conversation. The send pins its ID and revision. Project model and permission checks apply to the lead and to each proposed delegate. Direct runs use the same scoped cancellation and journal replay as Chief runs.

With `mention_routing`, the composer can attach one bot chip from the current project's enabled profiles. The picker pins the project, bot ID, and profile revision. Text typed into the prompt is passed as text. A chip whose profile changed must be removed or selected again before sending.

Results reads registered experiment plans, published verification, and PaperOrchestra writing receipts from their verified project editions. Verification shows the recorded reproduction and hypothesis decisions separately. Writing shows the recorded outcome, including rejection or incomplete stages, and identifies published stage editions. With `researchBoard`, choose **Research Plan** on an `experiment-plan.json` edition in Results to inspect its registered attempts and Research Knowledge entries. The request pins the plan's project, name, version and SHA-256. The selected edition determines which actions are available. Measured EMG results can lead to hypothesis registration, a proposal, approval and independent reproduction. When the original goal requests a draft, its verified checkpoint offers **Continue to manuscript** in chat. A follow-up draft request can also use earlier verification in the same conversation. Writing receipts drive **Manuscript Progress** and open the three-pane **Manuscript Editor**. [Research actions](../../athena-backend-handoff/athena-codex-ui/ui/native-research-actions.js)

With `paperDiscovery`, **Literature** in the Results tab searches Crossref, PubMed, Europe PMC or arXiv for the current project. **Open published edition** opens the exact saved search result. The EMG chat path can include a public Crossref query when the operator confirms the analysis.

With `system_web_links` on macOS or Windows, **Browser** opens a typed public DOI, PubMed, PMC, or arXiv reference. From a verified discovery edition in **Results**, choose **Browse references** to read the saved citation metadata, save the edition, or open one reference. The host resolves saved references within the selected project using the edition name, version, and SHA-256. Each navigation requires confirmation of the canonical HTTPS address. The system browser opens the site. A separate host capability, `publicPdfAcquisition`, offers **Save public PDF to project…** for eligible arXiv and Europe PMC records. Approval publishes the PDF and its source record together. **Open saved PDF** selects the stored edition in Results. [Public PDF acquisition](research-workflows.md#native-public-pdf-acquisition)

With `citationVerification`, choose **Check DOI metadata with Crossref** on a saved reference. Athena sends the DOI to Crossref and compares title, year, and ordered author names. **Open citation report** opens the exact saved `citation-verification.json` edition in Results. The report distinguishes a match, a partial match, differences, and a DOI absent from Crossref. Its scope is bibliographic metadata.

With `reminderManagement`, Reminders lists repeating schedules for the selected project and lets the user schedule or stop them. The native scheduler records reminders while Athena is open.

With `measurementScheduling`, **Measurement schedules** opens from an experiment plan edition in Results or its **Research Plan** view. The dialog shows the frozen observations and units before approval, then lists schedules and pages their committed receipts. The host checks the selected project and exact plan digest for each operation. Athena records due results while open and processes overdue occurrences when it reopens. [Scheduler behavior](reminders.md)

With `scopedRouting`, a new or reopened conversation initializes its delegation scope from the enabled default specialists. A project model with tool support and an available roster enable **Allow team delegation**. **This bot only** restricts the turn to its lead. An explicit bot selection or mention sets the lead in either scope. The operator can adjust the permitted members in Team. The bridge calls `native_conversation_send` with the lead, up to four delegate pins, the permission to delegate and the run limits. The host checks project and session scope, participant revisions, models and tool support. The lead can answer directly or invoke one delegation wave, with at most two workers running concurrently. Team and Flow show the returned results and actual failures. **Run limits** controls the deadline, reported token budget and permission to use a metered provider. [Bridge](../../athena-backend-handoff/athena-codex-ui/integrations/native-desktop.js) · [Scoped send](../../src-tauri/src/native/team.rs)

The earlier `team_mode` contract remains a compatibility path for a host without `scopedRouting`. Its Team operation sends one to four selected, revision-pinned members to `native_team_send`. It requires the project model to support tools and requires each explicit member model to match the project model.

## Default Node/Pi desktop wire contract

`src-tauri/src/{main,sidecar}.rs` starts the packaged host, exchanges the desktop bootstrap token and opens its loopback origin. The current web bridge is `athena-backend-handoff/athena-codex-ui/integrations/athena-host.js`; method and snapshot types live in `task-manager.d.ts` in the same directory. Preserve desktop token, origin and request-body validation in any replacement.

| Operation | Wire contract |
| --- | --- |
| Bootstrap | `GET /api/bootstrap` returns snapshot, execution, cursor, connection, capabilities, piCapabilities and inputContract. |
| RPC | `POST /api/rpc` accepts JSON `{method,args}`, returning `{result}` or a bounded error with optional code. Keep existing project/session IDs, model profiles, cancellation and approval semantics. |
| Event subscription | `GET /api/events` provides SSE frames with `id: epoch:sequence`. Subscribe with Last-Event-ID or epoch/after. On reset or expired cursor re-fetch bootstrap and hydrate history. Legacy replay is bounded to 512 frames or 4 MiB and one host lifetime. |
| Artifact read | `GET /api/artifacts/{id}/{id}` resolves a scoped handle in the host and streams verified bytes. A file mentioned in model text has no download handle until publication. |

## Native CLI and event journal

The executable is `athena-native` in package `athena-cli`. `models` lists the configured provider's model IDs. `capabilities --model MODEL` reports the intersection of adapter and model support. `run --db FILE --session ID --model MODEL` reads a UTF-8 prompt on stdin or from `--prompt`, emits NDJSON on stdout and supplies a fresh run UUID. `--no-tools` selects text-only operation. `replay --db FILE --session ID --after N` reads committed events after the exclusive cursor. A normal completion exits zero. Runtime failures exit nonzero with a sanitized JSON error on stderr. Admitted runs persist their terminal disposition when the database is writable. Command-line usage errors come from the argument parser.

Each event has `version` (1), `session_id`, `bot_id`, `run_id`, `task_id`, `seq`, `kind` and `payload`. For the M1 single-agent run, `bot_id` is `chief` and `task_id` equals the run ID. Durable bot deliveries use their recorded profile and delivery IDs in the same envelope. The original M1 desktop consumed these entries before bot dispatch was exposed. The per-session sequence starts at 1 and survives process restarts. The database is the scope of these identities. The desktop host authorizes the project/session association before serving events. Users who choose a session ID in the CLI also choose its conversation history.

| Kind | Payload and consumer behavior |
| --- | --- |
| `run.started` | `message` is the committed user message object with `role: "user"` and text `content`. Start the recorded actor's task. |
| `skill.loaded` | Project-scoped selection receipt with the run and task identity, package pin, body hash, role, and capability gaps. The project Skills panel retrieves the recorded receipt. |
| `workflow.started` | `stage` identifies the EMG analysis or manuscript workflow. `source` pins its input edition by name, version and SHA-256. The event follows admission of the parent run. |
| `workflow.task_started` | The parent journal records `operation`, `taskId`, `sessionId`, `runId`, `botId`, `botRevision` and `delegated` when a bot starts its task. The outer envelope retains the lead's session, run and task. A manuscript start can include `inputEditions` from earlier stages. Flow shows a dependency when the exact edition matches a completed stage in the same parent run. |
| `workflow.task_completed` | The task identity matches its start. `editions` lists the published results. EMG and search return verified project editions. Manuscript stages identify editions produced by their stage session and run. A completed review carries a separate `editorialStatus` of `rejected` or `human_review_required`. |
| `workflow.task_failed`, `workflow.task_cancelled` | The matched task has a terminal error code. A task still open when its parent ends displays **No terminal receipt**. |
| `model.requested` | `provider`, `model`, one-based `round`. Record the attempted provider request. |
| `model.text_delta` | `round`, `text`. Append once to the draft for that run and round. Partial text remains attributable on failure. |
| `tool.started`, `tool.completed` | `round`, `id`, `name`, and `result` on completion. Identify a call by run, round and ID. A tool start can be followed by run failure. |
| `tool.failed` | `round`, `id`, `name`, `code` when an admitted call fails argument validation. The enclosing run also gets a terminal event. |
| `model.turn_completed` | `round`, `tool_calls` count, `usage` with optional input/output counts. The call and result messages for this tool-producing turn have committed. |
| `run.completed` | Final assistant message committed, `round`, last-turn `usage`, `tool_calls` zero. Aggregate usage across successful turns only when counters exist. Missing usage and price stay unknown. |
| `run.failed`, `run.cancelled` | `code` identifies the failure or cancellation. Preserve the existing partial trace. |
| `run.interrupted` | `reason` records writer loss detected at the next admission. No inference or tool action is replayed automatically. |

Deduplicate by database identity, session and sequence. Apply contiguous events in order, ignore already applied events, and repair a gap with replay from the last applied sequence. After reconnecting, subscribe before hydration and merge live events with durable replay using the same sequence checks. Each CLI replay fixes the high-water mark at startup, pages through that prefix and exits. A slow or disconnected stdout reader can reconnect from its last observed cursor after an output error. A consumer that loses a callback must repair from SQLite. Live run callbacks cover the selected run. Recovery can also append events to the previous run. The legacy desktop's epoch cursor addresses its workspace-wide SSE feed. The native bridge maintains its own project and session scope and uses the native sequence for replay.

The CLI's `schema` command derives JSON Schema from the Rust event envelope. The kind-specific payloads above describe the journal data that the envelope schema leaves to the consumer. The typed desktop wire contract below covers the handshake, project envelope, admitted run and replay page. The projector checks individual event payloads before updating chat and Inspector state. Keep unknown version/kind handling explicit in consumers.

## Research Inspector bindings

| Tab | Current native projection |
| --- | --- |
| Team | Project bot profiles, the selected lead and permitted delegates, plus child results attributed to recorded team calls. |
| Flow | Recorded runs, scoped tool calls and their outcomes, delegation branches, workflow steps and published edition links. |
| Results | Project editions and the user's selected artifact, including available literature, experiments, verification, figures, manuscripts and PDFs. |
| Tools | Available host operations and project-bound entries for extensions, engineering, local analysis, references and knowledge. Capability and approval checks still apply to execution. |

Show partial input, missing review, provider errors and unavailable features explicitly. Results require actual output bytes and a successful publication receipt. Development fixtures belong to controlled tests. Production Inspector state comes from the runtime.

The main chat and Flow show a research task's operation, participants and recorded status. A delegated operation identifies the lead and assignee. Direct EMG work uses the lead's session and run. Each manuscript stage has its own execution identity, including stages performed by the lead. Only published editions can open Results. A controlled Rust storage test recorded the Data Analyst running the RMS tool and the Paper Explorer's cancelled search. The same parent journal is replayed by the frontend contract test. [Rust EMG journal](../integration/evidence/emg-delegated-tool-events.json)

A second desktop contract test used a controlled Ollama HTTP provider, actual actor admissions and the native store. Replaying its reopened journal recovers eight manuscript stages, each stage's input dependencies, nine published stage editions and two editorial rejections. [Rust manuscript journal](../integration/evidence/manuscript-stage-events.json)

### Historical M1 inspector baseline

The following table records the original M1 surface and the dependencies identified at that time.

| Tab | M1 data available to a bridge | Dependency for more data |
| --- | --- | --- |
| Team | The Chief's messages, run lifecycle and tool receipts | M3 bot identities, scoped participation, delegation and approvals |
| Flow | Actual rounds for the single task and their tool events | M3 DAG nodes/edges, M4 trials, review identity and decision |
| Results | No published artifact in the numeric tool case. Its structured result is a tool receipt. | M4/M5 verified edition, MIME type, digest, producer and scoped artifact handle |
| Tools | Active Ollama model capability result and the single allowed numeric tool when enabled | M2 verified per-project MCP/plugin/skill/Code Mode grants and M6 OS permissions |

### Historical Phase 2 handoff from PR #39

The following comparison describes the inspected PR revisions. Current native bindings are documented above.

Inspected head `cc257cb138ffbd6e23b36ca187fe1345c4186dc7`, targeting PR #37 at `0f44e6a`. The open PR changes the UI and adds a Markdown handoff. Its `HostEvent` declaration still accepts `snapshot`, `connection` and `pi`, plus `reset` in the sequenced wrapper. `HostRpcRequest` and the runtime do not yet implement the proposed bot RPCs or `bot_message`. Hosted composer selections return an empty metadata array. Choosing a bot inserts its display name in the prompt. Direct focus, browser-local bot presets and the `single | team | autonomous` selector currently affect UI state. [PR #39 handoff](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/docs/phase2-research-team-backend-contract.md) · [Wire declarations](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/athena-backend-handoff/athena-codex-ui/integrations/host-wire.d.ts)

| Inspector surface | Native v1 projection for an opt-in host |
| --- | --- |
| Team/chat | Map the committed user prompt to `speakerBotId: null` and assistant text to `speakerBotId: "chief"`. Group ordered deltas by session, run and round. Only single-agent execution is available. Other bot cards, role names and task-title matches cannot establish who actually ran. Registry CRUD, targeted direct sessions, explicit mention dispatch, steering, approvals, per-bot memory and schedules need host capabilities. |
| Flow | One root task per native run. Project `run.started` as `running`, `run.completed` as desktop `succeeded` (proposed bot status `completed`), and preserve failure/cancellation. Display interrupted work explicitly. A blocked task alone cannot prove a pending approval. Rounds and tool calls are timeline entries. Delegation edges, peer handoffs and independent reviews need distinct receipts. |
| Results / Tools | `tool.completed` can show the structured statistics result. Only a separately published, authorized artifact can populate `artifactRefs[{id,version,name}]`. Bind tool availability to the run grant and the selected model. The Phase 2 MCP, Plugins, Skills and browser labels describe the legacy host. Native M1 provides no grants for those or for Files, Device, Computer Use or Code Mode. |

A bridge must bind a native database/session to an authorized desktop `projectId` before supplying the required `Scope`. `run_id` maps to `runId` and `task_id` to `taskId`. Keep them as machine identifiers. A tool call is scoped by run and round. Proposed `BotMessageEvent` requires its own stable `messageId`, targets, handoff kind, public summary and timestamp. V1 has no peer-dispatch receipt or event timestamp. Never synthesize a handoff from a text delta, tool call or user-typed mention. Only project approved public text and scoped references into chat. Keep credentials, hidden reasoning, raw tool JSON and internal identifiers out of display summaries.

Resolve aliases at the bridge before enabling any of these controls. The declared worker role type is `WorkerRoleKey`. Phase 2 adds proposed coordinator/custom bot roles. The desktop capability token is `decide_approval`, the UI tests `decideApproval`, and the existing optional method accepts `approved | rejected`. The proposal uses `allow_once | reject` as decisions and `approved | rejected` as receipt statuses. Proposed `steerRun` uses `steer | follow_up`, while the Pi prompt's `streamingBehavior` uses `steer | followUp`. Native M1 has neither queue. Preserve this distinction until the host persists requests and acknowledges delivery. [Task manager declarations](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/athena-backend-handoff/athena-codex-ui/integrations/task-manager.d.ts) · [Pi bridge declarations](https://github.com/yanaire/athena/blob/cc257cb138ffbd6e23b36ca187fe1345c4186dc7/athena-backend-handoff/athena-codex-ui/integrations/pi-bridge-contracts.d.ts)

## Typed desktop wire contract

New internal tool, mission, manuscript and delegated-bot sessions carry a durable storage marker. They remain available for scoped runtime audit. The desktop conversation list, selection and public replay expose the parent conversation and its recorded task events. Previously created sessions without this marker retain their original visibility.

The native Tauri host serializes the Core definitions for the handshake, live project envelopes, admitted run IDs and replay pages. The generated declarations preserve the wire's casing and explicit null fields. Event-specific payloads require the projector's runtime validation. The Rust contract test compares the committed schema to the current serialization types. Browser CI checks that the declarations agree with that schema. [JSON Schema](desktop-v1.schema.json) · [TypeScript](../../athena-backend-handoff/athena-codex-ui/integrations/native-desktop.d.ts)

Regenerate after changing a wire type.

```sh
cargo run --locked -q -p athena-core --example desktop_schema > docs/native-engine/desktop-v1.schema.json
node scripts/native-desktop-types.mjs
```
