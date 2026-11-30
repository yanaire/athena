# Athena Desktop — Visual QA & Redesign Evidence Report

## Verification Metadata

| Field | Value |
| --- | --- |
| **Repository** | `yanaire/athena` |
| **Branch / PR** | `feature/athena-complete-product-ui` ([PR #42](https://github.com/yanaire/athena/pull/42)) |
| **Before Baseline SHA** | `f85411153284a41945f1405e70fba9a445c2d3ce` |
| **Defect Fix Commit SHA** | `b67c56d156436c8a48d0d2f60bb0ee090cfe0395` |
| **Final UI Redesign Commit SHA** | `b3d4a652b7224729d08398da237d5be0616bd96c` |
| **Runtime Host** | Real Node/Pi host (`runtime/server.ts`) with real MCP workers (`athena-measurements`, `athena-circuits`) |
| **Model Provider Disclosure** | Controlled compatible SSE provider fixture (`qa/chat-browser-fixture.mjs`); real external model reasoning and ChatGPT accounts are not tested here. |
| **Browser Engine** | Playwright `1.62.1` / Headless Chromium `151.0.7922.34` (`linux x64`, `Node v24.22.3`) |
| **Console / Page Errors** | `0` console errors, `0` uncaught page errors |
| **Verification Boundaries** | Native macOS/Windows Tauri binaries and Rust Native Desktop Bridge IPC (`M6`) were not executed on this Linux VM and remain explicitly disclosed as **Blocked / Backend Pending**. |

## Automated Regression Suite Results (Post-Redesign `b3d4a65`)

| Suite | Result | Details |
| --- | --- | --- |
| `npm run check` (`tsc --noEmit`) | **PASS** | Zero TypeScript errors |
| `qa/integration-test.cjs` | **109 / 109 PASS** | Includes Settings modal accessibility & `Destroy` zero-leak verification |
| `qa/` DOM Test Suites (`npm test`) | **50 / 50 PASS** | All layout, resize, surfaces, knowledge, settings, composer suites |
| Unit & Native Engine Contract Suites (9 files) | **115 / 115 PASS** | Includes real-store regression tests for all 5 PR #42 Codex Review P2 fixes |
| Official Playwright E2E (`qa/chat-browser-test.mjs`) | **15 / 15 PASS** | SHA-256 verified MCP downloads; DAG SVG edge error `< 0.00005px` at `1440px` & `760px` |
| `build.py` Idempotency | **PASS** | `athena-preview.html` (`1,912,608 bytes`) cleanly rebuilt with zero drift |

## Visual Defects Caught & Fixed During Iterative Visual QA

1. **User bubble attachment chip contrast:** `.ac-message-attachment` originally retained a `#f7f6ee` surface while inheriting light text inside the `#232326` dark user bubble → fixed to `rgba(255, 255, 255, 0.14)` with `1px solid rgba(255, 255, 255, 0.24)` border and `#f4f4f5` text.
2. **Assistant prose font fallback:** Root `font:` shorthand with CSS custom property caused assistant markdown paragraphs to fall back to serif in Linux Chromium → switched to explicit `font-family` / `font-size` / `line-height` declarations with `--ac-font-sans`.
3. **Toast overlap with composer footer & inspector tabs:** Moved `.ac-toast` from bottom-center (`bottom: 18px; left: 50%`) to bottom-right (`bottom: 16px; right: 20px`) so notifications never occlude the composer status footer or right inspector tabs.
4. **Residual warm-beige sub-surfaces:** Neutralized legacy beige surfaces across `.awv-*` (Artifacts provenance, tables, segmented switches), `.acs-*` (Device empty state & status pill), `.ac-pi-queue-controls`, `#ac-flow-nav`, and `.ast-nav` active tab in both Light and Dark modes.

## Evidence Catalog

### 1. Before Redesign Baseline (`ui-evidence/before/` — SHA `f854111`)

| File | Viewport | Theme | Screen |
| --- | --- | --- | --- |
| [`before/before-01-light-chat-team.png`](./before/before-01-light-chat-team.png) | `1440×900` | Light | Main collaborative chat & Team Inspector (pre-redesign beige wash) |
| [`before/before-02-hyra-workspace.png`](./before/before-02-hyra-workspace.png) | `1440×900` | Light | Hyra 2.0 Research Workspace (pre-redesign) |
| [`before/before-03-paper-studio.png`](./before/before-03-paper-studio.png) | `1440×900` | Light | PaperOrchestra 3-Pane Manuscript Studio (pre-redesign) |
| [`before/before-04-dark-dag.png`](./before/before-04-dark-dag.png) | `1440×900` | Dark | Flow DAG Inspector (pre-redesign dark mode) |

### 2. After Redesign — Light Mode (`ui-evidence/after/light/` — SHA `b3d4a65`)

| File | Viewport | Screen |
| --- | --- | --- |
| [`after/light/01-start-empty.png`](./after/light/01-start-empty.png) | `1440×900` | Initial Workspace / Start Screen |
| [`after/light/02-main-chat-team.png`](./after/light/02-main-chat-team.png) | `1440×900` | Main Collaborative Chat, Attachments & Team Inspector |
| [`after/light/03-direct-bot-focus.png`](./after/light/03-direct-bot-focus.png) | `1440×900` | Direct Bot Focus Banner & Selected Bot Detail Panel |
| [`after/light/04-flow-dag.png`](./after/light/04-flow-dag.png) | `1440×900` | Runtime Workflow DAG Inspector |
| [`after/light/05-results-artifacts.png`](./after/light/05-results-artifacts.png) | `1440×900` | Results & SHA-256 Verified Artifacts Inspector |
| [`after/light/06-tools-directory.png`](./after/light/06-tools-directory.png) | `1440×900` | Flat Capability-Gated Tools Directory |
| [`after/light/07-computer-use-surface.png`](./after/light/07-computer-use-surface.png) | `1440×900` | Computer Use & Engineering Apps Capability Surface |
| [`after/light/08-hyra-workspace.png`](./after/light/08-hyra-workspace.png) | `1440×900` | Hyra 2.0 Research Board (Experiments, Verification & Books verified) |
| [`after/light/09-paper-orchestra-3pane.png`](./after/light/09-paper-orchestra-3pane.png) | `1440×900` | PaperOrchestra 10-Stage Pipeline & 3-Pane Manuscript Studio |
| [`after/light/10-bot-studio-dialog.png`](./after/light/10-bot-studio-dialog.png) | `1440×900` | Research Bot Studio Preset Creation Dialog |
| [`after/light/11-settings-marketplace.png`](./after/light/11-settings-marketplace.png) | `1440×900` | Settings — Marketplace & Capabilities |
| [`after/light/12-command-palette-over-settings.png`](./after/light/12-command-palette-over-settings.png) | `1440×900` | Command Palette (`⌘K`) Focus & Navigation Verification |
| [`after/light/13-settings-providers.png`](./after/light/13-settings-providers.png) | `1440×900` | Settings — Models & Provider Engine Matrix |
| [`after/light/14-viewport-1366x768.png`](./after/light/14-viewport-1366x768.png) | `1366×768` | Standard Laptop Viewport Verification |
| [`after/light/15-viewport-1920x1080.png`](./after/light/15-viewport-1920x1080.png) | `1920×1080` | Wide Desktop Viewport Verification |
| [`after/light/16-viewport-narrow-760.png`](./after/light/16-viewport-narrow-760.png) | `760×820` | Narrow Responsive Split Viewport Verification |

### 3. After Redesign — Dark Mode (`ui-evidence/after/dark/` — SHA `b3d4a65`)

| File | Viewport | Screen |
| --- | --- | --- |
| [`after/dark/01-dark-chat-team.png`](./after/dark/01-dark-chat-team.png) | `1440×900` | Dark Mode — Collaborative Chat & Research Team Inspector |
| [`after/dark/02-dark-flow-dag.png`](./after/dark/02-dark-flow-dag.png) | `1440×900` | Dark Mode — Runtime Workflow DAG Inspector |
| [`after/dark/03-dark-hyra-workspace.png`](./after/dark/03-dark-hyra-workspace.png) | `1440×900` | Dark Mode — Hyra 2.0 Research Workspace |
| [`after/dark/04-dark-paper-studio.png`](./after/dark/04-dark-paper-studio.png) | `1440×900` | Dark Mode — PaperOrchestra 3-Pane Studio |
| [`after/dark/05-dark-tools-computer-use.png`](./after/dark/05-dark-tools-computer-use.png) | `1440×900` | Dark Mode — Computer Use & Engineering Apps Surface |
| [`after/dark/06-dark-settings-appearance.png`](./after/dark/06-dark-settings-appearance.png) | `1440×900` | Dark Mode — Settings & Appearance |
| [`after/dark/07-dark-viewport-1366x768.png`](./after/dark/07-dark-viewport-1366x768.png) | `1366×768` | Dark Mode — Standard Laptop Viewport |

### 4. Interactive Walkthrough Recording (`ui-evidence/recordings/`)

- [`recordings/athena-ui-walkthrough.webm`](./recordings/athena-ui-walkthrough.webm) (`1280×720`, `864 KB`) — Live Chromium recording traversing Research Team, Flow DAG, Command Palette → Hyra 2.0, PaperOrchestra Studio, and Settings Light → Dark theme switch.
