# Athena UI Phase 2.1 — Native Engine Integration Readiness

This document records the frontend architecture changes, capability-gating rules, contract tests, Windows CI investigation, and remaining desktop bridge prerequisites for integrating Athena's Collaborative Research Team UI (PR #39) with the Rust Native Engine (PR #38 M0 / PR #40 M1).

> **Bridge Status:** The Tauri Native Desktop Bridge is **not yet connected** in this repository. This PR prepares the engine-neutral frontend adapter, capability gating, and contract tests without claiming live Native Engine connectivity or duplicating Codex's Rust backend implementation.

## 1. Engine-Neutral Frontend Adapter

`athena-backend-handoff/athena-codex-ui/ui/engine-adapter.js` introduces `window.AthenaEngineAdapter`, separating UI presentation from Pi-specific host assumptions:

- **`resolveCapabilities(source)`**: Normalizes host descriptors into an engine-neutral capability matrix (`engineKind`: `'legacy-pi' | 'native-m1' | 'disconnected'`).
  - Resolves the PR #40 approval alias (`decide_approval` wire token ↔ `decideApproval` UI flag).
  - Separates single-agent execution (`singleAgent`), multi-bot delegation (`multiBotDelegation`), `mentionRouting`, `botRegistry`, `steering`, `scheduler`, `persistentBotMemory`, `numericTool`, `mcp`, `plugins`, `skills`, `browserLinks`, `files`, `diff`, `device`, `computerUse`, and `codeMode`.
- **`createNativeV1Projector(options)`**: Stateful projector implementing the PR #40 `docs/native-engine/frontend-contract.md` M1 v1 NDJSON event contract:
  - Enforces `version === 1`, session scoping, `(dbId, session_id, seq)` idempotent deduplication, and contiguous sequence discipline (`needsReplayFrom` on gaps).
  - Records unknown `version` / `kind` values explicitly in `diagnostics` without crashing or fabricating state.
  - Projects all 11 v1 event kinds (`run.started`, `model.requested`, `model.text_delta`, `tool.started`, `tool.completed`, `tool.failed`, `model.turn_completed`, `run.completed`, `run.failed`, `run.cancelled`, `run.interrupted`).
  - Preserves honesty invariants:
    - Always attributes M1 runs to `chief` (`task_id === run_id`); never synthesizes specialist bot handoffs from text deltas, tool calls, or user `@mention` strings.
    - Correlates tool calls by `(run_id, round, id)` and stores structured tool receipts with `artifactHandle: null` (never fabricates downloadable artifacts without a publication receipt).
    - Leaves missing usage/price as `null` (never coerces unknown values to `0`).
    - Preserves partial streamed text and tool traces across `run.failed`, `run.cancelled`, and `run.interrupted`.

## 2. Capability-Driven UI Matrix

`athena-backend-handoff/athena-codex-ui/ui/research-team.js` consumes `AthenaEngineAdapter.resolveCapabilities(snapshot)` to gate UI controls strictly by advertised engine capabilities:

| UI Surface | `legacy-pi` (Current Node/Pi Host) | `native-m1` (Rust Native Engine M1) | `disconnected` (Preview) |
| --- | --- | --- | --- |
| Execution Mode Switcher | Single / Team / Autonomous selectable | Locked to `Single Agent`; `Team` & `Autonomous` disabled (`multi-agent required`) | Preview selection |
| Research Team Specialist Bots | Live status mapped from real delegated worker tasks | Honest `Single-agent mode (M1)` label; never inferred from task titles | Available / Local preset |
| Direct Bot Focus & `@mention` | Discloses *"Display focus only · Bot routing is not connected yet; prompts are handled by Chief."* until `mention_routing` is advertised | Same honest disclosure until `mention_routing` is advertised | Local preview disclosure |
| Tools Inspector (`Tools` tab) | Browser (`Web links only`), MCP/Plugins/Skills (`Connected`), Files/Device/Computer Use/Code Mode (`Unavailable` / `Not merged`) | `Numeric Statistics Tool` (`Enabled` + active model); MCP/Plugins/Skills/Browser/Files/Device/Computer Use/Code Mode marked `Unavailable on M1` (disabled) | Preview / Unavailable |
| Inspector Layout (`Team`/`Flow`/`Results`/`Tools`) | Preserved with drag resize, fullscreen expand, keyboard navigation, and light/dark theme parity | Identical layout and controls | Identical layout and controls |

## 3. Contract Test Coverage

`athena-backend-handoff/athena-codex-ui/qa/native-engine-contract-test.cjs` verifies:

1. Single-agent streaming (`run.started` → `model.requested` → `model.text_delta` → `model.turn_completed` → `run.completed`), Chief attribution, and `null` preservation for missing usage.
2. Tool call correlation by `(run_id, round, id)`, structured numeric statistics receipt storage, multi-round usage aggregation, and `artifactHandle === null` / `artifacts.length === 0`.
3. Partial text and tool trace preservation on `tool.failed`, `run.failed`, `run.cancelled`, and `run.interrupted`.
4. Cursor deduplication, sequence gap `needsReplayFrom` detection, wrong-session filtering, and explicit `diagnostics` for unknown `version`/`kind`.
5. Capability normalization across `legacy-pi` and `native-m1`, including `decide_approval` / `decideApproval` alias resolution.
6. `AthenaResearchTeam` DOM gating for M1 modes, tools, specialist attribution, and honest Direct Bot Focus messaging.

## 4. PR #39 Windows CI Investigation (`desktop-windows-x64`)

Investigated the single failing check on PR #39 (`gh pr checks 39`, run `46362810943`, job `141661580086`):

- **Passing checks on PR #39:** `apple-silicon` (PASS), `browser-chat` (PASS), `history-secrets` (PASS).
- **Failing test on Windows:** `tests/manager-research.test.ts:376:1` — `paper outlining, editorial revision, independent frozen reviews and exact exports survive restart` failed with `test timed out after 90000ms` (`ERR_TEST_FAILURE`), while all 344 other tests in the Windows run passed.
- **Root Cause & UI Impact Assessment:** **No UI impact.**
  - `tests/manager-research.test.ts` is a pure Node.js backend integration test exercising `TaskManager`, WASI, Pi SDK, and SQLite state restoration across restart; it does not import, load, or render any frontend files (`athena-backend-handoff/athena-codex-ui/`).
  - PR #39 did not modify `runtime/` or `tests/`.
  - The failure is a Windows CI runner timeout flake on a heavy multi-stage restart test under `--test-concurrency=2`.

## 5. Remaining Prerequisites for Live Native Desktop Bridge

Before claiming live Rust Native Engine connectivity in the desktop app, the following host/bridge pieces (tracked in Codex's native engine roadmap) are required:

1. **Tauri Native Bridge Transport**: Expose the M1 `athena-engine-cli` / Rust bridge session lifecycle (`create_session`, `submit_turn`, `cancel_run`, `replay_events(after_seq)`) and stream v1 NDJSON events into `AthenaEngineAdapter.createNativeV1Projector`.
2. **Engine Descriptor Handshake**: Emit `engineKind: 'native-m1'`, `capabilities: ['native_v1', 'numeric_tool', ...]`, and `activeModel` in the initial workspace snapshot so `resolveCapabilities` activates M1 gating automatically.
3. **Phase 2 Multi-Bot Contracts (M2+)**: `bot_registry`, `mention_routing`, `multi_bot_delegation`, `steer_run`, `scheduler`, `bot_memory`, and per-project `mcp` / `plugins` / `skills` grants (see `docs/phase2-research-team-backend-contract.md`).
