# ASTRA A · Variant workspace UI contract

Mount with `window.AthenaWorkspaceShell.mount(host, { projectId, ...options })`. The shell replaces the host's children with one `section[data-athena-component="workspace-shell"]`. Give the host a bounded block size. The shell owns layout and tab identity. Renderers own the contents of each surface host. [Shell implementation](../../athena-backend-handoff/athena-codex-ui/ui/workspace-shell.js) · [Structural CSS](../../athena-backend-handoff/athena-codex-ui/ui/workspace-shell.css)

## Regions and components

The six direct children appear in this DOM order. Each has both `data-athena-slot` and `data-athena-component` equal to its slot name. Descendants in the last column are `data-athena-component` values. Shell buttons use `action`, except the tab activation button, which uses `tab`.

| Slot | Element and exact aria-label | Contents |
| --- | --- | --- |
| `activity-bar` | `nav` · Explorer context | Eight activity buttons filter the explorer and expand it. |
| `project-explorer` | `aside` · Project explorer | `project-tree` contains an open `details` (`explorer-branch`), its `summary` (`explorer-heading`), and a `resource-list` with a button per `resource-item`. The region also contains a `resize-handle`. |
| `workspace-center` | `section` · Workspace | `workspace-toolbar` holds split buttons. `split-panes` contains two `split-pane` sections. Each has a `tab-list` strip of `tab-item` rows and a `pane-body` containing `empty-pane` and mounted `surface-host` nodes. |
| `inspector` | `aside` · Inspector | `inspector-context` holds `inspector-title`, `selection-summary`, and the two handoff buttons. Siblings are `dock-controls` (including `dock-title` when occupied), `chat-dock`, and `resize-handle`. The dock holds the conversation's existing `surface-host`. |
| `execution-panel` | `section` · Execution | `panel-heading`, `job-list` with one `job-status` per job, and `resize-handle`. Each row reads `jobId · state`. |
| `status-bar` | `footer` · Workspace status | `workspace-summary` is an `output` showing project ID, total tabs including docked chat, split description, and selection summary, joined by ` · `. `panel-toggles` holds the three panel buttons. |

### DOM attributes and accessibility

| Attribute | Elements and values |
| --- | --- |
| `data-athena-component`, `data-athena-slot` | As inventoried above. Only the six regions have a slot. |
| `data-athena-project-id` | Shell root and project tree carry the active project ID. |
| `data-athena-activity` | Activity buttons carry their activity name. Explorer region carries the selected name (see activity table below). |
| `data-athena-split` | Root carries current mode. Split buttons carry their target mode, one of `single`, `horizontal` (side by side), `vertical` (top and bottom). |
| `data-athena-active-group`, `data-athena-group`, `data-athena-active` | Root carries the active group. Each pane carries its own group (`primary` or `secondary`) and active flag. |
| `data-athena-chat-docked` | Root flag for the presence of a docked chat, including when the inspector is collapsed. |
| `data-athena-panel` | Resize handles and toggle buttons carry `explorer`, `inspector`, or `execution`. |
| `data-athena-collapsed`, `data-athena-size-ratio` | The three resizable regions carry their collapsed flag and stored numeric ratio as a string. |
| `data-athena-kind` | Resource-open buttons and surface hosts carry the resource kind. Inspector context carries the active pane tab's kind or the empty string. |
| `data-athena-resource-ref` | Resource-open button carries the resource reference. |
| `data-athena-tab-id` | Surface host, tab activation button, and tab-specific pin, close, move, dock and undock buttons carry the tab ID. |
| `data-athena-pinned`, `data-athena-dirty` | Tab-item row carries both flags. |
| `data-athena-state` | Surface host lifecycle is `loading`, then `ready` or `unavailable`. |
| `data-athena-action` | Button operation, exactly `activity`, `split`, `open-resource`, `activate-tab`, `pin-tab`, `close-tab`, `move-tab`, `dock-chat`, `undock-chat`, `toggle-panel`, `send-to-agent`, or `send-to-tool`. |

Boolean data attributes contain the strings `"true"` and `"false"`. Use value selectors. Native `hidden` controls collapsed regions, the secondary pane in single mode, inactive pane surfaces, the empty message in occupied panes, and unoccupied dock controls and dock. The stylesheet hides shell components bearing `hidden`.

| Element | Accessibility and interaction |
| --- | --- |
| Pane / strip | Pane has `aria-label="<group> pane"`. Strip has `role="tablist"`, `aria-label="<group> tabs"`. Its `keydown` handler wraps ArrowLeft/ArrowRight and jumps on Home/End, activating and focusing the target tab. |
| Tab / surface | Activation button has `role="tab"`, title as text, and `aria-selected` per group. Selected tab has tabIndex 0, siblings −1. Surface has `role="tabpanel"` and the title as `aria-label`. Pane-body `focusin` and `pointerdown` select the group for inspector and status. |
| Buttons | Native `type="button"` controls use click handlers. Activity, split, and pin expose `aria-pressed`. Panel toggles expose `aria-expanded`. Pin, close, move, dock, and undock labels append a space and the tab title to “Pin”/“Unpin”, “Close”, “Move to primary”/“Move to secondary”, “Dock”, or “Move to workspace”. Close is disabled for pinned or non-closable tabs. |
| Resize handle | Focusable `role="separator"`, `aria-label="Resize <slot>"` using the panel key, `aria-valuemin="10"`, `aria-valuemax="90"`, and `aria-valuenow` equal to the rounded stored percentage. Explorer and inspector use `aria-orientation="vertical"`, execution uses `horizontal`. ArrowRight grows explorer, ArrowLeft grows inspector, ArrowUp grows execution. Opposite keys shrink by the same 0.05 step. Primary-button `pointerdown` captures the pointer, `pointermove` resizes, and `pointerup`, `pointercancel`, or `lostpointercapture` clears the drag. |

The shell registers native handlers and calls host callbacks directly. It dispatches no custom DOM events. Rendered controls such as tab rows are rebuilt on layout renders. Use the returned controller for programmatic actions.

### CSS properties

Variant supplies inherited `--ac-canvas` (root background), `--ac-text` (root foreground), and `--ac-accent` (focused resize-handle outline). The shell writes five inline grid-track properties in `fr` units. Change panel geometry through `setPanel(panel, { sizeRatio, collapsed })`; either patch field may be omitted.

| Shell property | Computed fraction |
| --- | --- |
| `--athena-explorer-track` | left × scale |
| `--athena-inspector-track` | right × scale |
| `--athena-center-track` | 1 − (left + right) × scale |
| `--athena-execution-track` | bottom |
| `--athena-main-track` | 1 − bottom |

Left, right and bottom are the explorer, inspector and execution ratios respectively, each zero while collapsed. Scale is `min(1, 0.9 / (left + right))`, so the center retains at least a tenth of the fractional width. The activity column and full-width status row are auto-sized. Execution sits below the center. Side panels span both content rows.

## Layout persistence, version 1

The storage key is the literal prefix `athena:workspace-shell:` followed by the project ID. Storage defaults to `window.localStorage`; hosts can inject `options.storage` with `getItem` and `setItem`. The value is the JSON serialization of the layout. `getLayout()` returns a deep copy. This is the complete fresh layout for project `lab-a`:

```json
{
  "workspace": { "projectId": "lab-a", "workspaceId": "main", "schemaVersion": 1 },
  "activity": "Datasets",
  "tabs": [],
  "split": "single",
  "activeGroup": "primary",
  "groups": {
    "primary": { "tabIds": [], "activeTabId": null },
    "secondary": { "tabIds": [], "activeTabId": null }
  },
  "dockedChatId": null,
  "panels": {
    "explorer": { "panelId": "project-explorer", "slot": "explorer", "collapsed": false, "sizeRatio": 0.2, "dockGroup": null },
    "inspector": { "panelId": "inspector", "slot": "inspector", "collapsed": false, "sizeRatio": 0.24, "dockGroup": null },
    "execution": { "panelId": "execution-panel", "slot": "execution", "collapsed": true, "sizeRatio": 0.25, "dockGroup": null }
  }
}
```

Each `tabs[]` entry has this complete shape:

```json
{ "tabId": "chat-1", "projectId": "lab-a", "kind": "conversation", "title": "Lab chat", "resourceRef": "chat-1", "pinned": false, "dirty": false, "closable": true }
```

| Allowed activity | Resource kinds shown in its explorer |
| --- | --- |
| Conversations | `conversation` |
| Missions | `mission` |
| Datasets | `dataset`, `large_csv`, `biomedical_signal`, `nifti` |
| Literature | `literature`, `pdf` |
| Manuscripts | `manuscript` |
| Engineering | `engineering_artifact`, `experiment_result` |
| Flow | `research_flow` |
| Plugins | `plugin_surface` |

**Restore rules.** All illustrated keys are required. Extra keys at any layout object level invalidate the snapshot. Workspace ID and schema version are fixed literals. Workspace and tab project IDs must equal the requested project. Tab ID, title, and reference are nonblank strings. Flags are booleans. Tab IDs and resource identities are unique. Identity is `JSON.stringify([projectId, kind, resourceRef])`, also the default tab ID when opening a resource. Scientific references use the validated artifact's `dataVersionKey`. On creation, only literal true sets pinned or dirty, and only literal false clears closable.

Each tab ID occurs exactly once across the two ordered `tabIds` arrays and the optional dock occupant. Each nonempty group names one of its members as `activeTabId`; empty groups use null. In `single`, primary is the active group and secondary is empty. Split layouts allow an empty group. Panel keys, slots, and panel IDs have the fixed pairings shown above. Stored ratios must be finite and in [0.1, 0.9]. Live setters clamp finite inputs to that range. Only the inspector can have `dockGroup: "chat"`, exactly when `dockedChatId` identifies a conversation. All other dock groups are null.

**Pane and dock transitions.** Opening an existing identity reuses its tab. Moving to secondary from single mode creates a horizontal split. Switching from single to a split with multiple primary tabs moves the active tab to secondary. Returning to single appends secondary tabs to primary and preserves the previously active tab if present. `dockChat(tabId)` accepts only conversations, returns any previous dock occupant to primary, removes the new occupant from its pane, and expands the inspector. Reopening the docked chat without a group expands the inspector. “Move to workspace” calls `moveTab(tabId, activeGroup)`. Undocking and closing clear both dock fields. Moving and docking reparent the mounted node, retaining live controls and drafts. Inspector selection and status continue to follow the active **pane** tab.

**Project boundary and stale state.** On a change of project, `switchProject(id, entries)` builds a catalog filtered to that ID, saves the outgoing layout, clears drag state, retires every view, restores the incoming layout, and clears jobs. Switching to the current ID is a no-op. Retirement detaches the node, aborts its signal, unsubscribes the store, disconnects the observer, and calls the handle's optional `destroy()`. Late resolver results are ignored and late mount handles disposed. Native reads check project and liveness before invoking and liveness after awaiting. A custom `invoke` receives `{ signal }`. Old renderer selection and send callbacks reject even after returning to their original project.

Snapshots contain references and layout metadata only. Selections, job rows, chat drafts, renderer state, and artifact descriptors live in memory. Restored tabs obtain resources from the project catalog or `resolveResource(tab, { signal })`; a resolved identity must match the tab. A missing resource leaves an unavailable tab. `setResources(id, entries)` rejects foreign target IDs and retires missing, unresolved, or unavailable views before rendering. `setJobs(id, entries)` also requires every job to belong to the active project. Invalid JSON, invalid layouts, and failed reads fall back to the entire fresh layout. Writes are best-effort. Restore does not delete a bad storage key; a later save can overwrite it.

## SelectionContext handoff

Both destinations receive one camelCase JSON object as the sole argument to `onSendToAgent(selection)` or `onSendToTool(selection)`. For example:

```json
{
  "projectId": "lab-a",
  "artifactId": "paper",
  "artifactVersion": 2,
  "sha256": "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
  "sourceKind": "literature_passage",
  "passage": "Evidence from the methods section.",
  "provenance": { "projectId": "lab-a", "sourceKind": "reader", "sourceId": "paper/v2" }
}
```

**Envelope.** Required keys are `projectId`, `artifactId`, `artifactVersion`, `sha256`, `sourceKind`, and `provenance`. The active project ID is a nonblank string and both project IDs in the payload must equal it. Artifact ID is nonblank, version is a positive safe integer, and SHA-256 is exactly 64 lowercase hex characters. The only additional top-level keys allowed are the six coordinate fields below. Unknown top-level or provenance keys raise `TypeError`.

**Provenance.** Required keys are `projectId`, `sourceKind`, and `sourceId`. The latter two are nonblank strings. Provenance source kind is independent of the nine envelope kinds. Optional keys are `digest` (same hex format), `toolVersion` (nonblank string), `seed` (nonnegative safe integer), and `recordedAt` (nonblank string without date parsing). Each optional provenance field accepts null.

| Envelope sourceKind | Required coordinate | Producer behavior |
| --- | --- | --- |
| `csv_range` | `range` | Native CSV sorts contiguous zero-based row indices and sends inclusive endpoints plus selected column names in `channels` (default empty array). |
| `signal_interval` | `range` | Native signal sends the time range in seconds and selected channels, falling back to the artifact's channels. |
| `signal_channels` | `channels`, nonempty | Native signal sends channels alone when there is no time range, with the same fallback. |
| `nifti_slice` | `slice` | Native NIfTI action supplies a single indexed plane. The axis is encoded in provenance `sourceId`. |
| `literature_passage` | `passage` | Renderer supplies the passage text. |
| `research_graph_node` | `graphNodeId` | Renderer supplies the node ID. |
| `experiment_result` | None | Artifact identity and provenance suffice. |
| `engineering_artifact` | None | Artifact identity and provenance suffice. |
| `manuscript_section` | `manuscriptSection` | Renderer supplies the section string. |

Any kind may include other allowed coordinates. `range` is an array of exactly two finite numbers in nondecreasing order (negative, equal, and fractional endpoints are valid on the wire). `channels` is an array of nonblank strings and may be empty except for `signal_channels`. Omit it when absent; null fails validation. `slice` is a nonnegative safe integer. `passage`, `graphNodeId`, and `manuscriptSection` are nonblank strings. Coordinates other than `channels` may be omitted or null unless required for the kind.

**Native provenance.** CSV, signal, and NIfTI use the artifact pin's project, artifact ID, version and SHA-256. Provenance uses the resource kind and edition key as `sourceKind` and `sourceId`. CSV and signal use the artifact digest. NIfTI appends `:<axis>` to the edition key and uses the plane's `manifestSha256` as provenance digest. Native viewer actions `onAskBot` and `onRerun` default to the agent callback. The inspector routes the verified NIfTI action to the chosen destination. Invalid native capture clears that view's selection and displays the validation message.

**Renderer and shell entry points.** Non-native views mount via `surfaceRegistry` by resource kind, with `window.AthenaSurfaceSdk.mount` as fallback. Both receive `(node, context)`. Context exposes `projectId`, `tab` (copy), `resource`, `signal`, `getPlacement()` (currently `workspace` or `inspector`), `setSelection(s)`, `sendToAgent(s)`, and `sendToTool(s)`. A renderer's send first sets its own view's selection. Setting a selection checks the open view and, when present, matches `artifactId`, version, and SHA-256 against `resource.artifactRef` or `resource.surfaceRef.artifact`.

The controller's `setSelection(s, tabId?)` defaults to the active pane tab. `getSelection()` returns that tab's selection as a deep copy, or null. Controller `sendToAgent(s?)` and `sendToTool(s?)` default to the current selection. An explicitly supplied payload is validated against the wire schema and current project, without a mounted-edition check. Each destination receives a fresh JSON copy and its return value flows back to the sender. Missing destinations raise `TypeError` on send. Inspector buttons are disabled when the destination is absent or there is no available selection (for NIfTI, availability follows the viewer action). Hosts can independently call `window.AthenaWorkspaceShell.validateSelection(s, projectId)` for validation and a deep copy.

## Verification

From the repository root, with the QA package dependencies available:

| Command | Verified result |
| --- | --- |
| `node athena-backend-handoff/athena-codex-ui/qa/workspace-shell-test.cjs` | 10/10 cases passed. Covers native viewer retention, splits and panels, chat draft retention on docking, project restore and invalid snapshots, stale callbacks, all nine selection kinds, malformed payload rejection, SDK mounting and stale resource resolution. |
| `node --test athena-backend-handoff/athena-codex-ui/qa/*-test.cjs` | 21/21 UI QA files passed, including the workspace shell. Browser scripts are a separate QA command. |
