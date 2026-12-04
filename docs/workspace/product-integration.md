# Workspace product integration

Mount `window.AthenaNativeWorkspaceBridge.mount(host, services)` in a dedicated workspace host and await `bridge.ready`. The bridge binds the selected native project to the shell. It builds the catalog from snapshot sessions, blob datasets, paginated publication receipts, engineering status for the selected session, and optional project resources from `services.listResources(scope)`. After binding, `bridge.project.listResources()` returns entries suitable for `openTab(entry)`. [Bridge implementation](../../athena-backend-handoff/athena-codex-ui/ui/native-workspace-bridge.js)

## Feature registry

The TAP numbers identify the individual feature tests. The shell supplies layout controls and scientific viewers. The bridge supplies native data and registers the remaining product renderers.

| TAP | Feature | Binding and behavior |
| --- | --- | --- |
| 9 | Project Explorer | The shell filters the project tree by activity. The bridge adds project creation and switching through `create_project` and `select_project`. |
| 10 | Workspace Tabs | Opening the same kind and resource reference focuses the existing tab. The shell handles activation, pinning and close. The bridge adds reordering and dirty state. |
| 11 | Split Views | Primary and secondary groups each retain their active tab. The shell supports single, horizontal and vertical layouts. |
| 12 | Dockable Chat | A `conversation` uses the native session ID. The host can supply `mountChat`, or the bridge mounts a draft editor with optional `sendChat`. Docking moves the live view into the inspector. |
| 13 | Research Inspector | The active pane supplies artifact metadata and the current selection. The two handoff buttons deliver that selection to Agent or Tool. |
| 14 | Scientific Dataset | `dataset` shows edition metadata and opens the matching viewer for a supported format. `registerDataset` calls `native_blob_register_dataset` and adds the returned edition to the catalog. |
| 15 | CSV Viewer | `large_csv` mounts `AthenaCsvViewer` over a native blob range reader. Contiguous selected rows yield an inclusive zero-based range. |
| 16 | Signal Viewer | `biomedical_signal` mounts `AthenaSignalViewer` for channel traces. Selection carries channel names and, when present, an interval in seconds. |
| 17 | NIfTI Viewer | `nifti` uses the `nifti_2d` scientific surface. The viewer requests a native plane and supplies the slice index and manifest digest on handoff. |
| 18 | PDF Viewer | `pdf` reads a pinned publication receipt and PDF bytes, checks byte count and SHA-256, then calls the PDF mount. |
| 19 | Manuscript | `manuscript` displays the pinned text preview. Separate editions open separate tabs. Selecting the edition supplies its name as `manuscriptSection`. |
| 20 | Literature | `literature` mounts `AthenaNativeLiteratureEvidence` with project-scoped editions and IPC. Citation graph requests use the project's discovery receipts. |
| 21 | Notebook | The catalog exposes `notebook` as a `dataset` tab backed by `AthenaNotebookSurface`. The tab follows the notebook ID. Output selections identify the displayed document version, cell version and output. |
| 22 | Engineering Results | `engineering_artifact` and `experiment_result` use the pinned publication reader and `AthenaEngineeringRenderers`. The desktop-facing `onOpenSurfaceTab` callback checks the supplied receipt against the reference and any attached execution. |
| 23 | Plugin Surfaces | `plugin_surface` mounts through `AthenaSurfaceSdk` with workspace placement, a pinned artifact and project grants. The SDK owns the sandboxed guest and its lifecycle. |
| 24 | Research Flow | `research_flow` uses `AthenaWorkflowGraph.project` to display tasks, status and dependencies. Inspecting a task emits its `graphNodeId`. |
| 25 | Execution Panel | `engineering_status` or `setJobs` supplies project job rows. Completed rows offer a button for each distinct result receipt that opens or focuses its tab. |

## ArtifactRef and SelectionContext

The product-facing `ArtifactRef` identifies one edition. The bridge projects native receipt and blob metadata into these fields before exposing an artifact in the catalog.

| Field | Contract |
| --- | --- |
| `projectId`, `artifactId` | Owning project and nonblank artifact identifier. Publication receipts use the publication name. Datasets use the dataset ID. |
| `version`, `sha256` | Positive safe integer and 64 lowercase hexadecimal characters. Together with both IDs these form the edition identity. |
| `mediaType`, `sizeBytes` | Nonblank media type and nonnegative safe integer byte count. |
| `verificationLevel` | One of `published`, `integrity_verified`, `independently_verified`, or `rejected`. Publication and dataset catalog entries start at `published`. |

Scientific renderers also receive a viewer-specific reference for native reads. Its `dataVersionKey` identifies the viewer resource. Agent and Tool receive the product edition fields through `SelectionContext`.

Both `onSendToAgent(selection)` and `onSendToTool(selection)` take one validated object. Its required fields are `projectId`, `artifactId`, `artifactVersion`, `sha256`, `sourceKind` and `provenance`. The version and hash pin the selected artifact. Provenance identifies the producer through `projectId`, `sourceKind` and `sourceId`. It may also carry `digest`, `toolVersion`, `seed` and `recordedAt`. The shell checks both project IDs, validates the mounted edition on renderer selection and rejects unknown fields. [Selection schema and coordinate validation](variant-ui-contract.md#selectioncontext-handoff)

| Selection kind | Coordinates and provenance |
| --- | --- |
| `csv_range` | `range` contains the first and last selected zero-based row indices. `channels` carries selected column names. Display rows 2 and 3 yield `[1, 2]`. |
| `signal_interval`, `signal_channels` | An interval requires a finite ordered `range` in seconds. A channel-only selection requires nonempty `channels`. |
| `nifti_slice` | `slice` is a nonnegative integer. The provenance source ID includes the axis, and the provenance digest identifies the plane manifest. The top-level hash still identifies the artifact. |
| `literature_passage`, `manuscript_section`, `research_graph_node` | Each requires its corresponding nonblank field, respectively `passage`, `manuscriptSection`, or `graphNodeId`. |
| `engineering_artifact`, `experiment_result` | Edition and provenance suffice. Notebook outputs use `engineering_artifact` with provenance kind `notebook_output` and a JSON-encoded tuple of notebook ID, document version, cell ID, cell version and output index. Plugin selections use `experiment_result` with provenance kind `surface` and a `pluginId/surfaceId` source ID. |

## Restart persistence

`bridge.saveState()` writes `{ version: 1, projectId, layout, drafts }` under `athena:workspace-product:v1:<projectId>`. Switching projects and orderly `destroy()` also save the outgoing state. Layout includes tab references, order, pin and dirty flags, split mode, group focus, docked chat, activity and panel geometry. Drafts are pairs of session ID and text. Cross-instance restore requires shared storage, either the host's `services.storage` or the default `window.localStorage`. The in-memory fallback lasts for one bridge instance.

`bridge.restoreState()` reloads the last save for the selected project. A new instance also restores that project's state after loading its catalog. Restore accepts a matching project and envelope version, validates the layout, and recovers drafts only for sessions in the current snapshot. An unsupported envelope version yields a fresh layout. Renderers remount from catalog references. Missing resources show an unavailable tab. Jobs come from native status, while selections, guest documents, execution receipts and artifact bytes stay outside the stored state.

## Project isolation

The native snapshot identifies the active project and its sessions. The bridge checks catalog resources and job receipts against that project. Publication reads carry the exact project ID, name, version and hash. The returned receipt must match before the reader displays content. Flow 8 exercises this with a foreign receipt and confirms that the tab becomes unavailable and the foreign text never appears.

Switching projects aborts the outgoing project lifetime and disposes its shell before binding the new snapshot. Closing a tab also aborts its renderer signal. Pending mounts are disposed if they finish after close. A retired project API, chat callback or result button stays retired even after switching back to the same project ID.

## Variant visual boundary

Variant owns presentation through the shell's documented slots, state attributes and theme tokens. The shell owns panel geometry, tab focus, docking and accessibility. The bridge attaches behavior and semantic controls inside that structure, and each renderer owns its surface contents. Style the inspector metadata via `data-athena-component="artifact-metadata"` and completed-result buttons via `data-athena-action="open-execution-result"`. Read project identities, edition pins and selections through the controller and callbacks. [Variant DOM, accessibility and CSS contract](variant-ui-contract.md)

## Verified QA

The product integration suite ran the real shell and viewer modules in a Node DOM fixture with injected native services. **25/25 passed** across eight flows and the 17 feature cases listed above. The workspace shell suite passed **10/10**.

| TAP | Product integration flow | Result |
| --- | --- | --- |
| 1 | Create and switch projects through the explorer and native snapshots | Pass |
| 2 | Open ten product tabs and reuse the selected edition | Pass |
| 3 | Preserve live controls across splits, reorder, pin, dirty state and chat docking | Pass |
| 4 | Forward five selections with exact provenance, including CSV rows 2–3, a signal interval, a NIfTI slice, a notebook output and a plugin row | Pass |
| 5 | Open and focus a completed execution's receipt-backed result | Pass |
| 6 | Abort pending work, dispose a late mount once and reject stale writes | Pass |
| 7 | Recover layout and chat draft on explicit restore and in a new instance | Pass |
| 8 | Reject cross-project data and retired callbacks | Pass |

| Suite | Passed | Failed | Cancelled | Skipped | Todo |
| --- | ---: | ---: | ---: | ---: | ---: |
| Product integration | 25 | 0 | 0 | 0 | 0 |
| Workspace shell | 10 | 0 | 0 | 0 | 0 |

Reproduce both runs from the repository root.

```sh
NODE_PATH=/tmp/athena-workspace-qa.h8p43o/node_modules node athena-backend-handoff/athena-codex-ui/qa/workspace-product-integration-test.cjs
NODE_PATH=/tmp/athena-workspace-qa.h8p43o/node_modules node athena-backend-handoff/athena-codex-ui/qa/workspace-shell-test.cjs
```
