# Native engineering interface

The commands here are additive to the native desktop bridge. Existing Team, Flow, Results and Tools contracts continue to use the native event journal and publication APIs.

| IPC command | Payload fields | Result |
| --- | --- | --- |
| `native_engineering_catalog` | `projectId`, `sessionId`, optional `query` | Installed runtime diagnostics, plugin pins, permissions, tool schemas and result descriptors |
| `native_engineering_configure` | `projectId`, `sessionId`, `plugin`, `revision`, `enabled` | Version-pinned project policy |
| `native_engineering_submit` | `projectId`, `sessionId`, `invocation` | Result with files, verification and Surface descriptors after the native approval and run |
| `native_engineering_status` | `projectId`, `sessionId` | Up to 32 recent durable executions |
| `native_engineering_chat` | `projectId`, `sessionId`, `prompt` | Existing `Started` result and journal events, with approved engineering tools for a local Ollama model |
| `native_cancel` | `projectId`, `sessionId`, `runId` | Whether an active run accepted cancellation |
| `native_publication_list` | `projectId`, optional `after` | Project edition page |
| `native_publication_read` / `native_publication_figure` | `projectId`, `name`, `version`, `sha256` | Upstream bounded text and figure viewers, including verified PNG bytes |

The renderer can resolve each Surface from its edition receipt. For a CSV signal, the analysis invocation carries the channel, units, sampling frequency, time origin and a half-open sample selection. Submit a new invocation and idempotency key to analyze another interval. Compare the two exact editions through their existing Results history. Full chart interactions, 3D and field rendering remain frontend work.

The Rust desktop emits `athena-native-event` using the existing `LiveEvent` envelope. Manual actions use `run.started` and a journal terminal event. Bot discovery, description and execution use the standard tool events. Recover gaps with `native_replay`; use the engineering status command to restore the typed execution. Report running state without a percentage if the program supplies only completion output.

The SDK wire contract is generated from Rust. See [JSON Schema](engineering-v1.schema.json) and [TypeScript](../../athena-backend-handoff/athena-codex-ui/integrations/native-engineering.d.ts). Regenerate the schema with `athena-native plugin schema` and run `node scripts/native-desktop-types.mjs` after updating the JSON file.

## Capability and error contract

Catalog entries distinguish unsupported platforms, missing environments, registration failures, installed environments and locally disabled policies. An installed, enabled tool requiring one-time approval reports `permission_required`. The SDK defines the full status vocabulary. The current host records actual approval, running and terminal states. A busy workspace rejects new claims.

| Code | Cause |
| --- | --- |
| `engineering_plugin_not_found`, `engineering_tool_not_found` | Unknown plugin or tool |
| `engineering_plugin_changed`, `engineering_environment_changed` | Pinned release or execution environment changed |
| `engineering_invalid_parameters`, `engineering_invalid_input`, `engineering_input_changed` | Invalid schema, project edition or digest |
| `engineering_not_installed`, `engineering_dependency_probe`, `engineering_platform` | Runtime installation or platform requirement |
| `engineering_disabled`, `engineering_policy_changed`, `engineering_approval_changed` | Admission or exact approval failed |
| `engineering_idempotency_conflict`, `engineering_busy` | Another intent or execution owns the requested slot |
| `engineering_verification_failed`, `engineering_invalid_result`, `engineering_invalid_artifact` | A completed process failed the result contract |
| `tool_timeout`, `cancelled`, `engineering_interrupted` | An execution stopped before a successful publication |

## MCP and research integration

The selected baseline already implements a bundled stdio MCP worker, a separate schema-pinned Streamable HTTP path and bounded QuickJS Code Mode. Both MCP paths negotiate `2025-06-18`. The official MCP Apps extension SDK is available at `2.0.4`. Its `_meta.ui.resourceUri`, `ui://` resource and AppBridge lifecycle require a separate host integration. [MCP Apps specification and SDK](https://github.com/modelcontextprotocol/ext-apps/tree/v2.0.4)

Engineering Bot tool discovery loads schemas when requested. A completed recipe publishes verification observations and provenance to the existing native evidence store. HYRA sampling and PaperOrchestra manuscript workflows continue to use their existing APIs. Automatic orchestration through those stages, a plugin-wide Code Mode bridge and a live external MCP Apps acceptance path are pending.
