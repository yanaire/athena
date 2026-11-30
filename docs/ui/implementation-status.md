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
> - Open feature PRs inspected (not merged to `main`): PR #28 (Desktop Control), PR #29/#30 (FreeCAD API/GUI), PR #31 (Code Mode)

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
| U0 | Existing implementation audit & baseline status | Integration tested | Baseline SHAs and PR #28–#41 contracts audited. |
| U1 | Design system tokens, App Shell & Command Palette (`⌘K`) | Not started | Planned next. |
| U2 | Research Team, Bot Studio & Collaborative Chat | Not started | Extends PR #39 `research-team.js` & `conversation-stream.js`. |
| U3 | Research Inspector (`Team \| Flow \| Results \| Tools`) & DAG | Not started | Extends `workflow-graph.js` & 4-tab inspector. |
| U4 | Hyra 2.0 Research Workspace (Board, Experiments, Verification, Books) | Not started | Integrates with `research-board.js` & `research-flow.js`. |
| U5 | Paper Discovery & PaperOrchestra 10-Stage Manuscript Studio | Not started | Extends `manuscripts.js` + 3-pane expanded layout. |
| U6 | Computer Use, Engineering Apps, Browser & File Workspace | Not started | Capability-gated surfaces in `surfaces.js`. |
| U7 | Marketplace, Provider Status Matrix, Bot Models, Memory & Scheduler | Not started | Extends `settings.js`, `extensions.js`, `knowledge.js`. |
| U8 | Native Rust Engine Adapter Hardening & PR #41 Defect Fixes | Not started | Fixes usage dedupe, missing `session_id`, cancel tool status, gap recovery, redaction. |
| U9 | Multi-viewport Visual QA, Accessibility, Performance & Regression | Not started | 1366×768, 1440×900, 1920×1080, 760px, Light & Dark. |

## Feature Matrix (36 Product Surfaces)

| # | Surface / Feature | UI Status | Legacy Pi Backend | Native Rust Engine | Blocking / Dependency Notes |
| --- | --- | --- | --- | --- | --- |
| 1 | Start Screen & App Shell | Visually verified | Backend connected | Blocked (M6 Tauri Bridge) | Will be refined in U1. |
| 2 | Project Creation & Rename | Integration tested | Backend connected | Blocked (M6) | Connected via `workspaceStore`. |
| 3 | Project & Session Navigation | Integration tested | Backend connected | Blocked (M6) | Adding Running/Review filters in U1. |
| 4 | Main Collaborative Chat | Visually verified | Backend connected | Contract tested (M1 v1) | Enhancing speaker attribution & export in U2. |
| 5 | Direct Bot Conversation / Focus | UI implemented | Backend pending (M3) | Blocked (M3) | Discloses display-focus-only until `mention_routing`. |
| 6 | Team Mode | UI implemented | Backend connected (delegation) | Blocked (M3) | Capability-gated off on M1. |
| 7 | Autonomous Research Mode | UI implemented | Backend connected (`researchWorkflow`) | Blocked (M4) | Capability-gated off on M1. |
| 8 | Bot Creation (Bot Studio) | UI implemented | Local preset only | Blocked (M3 `bot_registry`) | Expanding full schema editor in U2. |
| 9 | Bot Configuration & Model Binding | UI implemented | Role model settings | Blocked (M3) | Expanding in U2/U7. |
| 10 | `@mention` Input & Picker | Integration tested | Text insertion only | Blocked (M3 `mention_routing`) | Honest text-only indicator in U2. |
| 11 | Model Picker & Reasoning Effort | Integration tested | Backend connected | Contract tested (M1 model) | Preserved via `chat-model-picker.js`. |
| 12 | Provider Management & OAuth/Keys | Integration tested | Backend connected | Blocked (M1 Ollama only; M2+ rest) | Adding native/legacy support matrix in U7. |
| 13 | File & Image Attachments | Integration tested | Backend connected | Blocked (M2+) | Preserved via `composer.js`. |
| 14 | Team Inspector (`Team` tab) | Visually verified | Backend connected | Contract tested (Chief only) | Adding Bot detail drawer in U3. |
| 15 | Flow DAG (`Flow` tab) | Visually verified | Backend connected | Contract tested (single task/rounds) | Adding status filter & timeline toggle in U3. |
| 16 | Results Inspector (`Results` tab) | Visually verified | Backend connected | Contract tested (tool receipts only) | Enforcing receipt vs artifact boundary in U3. |
| 17 | Tools Inspector (`Tools` tab) | Visually verified | Backend connected | Contract tested (`numeric_tool`) | Expanding to 10 capability-gated surfaces in U3. |
| 18 | Hyra 2.0 Research Board | UI implemented | Backend connected (legacy board) | Blocked (M4) | Upgrading unified Hyra workspace in U4. |
| 19 | Experiment Workspace & Comparison | Not started | Partial (CSV/RC artifacts) | Blocked (M4) | Implementing in U4. |
| 20 | Independent Verification UI | UI implemented | Backend connected (`feat/research-bot-verification`) | Blocked (M4) | Enhancing self-check vs independent split in U4. |
| 21 | Research Books (Obs/Verified/Conv) | Not started | Partial (`Knowledge`) | Blocked (M4) | Implementing structured Books UI in U4. |
| 22 | Paper Discovery (Crossref + M5) | Integration tested | Backend connected (Crossref) | Blocked (M5) | Multi-source honesty panel in U5. |
| 23 | Literature Workspace | UI implemented | Backend connected (source editions) | Blocked (M5) | Enhancing in U5. |
| 24 | PaperOrchestra 10-Stage Pipeline | UI implemented | Backend connected (outline/write/review) | Blocked (M5) | Adding 10-stage progress tracker in U5. |
| 25 | Manuscript Editor (3-Pane IDE) | Integration tested | Backend connected | Blocked (M5) | Adding 3-pane expanded Studio in U5. |
| 26 | PDF Preview & LaTeX State | UI implemented | Partial (export/typesetting) | Blocked (M5) | Distinguishing LaTeX vs PDF compile in U5. |
| 27 | Browser Surface | Integration tested | Web links only | Blocked (M2/M6) | Separating system URL open vs agent browsing in U6. |
| 28 | Computer Use & Engineering Apps | UI implemented | Blocked (PR #28/#29/#30 unmerged) | Blocked (M6) | Building capability-gated surface in U6. |
| 29 | File Workspace & Diff | UI implemented | Unavailable (`workspace_files` false) | Blocked (M2) | Upgrading capability-gated tree/diff UI in U6. |
| 30 | Marketplace | UI implemented | Partial (`extensions.js`) | Blocked (M2) | Building unified Marketplace browser in U7. |
| 31 | MCP Server Management | Integration tested | Backend connected | Blocked (M2) | Preserved & surfaced in U7. |
| 32 | Plugins Management | Integration tested | Backend connected | Blocked (M2) | Preserved & surfaced in U7. |
| 33 | Skills Management (`$skill`) | Integration tested | Backend connected | Blocked (M2) | Preserved & surfaced in U7. |
| 34 | Memory & Knowledge Scope Manager | Integration tested | Project Knowledge only | Blocked (M3/M6) | Adding 5-scope manager in U7. |
| 35 | Research Scheduler | Not started | Blocked (`scheduler` false) | Blocked (M6) | Implementing local schedule preset UI in U7. |
| 36 | Settings & Appearance (Light/Dark) | Visually verified | Backend connected (local + host) | Contract tested | Adding Command Palette & Scheduler integration. |
