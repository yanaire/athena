# Athena Desktop UI — Implementation Status

> **Working Branch:** `feature/athena-complete-product-ui`  
> **Baseline Commits Verified:**
> - `main`: `de1b59050d3a8501672412e8e049f131a0d9e04e`
> - `feat/research-bot-verification`: `7c305d764956e1d9811dfa2877d307ad1f331568`
> - PR #37 (`feature/antigravity-ui-polish`): `0f44e6aeaf70a6f84d86f9a0d9750f38892a436a`
> - PR #38 (`feat/athena-native-engine-m0`): `eb104d776414e66fbf97e197c9a3adae21ea2160`
> - PR #39 (`feature/antigravity-phase2-research-team`): `cc257cb138ffbd6e23b36ca187fe1345c4186dc7`
> - PR #40 (`feat/athena-native-engine` M1): `0b1f0fec2fe420a94f0987c098399ecf3d6ee9a2`
> - PR #41 (`feature/antigravity-phase2.1-native-readiness`): `0d5aaa1ea40571aa863ad96070b4e737939bee6c`
> - Unmerged backend PRs inspected: PR #28 (Desktop Control), PR #29/#30 (FreeCAD API/GUI), PR #31 (Code Mode)

> **Environment Verification Boundary:** All visual and E2E verification in this session ran in headless Playwright Chromium (`151.0.7922.34`) against the real Node/Pi `runtime/server.ts` host on Linux x64 (`Node v24.22.3`). Native macOS/Windows Tauri shell execution and live Rust Native Desktop Bridge IPC remain **Blocked** pending Codex's M6 Tauri bridge and OS desktop runners.

## Status Legend

- **Not started** — Not yet implemented.
- **UI implemented** — Real interactive UI built with honest capability gating; backend/bridge pending.
- **Contract tested** — Verified by automated unit/DOM/contract tests against backend schemas.
- **Backend connected** — Wired to the active host RPC/SSE/session runtime (`legacy-pi` or `native`).
- **Integration tested** — Passed automated DOM integration and/or Playwright E2E tests.
- **Visually verified** — Rendered in Chromium across target viewports/themes and visually inspected.
- **Live verified** — Verified end-to-end against a real external service / native OS app.
- **Blocked** — Waiting on an external backend or OS/Tauri bridge dependency (reason documented).

## Milestone Progress

| Milestone | Scope | Current Status | Notes |
| --- | --- | --- | --- |
| U0 | Existing implementation audit & 36-surface status matrix | Integration tested | All baseline SHAs and PR #28–#41 contracts audited. |
| U1 | Centralized design tokens, Running/Review strip & Command Palette (`⌘K`) | Visually verified | Light & warm charcoal Dark tokens, Korean+Latin font stack, `ui/command-palette.js`. |
| U2 | Research Bot Studio, Persistent vs Subagent badges & Chat Markdown Export | Visually verified | Full Bot Studio schema editor, Bot Detail panel, leak-free `.md` export. |
| U3 | Research Inspector (`Team \| Flow \| Results \| Tools`) & DAG Timeline Switcher | Visually verified | Clean 4-tab bar, redundant secondary strip hidden, 10-surface capability-gated Tools. |
| U4 | Hyra 2.0 Research Workspace (Board, Experiments, Verification, Books) | Visually verified | `ui/hyra-workspace.js` linked to real `workspaceStore` tasks/artifacts/knowledge; M4 controls gated. |
| U5 | Paper Discovery & PaperOrchestra 10-Stage Studio with 3-Pane IDE | Visually verified | `ui/paper-studio.js` 10-stage pipeline, LaTeX vs PDF state, Crossref + M5 adapter matrix, full-width 3-pane toggle. |
| U6 | Computer Use, Engineering Apps, Browser & File Workspace Surfaces | Visually verified | `ui/surfaces.js` FreeCAD/SPICE/Python/MATLAB/Jupyter capability surface; zero fake screenshots. |
| U7 | Marketplace, Provider Engine Matrix, 5-Scope Memory & Research Scheduler | Visually verified | `ui/workspace-hub.js` with lazy rendering optimization; M2/M3/M6 capabilities disclosed honestly. |
| U8 | Native Rust Engine M1 Adapter Hardening & PR #41 Defect Fixes | Contract tested | Fixed missing `session_id`, project isolation, per-round usage dedupe, terminal tool settlement, full gap recovery, `<think>`/key redaction, authentic Rust NDJSON fixture. Live bridge **Blocked (M6)**. |
| U9 | Multi-Viewport Visual QA, Accessibility, Leak Audit & Full Regression | Visually verified | Verified at 1366×768, 1440×900, 1920×1080, 760px in Light & Dark modes; 0 console/page errors; 0 leaks on `Destroy`. |

## Feature Matrix (36 Product Surfaces)

| # | Surface / Feature | UI Status | Legacy Pi Backend | Native Rust Engine | Blocking / Dependency Notes |
| --- | --- | --- | --- | --- | --- |
| 1 | Start Screen & App Shell | Visually verified | Backend connected | Blocked (M6 Bridge) | Verified across 4 viewports + Light/Dark. |
| 2 | Project Creation & Rename | Integration tested | Backend connected | Blocked (M6) | Preserved via `workspaceStore`. |
| 3 | Project & Session Navigation + Running/Review | Visually verified | Backend connected | Blocked (M6) | Real task/approval counts in sidebar strip. |
| 4 | Main Collaborative Chat & `.md` Export | Visually verified | Backend connected | Contract tested (M1 v1) | Markdown/LaTeX/code/tables/copy/export verified. |
| 5 | Direct Bot Focus & Conversation | Visually verified | Backend pending (M3) | Blocked (M3) | Explicitly discloses display-focus-only until `mention_routing`. |
| 6 | Team Mode | Visually verified | Backend connected | Blocked (M3) | Disabled automatically on single-agent M1. |
| 7 | Autonomous Research Mode | Integration tested | Backend connected | Blocked (M4) | Disabled automatically on single-agent M1. |
| 8 | Bot Creation (Research Bot Studio) | Visually verified | Local preset only | Blocked (M3 `bot_registry`) | Full schema editor (role, instructions, model, reasoning, memory, permission, avatar). |
| 9 | Bot Configuration & Detail Panel | Visually verified | Role model settings | Blocked (M3) | Detail panel inside `Team` tab + Settings link. |
| 10 | `@mention` Input & Picker | Integration tested | Text insertion only | Blocked (M3 `mention_routing`) | Keyboard `@` search + `Enter` selection verified. |
| 11 | Model Picker & Reasoning Effort | Integration tested | Backend connected | Contract tested (M1 model) | Preserved via `chat-model-picker.js`. |
| 12 | Provider Management & Engine Support Matrix | Visually verified | Backend connected | Blocked (M1 Ollama only; M2+ rest) | Explicit Legacy vs Native M1 matrix + key masking. |
| 13 | File & Image Attachments | Integration tested | Backend connected | Blocked (M2+) | Preserved via `composer.js` & staging tests. |
| 14 | Team Inspector (`Team` tab) | Visually verified | Backend connected | Contract tested (Chief only) | Persistent vs Subagent tags + Bot Detail panel. |
| 15 | Flow DAG & Timeline (`Flow` tab) | Visually verified | Backend connected | Contract tested (single task/rounds) | Exact SVG edge geometry (<0.001px) + Timeline button. |
| 16 | Results Inspector (`Results` tab) | Visually verified | Backend connected | Contract tested (tool receipts only) | SHA-256 downloads gated strictly on publication receipts. |
| 17 | Tools Inspector (`Tools` tab) | Visually verified | Backend connected | Contract tested (`numeric_tool`) | 10-surface capability-gated directory. |
| 18 | Hyra 2.0 Research Board | Visually verified | Backend connected (tasks/artifacts) | Blocked (M4) | Overall→Mission→Worker tree + M4 controls gated. |
| 19 | Experiment Workspace & Comparison | Visually verified | Partial (CSV/RC artifacts) | Blocked (M4) | Real worker table; never fabricates trials. |
| 20 | Independent Verification UI | Visually verified | Backend connected (`feat/research-bot-verification`) | Blocked (M4) | Separates Author Self-Check from Independent Verifier. |
| 21 | Research Books (Obs/Verified/Conv/Methods/Evidence) | Visually verified | Connected to Knowledge records | Blocked (M4) | Search + 5 category filters + human approval note. |
| 22 | Paper Discovery (Crossref + M5 Matrix) | Visually verified | Backend connected (Crossref) | Blocked (M5) | Crossref active; M5 adapters explicitly marked pending. |
| 23 | Literature Workspace | Integration tested | Backend connected (source editions) | Blocked (M5) | Preserved via `manuscripts.js` + `project-graph.js`. |
| 24 | PaperOrchestra 10-Stage Pipeline | Visually verified | Backend connected (outline/write/review) | Blocked (M5) | 10 numbered stages linked to real run state. |
| 25 | Manuscript Editor (3-Pane IDE) | Visually verified | Backend connected | Blocked (M5) | Full-width 3-pane toggle + one-click return to chat. |
| 26 | PDF Preview & LaTeX State | Visually verified | Partial (export/typesetting) | Blocked (M5) | Explicitly distinguishes LaTeX source vs compiled PDF. |
| 27 | Browser Surface | Integration tested | Web links only | Blocked (M2/M6) | System URL launch separated from agent browsing. |
| 28 | Computer Use & Engineering Apps | Visually verified | Blocked (PR #28/#29/#30 unmerged) | Blocked (M6) | FreeCAD/SPICE/Python/MATLAB/Jupyter panel; disabled takeover controls. |
| 29 | File Workspace & Diff | Integration tested | Unavailable (`workspace_files` false) | Blocked (M2) | Honest capability disclosure + Knowledge/Artifacts links. |
| 30 | Marketplace | Visually verified | Partial (built-in + `extensions.js`) | Blocked (M2) | Installed/Available + category filter + Connected vs Installed split. |
| 31 | MCP Server Management | Integration tested | Backend connected | Blocked (M2) | Preserved via `extensions.js` + Marketplace cards. |
| 32 | Plugins Management | Integration tested | Backend connected | Blocked (M2) | Preserved via `extensions.js`. |
| 33 | Skills Management (`$skill`) | Integration tested | Backend connected | Blocked (M2) | Preserved via `extensions.js` + composer. |
| 34 | Memory & Knowledge 5-Scope Manager | Visually verified | Project Knowledge + History | Blocked (M3/M6) | Bot/Project/Books/Knowledge/History scopes separated. |
| 35 | Research Scheduler | Visually verified | Blocked (`scheduler` false) | Blocked (M6) | Local schedule preset CRUD + M6 headless service disclosure. |
| 36 | Settings, Command Palette (`⌘K`) & Light/Dark | Visually verified | Backend connected (local + host) | Contract tested | Zero leaks on `Destroy`; keyboard focus verified. |

## Codex Review P2 Resolutions & Final Visual Redesign (PR #42 Follow-up)

- **Commit `b67c56d`** — Resolved all 5 Codex Review P2 findings and the `browser-chat` CI regression (`ui/research-team.css` preserving `#ac-flow-nav` on `workbench`/`research`):
  1. `ui/hyra-workspace.js` & `ui/workspace-hub.js`: Switched Research Books & Knowledge counts to the real `AthenaKnowledge.getState().sources` schema (`title`, `description`, `text`, `kind`, `format`).
  2. `ui/paper-studio.js` & `ui/paper-studio.css`: Removed keyword and raw `.pdf` filename heuristics; stage completion now strictly requires `status === 'succeeded'` or explicit manuscript/publication receipts (`compiledPdfReceipt`, `publicationReceipt`, `producer === 'typesetter'`).
  3. `ui/settings.js` & `app.js`: Guarded `Cmd/Ctrl+K` while modal dialogs (Settings, Approval, Dialog) are active and suspended Settings' `focusin` focus trap cleanly whenever `root.dataset.commandPaletteOpen === 'true'`.
  4. `ui/workspace-hub.js`: Mounted `[data-awh-sched-form]` once and updated dynamic slots in place so live workspace snapshots never wipe user draft text or steal input focus.
  5. `app.js` & `ui/paper-studio.css`: Reset `manuscriptStudio` when closing the panel or switching sessions and scoped `.ac-conversation { display: none; }` strictly to `[data-panel-open="true"][data-side-view="research"][data-manuscript-studio="true"]`.
- **Commit `b3d4a65`** — Final commercial desktop redesign (`ui/redesign.css`, `ui/research-team.js`): neutral `#ffffff` canvas + `#f4f4f5` sidebar (Light) and `#161618` / `#111113` (Dark), high-contrast user message bubbles (`#232326` / `#2b2b30`) with legible translucent attachment chips, crisp desktop sans-serif typography, flat de-carded `Team` & `Tools` lists, `In Progress` / `Ready for Review` sidebar strip, and non-occluding bottom-right toast positioning.
- **Visual QA Evidence:** Archived in [`ui-evidence/visual-qa-report.md`](../../ui-evidence/visual-qa-report.md) (`before/`, `after/light/`, `after/dark/`, `recordings/athena-ui-walkthrough.webm`).

## Codex Backend Handoff Notes

1. **Native Desktop Bridge (M6):** `AthenaEngineAdapter.getBridgeStatus()` remains `backend_pending` until Tauri IPC exposes `create_session`, `submit_turn`, `cancel_run`, `replay_events(after_seq)`, and initial `engineKind: 'native-m1'` + `capabilities` + `activeModel` descriptor.
2. **PR #41 & PR #42 Defect Fixes Verified Against Rust M1 (`crates/athena-runtime/src/lib.rs`) & Real UI Stores:** Covered in `qa/native-engine-contract-test.cjs` (8/8 PASS) alongside the full 109/109 `integration-test.cjs`, 50/50 DOM suites, 115/115 unit/contract tests, and 15/15 Playwright `chat-browser-test.mjs`.
3. **Windows CI Failure (`desktop-windows-x64` — `tests/manager-research.test.ts:376:1`):** Full root-cause diagnosis and backend handoff recorded in [`docs/ui/windows-ci-backend-handoff.md`](./windows-ci-backend-handoff.md) (confirmed pure Node/WASI/Pi backend restart failure unrelated to PR #42 UI changes).

