# Engineering agent execution v2

A research objective belongs to one project and names one typed workflow. The Engineering panel sends the objective and its physical quantities to the desktop service for validation. The approval preview shows the parameters, solver inventory and SHA-256 digest. Editing the form invalidates the preview.

## Desktop IPC

The native bridge adds the `native_` prefix to the renderer's command names. All four handlers check the selected project.

| Command | Arguments | Result |
| --- | --- | --- |
| `native_engineering_v2_capabilities` | `projectId` | Host tool names, installation status, versions, paths and solver isolation status. |
| `native_engineering_v2_plan` | `projectId`, `objective` | Validates SI dimensions and bounds, probes capabilities, then hashes the objective and sorted workflow inventory. |
| `native_engineering_v2_execute` | `projectId`, `sessionId`, `objective`, `approvedSha256` | Rebuilds the plan, compares its digest with the preview, asks for native operator confirmation and rechecks the selected session. Returns the receipt, verification report, artifact references and published editions. |
| `native_engineering_v2_receipts` | `projectId` | Recovers pending publications and returns project execution records, newest first. |

An objective contains `projectId`, a text `objective` and a `task` with `workflow` and `parameters`. For example, a CAD length can be supplied as `{"value":0.04,"unit":"Meter"}`. Supplying `Second` for that length fails during planning.

## Execution and recovery

The desktop service reserves the session and passes its cancellation token to the runtime. The runtime issues a single-use, project-scoped grant for the approved plan. The tooling runner consumes it, launches the typed recipe in an isolated work directory, reopens the outputs and independently verifies the measurements. Each artifact carries its own SHA-256 and verification level.

The runtime writes a pending record under the project's `engineering_v2` directory, checks the artifact bytes against their recorded sizes and digests, and publishes the bundle in one SQLite transaction. It then writes the final receipt. Recovery recognizes editions already committed for the grant, so replay after an interruption preserves their version. The panel opens each matching edition in a Workspace tab pinned to its project, name, version and digest. **Reproduce…** restores the inputs and requests a fresh preview and approval.

The IPC handlers and panel are exercised through the native service and renderer harness here. Desktop command registration, permissions and panel mounting belong to the integration layer.
