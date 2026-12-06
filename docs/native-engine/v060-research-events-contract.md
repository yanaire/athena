# Research execution events for Side View, Workspace and Stitch

## Wire contract v1

The session journal stores a native `Event` with `kind = "research.event"`. Its `payload` is one `ResearchEvent`. This envelope lets existing native tool receipts retain their own payload shapes. Export the inner JSON Schema with `athena_core::research_events::research_event_schema()`. The validator `ResearchEvent::validate()` also checks relationships between fields.

| Inner field | Meaning |
| --- | --- |
| `schemaVersion`, `kind` | Integer `1` and one lifecycle name from the table below. |
| `projectId`, `sessionId` | Project and visible conversation that own this event. |
| `workerId`, `executionId` | Reporting research worker and active journal run. `executionId` matches the outer `run_id`. The outer `bot_id` identifies the journal actor. |
| `timestampUnixMs` | Host clock at emission, in Unix milliseconds. Use outer `seq` for ordering. |
| `artifact` | Exact edition or `null`. Fields are `name`, positive `version`, 64-hex `sha256`, `mediaType`, `surface` and `verificationState`. |
| `followAiTarget` | Connection or `null`. Required fields are `target`, `projectId`, `sessionId` and `followAiAction`. Optional fields are `artifactName`, `artifactVersion`, `artifactSha256`, `pluginId` and `browserTabId`. Writers omit unused connection fields. |
| `payload` | Public JSON details of the observed transition, such as a tool ID, committed trial count or recorded verifier outcome. Render details as data. |

| Lifecycle kind | Producer emits when |
| --- | --- |
| `research.planned` | The research plan has been accepted or recorded. |
| `tool.discovered` | Discovery has returned an available tool. |
| `approval.requested` | The host has issued the approval request. |
| `tool.started` | The admitted tool begins executing. |
| `tool.completed` | The tool has returned its recorded result. |
| `evidence.opened` | The host has opened an exact edition, browser tab or plugin instance. |
| `experiment.started` | The experiment runner starts the attempt. |
| `artifact.published` | Storage has committed an edition attributed to this session and run. |
| `verification.completed` | The verifier has returned a verdict. Record its actual outcome, including rejection. |
| `research.paused` | The scheduler has entered its paused state. |
| `research.cancelled` | Cancellation has taken effect. |
| `research.completed` | The research execution has finished successfully. |

## Emission and replay

Bind `ResearchEventEmitter::new` to an existing writable conversation, the authenticated run and the actual worker. Call the typed helpers at the transitions above, while the run lease is active. For example, pass the edition from the receipt returned by `publish_run_tool_result` to `emit_artifact_published`. The emitter reopens those exact bytes and checks the receipt digest, MIME type and producing run before appending. Project imports and prior runs' editions can be opened as evidence. The journal append and publication are separate commits. If event emission fails, the edition still exists and the observer receives no event for that failed append.

An optional observer receives the committed `athena_core::Event`. Connect it through the existing `observe_tool` / `emit_to_native` path to `athena-native-event`, which carries `{ projectId, event }`. The separate `athena-native-study` notification asks consumers to refresh a study snapshot. The host integration must call the emitter at actual execution sites, and the Workspace projector must recognize `research.event`.

`replay_research_events(store, project, session, after_seq)` returns validated inner events in journal order after an **exclusive** cursor. It skips other envelope kinds and returns an error for malformed or mis-scoped research rows. The typed helper returns payloads only.

For incremental UI catch-up, retain the outer per-session `seq`. Pass the first `native_replay` page's `highWater` as `through` on subsequent calls. Advance `after` to the last processed outer `seq` on each page, including unrelated rows. Finish catch-up when `after` reaches `highWater` and deduplicate overlapping live deliveries by session and sequence.

## Surface routing and Follow AI

Use `infer_surface_for_media_type(name, media_type)` when constructing the edition. The producer supplies the viewer hint. The host checks whether that viewer can safely render the actual media.

| Surface | Wire target | Common input or destination |
| --- | --- | --- |
| PaperReader | `paper_reader` | PDF, JATS/NXML, literature metadata or full-text editions |
| Notebook | `notebook` | `.ipynb` or Jupyter notebook MIME |
| Browser | `browser` | HTML, generic preview fallback, or an existing `browserTabId` |
| SignalViewer | `signal_viewer` | EMG, signal RMS, a signal envelope, CSV or SVG |
| CadViewer | `cad_viewer` | STEP/STP, FCStd or STL |
| PluginSurface | `plugin_surface` | Plugin artifacts, MCP App resources, or an existing `pluginId` |

- On `open_edition`, require matching event and connection scope, surface, name, version and digest. Reopen by `(projectId, name, version, sha256)` through an exact-read host command such as `native_publication_read`. A missing edition, digest mismatch or changed project leaves the current selection in place.
- `focus_tab` and `focus_plugin` refer to host-owned instances. Resolve the ID in the current project and session. Expired IDs remain visible in history. Treat unknown actions as display-only. Browser navigation, notebook execution, plugin calls and approvals use their existing host permission paths.
- Side View can append history while Follow AI is off. Preserve manual tab, edition and selection changes. A manual selection suspends auto-follow until the user resumes it. Apply navigation only for an eligible event in the active scope. On catch-up, restore history before considering the newest eligible target once.
- Show the observed lifecycle and any measured counts. Exclude synthetic percentages, timer interpolation and progress inferred from event counts. Validation rejects reserved progress fields at any JSON depth and common completion-percentage text. Derive lifecycle labels solely from the typed kind. Only the executing host can attest to the truth of a reported milestone.
- Display the supplied `verificationState` (`published`, `integrity_verified`, `independently_verified` or `rejected`). Reading and hashing an edition establishes byte integrity. A trusted verifier supplies the independent verdict. Journal public identifiers and result summaries only. Keep credentials, private tool arguments and artifact contents out of `payload`.
