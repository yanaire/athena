# Athena Surfaces — Architecture, Trust Boundaries & Contracts

This document specifies the implemented **Athena Surfaces** architecture on `feat/athena-surfaces-integration`, integrating PR #42's desktop product design system with PR #43's Native Rust Engine (`crates/athena-core`, `crates/athena-storage`, `src-tauri/frontend`).

## 1. Shell & Design System Preservation (Req #1, #2, #3, #4)

- **Zero New Global Menus**: PR #42's Cursor + Grok Bot design tokens and the Research Inspector tabs (`Team | Flow | Results | Tools`) are preserved intact. No top-level navigation bars or standalone menus were added.
- **Results Inspector Separation (Req #2)**: Inside `ui/workspace-views.js`, the Results pane explicitly separates:
  - **Result Explorer** (`[data-awv-explorer]`): browsable list of session publications with MIME/size metadata, 4-state verification badges, `Inspect` action, and direct `Open Tab` action.
  - **Selected Result Detail** (`[data-awv-detail-wrap]`): interactive renderer, provenance receipt, raw download, and `Open in Tab` handoff for the focused publication.
- **Multi-Tab Expanded Workspace (Req #3)**: `ui/surface-workspace.js` mounts inside `#ac-surface-workspace-slot` within `#ac-research-panel` (expanded workspace mode). Multiple Surfaces can remain open simultaneously as tabs, with optional **Side-by-Side Compare** mode (`[data-asw-pane="primary"]` + `[data-asw-pane="secondary"]`) and independent per-view layout controls.
- **Studio Preservation (Req #4)**: HYRA 2.0 and PaperOrchestra retain their dedicated Studios in `ui/surfaces.js`. Only generated result rendering and interaction (`openArtifact` handoff into the shared Surface Workspace) are unified through the Surface system.

## 2. Independent Trust Boundaries (Req #5, #11, #13)

Athena strictly separates two independent execution/rendering boundaries:

| Boundary | Module | Capabilities | Security Restrictions |
|---|---|---|---|
| **Trust Boundary A: Native Renderer** | `ui/surface-renderer.js` (`AthenaSurfaceRenderer`) | Deterministic first-party DOM/SVG rendering for CSV statistics (`csv-statistics`), RC step response (`rc-step-response`), Declarative Dynamic Dashboards (`athena-dashboard-v1`), and `LargeDatasetReference` descriptors. | **No arbitrary JavaScript execution.** Declarative schema validator rejects `<script>`, inline `on*` handlers, `eval`/`Function`, raw `html` payloads, unknown widget kinds, and unbound `dataRef` pointers. |
| **Trust Boundary B: MCP Apps Host** | `ui/mcp-app-host.js` (`AthenaMcpAppHost`) | Third-party external MCP Apps conforming to **SEP-1865 (`io.modelcontextprotocol/ui`, protocol version `2026-01-26`)** and `@modelcontextprotocol/ext-apps`. | Runs inside `<iframe sandbox="allow-scripts">` (**never `allow-same-origin`**, never `allow-top-navigation`). Default CSP `default-src 'none'; connect-src 'none'; ...`, with explicit allowlists only from `_meta.ui.csp`. Auditable JSON-RPC 2.0 over `postMessage` (`ui/initialize` → `ui/notifications/initialized` → `ui/notifications/tool-input` / `tool-result`, `tools/call`, `ui/message`, `ui/update-model-context`, `ui/open-link`, `ui/resource-teardown`). |

### Ephemeral External App State (Req #13)
External MCP App instances are explicitly treated as ephemeral UI sandboxes. Athena **never** scrapes, serializes, or clones unsupported internal DOM/JS state from third-party MCP App iframes across reloads or host restarts. Only durable `PublicationReference` tab descriptors persist across restarts; external MCP App instances show an honest non-serialized lifecycle notice upon reload.

## 3. Explicit Data Reference Contracts (Req #6, #12)

Both Rust (`crates/athena-core/src/surface.rs`) and Frontend (`ui/surfaces-contract.js`) enforce four distinct reference kinds:

1. **`PublicationReference` (`publication_ref`)**: Immutable host-published artifact edition (`projectId`, `name`, `version`, `mediaType`, `sha256`, `bytes`, `sessionId`, `runId`, `verificationState`).
2. **`ToolResultReference` (`tool_result_ref`)**: Ephemeral tool/MCP call receipt (`callId`, `toolName`, `serverId`, `status`, optional promoted `publicationRef`, optional `_meta.ui.resourceUri`).
3. **`ExternalAppInstance` (`external_app_instance`)**: Live sandboxed SEP-1865 instance (`instanceId`, `resourceUri` `ui://...`, `mimeType: "text/html;profile=mcp-app"`, `csp`, `ephemeral: true`, optional `toolResultRef`).
4. **`LargeDatasetReference` (`large_dataset_ref`)**: Separate verified reference contract for scientific datasets exceeding `athena-storage`'s inline publication limits.

### Alignment with `crates/athena-storage/src/publication.rs` Limits (Req #12)
Inspection of `crates/athena-storage/src/publication.rs` confirmed:
- `MAX_PUBLICATION_BYTES = 8 * 1024 * 1024` (8 MiB SQLite BLOB cap)
- Strictly **9 allowed inline MIME types**: `application/json`, `application/pdf`, `text/csv`, `text/plain`, `text/markdown`, `application/x-tex`, `application/x-bibtex`, `image/png`, `image/svg+xml`.

Rather than weakening SQLite publication limits, `crates/athena-core/src/surface.rs` defines `LargeDatasetReference::validate()`:
- Requires either `total_bytes > 8 MiB` or a verified external scientific MIME type (`application/vnd.apache.parquet`, `application/x-hdf5`, `application/vnd.apache.arrow.file`, `application/vnd.apache.arrow.stream`, `application/x-netcdf`, `text/csv`, `application/json`, `image/tiff`, `application/dicom`, `model/gltf-binary`, `model/step`, `model/stl`).
- Requires a valid 64-hex `sha256`, chunk size bounded between `64 KiB` and `16 MiB`, and explicit `access_mode = "host_stream_range_only"` (raw bytes never materialize in frontend memory or SQLite).
- Supports an optional `preview_publication: Option<PublicationReference>` whose `project_id` must match the dataset's `project_id` and whose size must stay within the 8 MiB inline publication cap.

## 4. State Separation & Non-Overwriting Re-runs (Req #7, #8, #9)

- **Shared Data Selection vs. Per-View Layout (`createSurfaceStore` in `ui/surfaces-contract.js`)**:
  - **Shared Data Selection** is keyed by immutable `(artifactId, sha256, version)` so multiple Surfaces referencing the exact same data version share highlighted columns, rows, time windows, channels, and experiment conditions.
  - **Per-View Layout** (`zoom`, `sortColumn`, `sortDir`, `activeSeries`, `splitMode`) is keyed strictly by `viewId` (e.g., `inspector-detail`, `workspace-tab:<id>`), ensuring zooming or sorting in one pane never mutates another pane viewing the same artifact.
- **Interactive Selection → Bot Task Input (Req #8)**: Clicking SVG bars, table rows, waveform time-windows, or condition filters populates a Selection Context Bar (`[data-asr-selection-bar]`). Researchers can click **Ask Bot about selection** or **Re-run as new version**, which formats a grounded prompt citing exact selected columns/rows/ranges/conditions plus the immutable artifact ID & SHA-256 prefix.
- **Non-Overwriting Analysis Re-runs (Req #9)**: Re-running analysis dispatches a new Bot turn that publishes a **new immutable edition** with a distinct artifact ID and run record. Prior versions remain intact and comparable side-by-side.

## 5. Four-State Verification Taxonomy (Req #10)

Both Rust (`VerificationState`) and JS (`resolveVerificationState`) strictly distinguish four states:

| State | Label | Meaning |
|---|---|---|
| `published` | `Published` | Stored/announced by host, hash integrity not yet verified |
| `integrity_verified` | `Integrity Verified` | SHA-256 / byte-length receipt verified against host publication |
| `independently_verified` | `Independently Verified` | Explicitly verified by an independent verifier / cross-check run (`independentVerification.status === 'verified'`) |
| `rejected` | `Rejected` | Verification failed or explicitly rejected (`status === 'rejected'` / `tampered`) |

> **Invariant**: SHA-256 integrity checks **never** promote an artifact to `Independently Verified`.

## 6. Action Trust & Approval Policy (Req #14)

`evaluate_surface_action` (Rust) and `classifyAction` (JS) enforce:
- **Local GUI manipulations** (`zoom`, `pan`, `sort`, `filter`, `select_range`, `switch_tab`, `toggle_compare`, `toggle_series`): `requiresHostExecution = false`, `requiresApproval = false` — zero approval dialogs.
- **Host / backend execution actions** (`rerun_analysis`, `bot_prompt`, `mcp_tool_call`, `large_dataset_range_read`, `export_external`): `requiresHostExecution = true`, routed through host/Rust permission & approval policy (`athena-core` / host RPC).

## 7. Verification Scope & Honest Limitations (Req #17)

### Verified in This Environment
- `crates/athena-core` Rust unit tests (`cargo test -p athena-core`): validates `LargeDatasetReference`, 8 MiB / 9 MIME boundaries, 4-state `VerificationState`, and `evaluate_surface_action`.
- Frontend contract & security tests (`qa/surfaces-contract-test.cjs`): validates reference discriminants, 4-state verification separation, selection vs. per-view layout isolation, Declarative Dashboard arbitrary-JS rejection, SEP-1865 sandboxed iframe CSP/handshake/policy-gate, and non-serialized external app behavior.
- End-to-End Vertical Slice (`qa/surfaces-vertical-slice-test.mjs`) against real `runtime/server.ts` + real `athena-measurements` & `athena-circuits` MCP workers + Chromium: CSV/RC execution → Inline Surface → Results Explorer/Detail → Multi-Tab Expanded Workspace + Side-by-Side Compare → Interactive Selection → Bot Re-run → New non-overwriting edition → Real host stop/restart + reload restoration.
- Existing PR #42 & PR #43 regression suites (`integration-test.cjs`, `native-engine-contract-test.cjs`, `ui-polish-test.cjs`, `chat-browser-test.mjs`, `native-desktop-browser-test.mjs`, `build.py --check-native`).

### Not Verified in This Environment (Honest Boundary)
- **Installed Tauri Desktop Binary (macOS/Windows)**: Native WebView rendering and packaging were not executed in this Linux devbox; `build.py --native` / `--check-native` and PR #43's `native-desktop-browser-test.mjs` verify the generated Tauri frontend bundle and IPC mock bridge.
- **Live External Third-Party SEP-1865 MCP App Server**: Tested via contract harness and sandboxed iframe `postMessage` handshake in `qa/surfaces-contract-test.cjs`, not against an external live network MCP server.
- **Live Rust Tauri IPC Range Streaming for `LargeDatasetReference`**: The Rust core schema & validation contract (`crates/athena-core/src/surface.rs`) and frontend descriptor/card rendering are implemented and unit-tested, while chunked HTTP/IPC range-read transport endpoints in `athena-runtime` / `src-tauri` remain to be wired in a follow-up backend milestone.
