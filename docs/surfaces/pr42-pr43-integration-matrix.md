# PR #42 & PR #43 Common Files Integration Matrix

> Requirement #16: Compare PR #42 and PR #43 common changed files and work on a dedicated integration branch (`feat/athena-surfaces-integration`). Never merge directly into `main`.

## Branch Lineage

| Reference | Commit SHA | Role |
|---|---|---|
| `origin/main` | `de1b59050d3a8501672412e8e049f131a0d9e04e` | Repository base (untouched) |
| Merge-base (PR #42 ∩ PR #43) | `0d5aaa1ea40571aa863ad96070b4e737939bee6c` | Shared ancestor (PR #41 Native Engine UI Readiness) |
| PR #43 (`origin/feat/athena-core-native-complete`) | `65e7e30037e0e888f3868f49f8c5530b70f530ff` | Native Rust Engine & Desktop Tauri frontend integration |
| PR #42 (`feature/athena-complete-product-ui`) | `5631c019c5d4af9faa3e4d5faf1f2f446be666f9` | Complete Product UI (Cursor + Grok Bot redesign, U0–U9, visual QA) |
| Integration merge base (`feat/athena-surfaces-integration`) | `70e12e627e7fd9b43042314f5ca062f7487b2353` | Clean merge of PR #43 + PR #42 before Athena Surfaces commits |

## 1. Direct Divergent Overlap (8 files changed on both sides since `0d5aaa1e`)

| File | Conflict? | Resolution on `feat/athena-surfaces-integration` |
|---|---|---|
| `athena-backend-handoff/athena-codex-ui/build.py` | **Yes** | Preserved PR #43 `--native` / `--check-native` Tauri frontend bundling AND PR #42 full CSS/JS module list; extended both `JS_FILES` and `NATIVE_SCRIPTS` with the Athena Surfaces modules. |
| `athena-backend-handoff/athena-codex-ui/ui/engine-adapter.js` | **Yes** | Kept PR #43 canonical native contract identifiers (`invalid_identity`, `stopped`, native Tauri IPC transport detection) together with PR #42 UI readiness hooks. |
| `athena-backend-handoff/athena-codex-ui/ui/research-team.js` | **Yes** | Preserved PR #42 Bot Studio / direct-chat / team coordination UI while aligning engine-capability checks with PR #43 `engine-adapter.js`. |
| `athena-backend-handoff/athena-codex-ui/athena-preview.html` | **Yes** | Regenerated deterministically via `python3 build.py` (and `src-tauri/frontend/*` via `build.py --native`). |
| `athena-backend-handoff/athena-codex-ui/app.html` | Clean auto-merge | Retained PR #42 Research Inspector (`Team \| Flow \| Results \| Tools`) and PR #43 native hooks; added `#ac-surface-workspace-slot` inside `#ac-research-panel`. |
| `athena-backend-handoff/athena-codex-ui/qa/native-engine-contract-test.cjs` | Clean auto-merge | Aligned assertions with PR #43 canonical `'invalid_identity'` and `'stopped'` contract values. |
| `athena-backend-handoff/athena-codex-ui/ui/conversation-stream.js` | Clean auto-merge | Preserved PR #42 multi-bot attribution & clean activity fold; added verified Inline Surface cards (`asr-inline-strip`) on completed runs. |
| `athena-backend-handoff/athena-codex-ui/ui/surfaces.js` | Clean auto-merge | Preserved HYRA 2.0 & PaperOrchestra dedicated studios; routed generated result inspection to the shared Surface Workspace. |

## 2. Full Shared Footprint Relative to `origin/main` (34 files)

Both PR #42 and PR #43 evolved from PR #41 (`0d5aaa1e`), giving 34 common modified files relative to `origin/main` (`de1b5905`):

### Frontend & QA (18 files)
1. `athena-backend-handoff/athena-codex-ui/app.html` — reconciled (see §1)
2. `athena-backend-handoff/athena-codex-ui/app.js` — PR #42 product shell preserved + PR #43 native bridge compatibility + Athena Surfaces store/workspace wiring
3. `athena-backend-handoff/athena-codex-ui/athena-preview.html` — deterministically rebuilt via `build.py`
4. `athena-backend-handoff/athena-codex-ui/build.py` — reconciled (see §1)
5. `athena-backend-handoff/athena-codex-ui/motion/composer.js` — PR #42 composer preserved cleanly
6. `athena-backend-handoff/athena-codex-ui/qa/mission-browser-test.mjs` — identical from shared base `0d5aaa1e`
7. `athena-backend-handoff/athena-codex-ui/qa/native-engine-contract-test.cjs` — reconciled (see §1)
8. `athena-backend-handoff/athena-codex-ui/qa/ui-polish-test.cjs` — PR #42 UI polish assertions verified passing
9. `athena-backend-handoff/athena-codex-ui/ui/conversation-stream.js` — reconciled (see §1)
10. `athena-backend-handoff/athena-codex-ui/ui/engine-adapter.js` — reconciled (see §1)
11. `athena-backend-handoff/athena-codex-ui/ui/markdown.js` — PR #42 KaTeX/code/table rendering preserved
12. `athena-backend-handoff/athena-codex-ui/ui/polish.css` — PR #42 Cursor+Grok design tokens preserved
13. `athena-backend-handoff/athena-codex-ui/ui/research-board.css` — PR #42 inspector styling preserved
14. `athena-backend-handoff/athena-codex-ui/ui/research-flow.js` — PR #42 flow view preserved
15. `athena-backend-handoff/athena-codex-ui/ui/research-team.css` — PR #42 sidebar/team styling preserved
16. `athena-backend-handoff/athena-codex-ui/ui/research-team.js` — reconciled (see §1)
17. `athena-backend-handoff/athena-codex-ui/ui/settings.js` — PR #42 settings/marketplace modal preserved
18. `athena-backend-handoff/athena-codex-ui/ui/surfaces.js` — reconciled (see §1)

### Documentation, Runtime & Backend Tests (16 files — shared via `0d5aaa1e`, unmodified on PR #42)
19. `docs/phase2.1-native-engine-ui-readiness.md`
20. `docs/phase2-research-team-backend-contract.md`
21. `docs/research-workflow.md`
22. `runtime/agent-tools.ts`
23. `runtime/experiment-mission.ts`
24. `runtime/manager.ts`
25. `runtime/mcp-registry.ts`
26. `runtime/papers.ts`
27. `runtime/research-continuation.ts`
28. `runtime/research.ts`
29. `runtime/server.ts`
30. `runtime/storage.ts`
31. `tests/manager-extensions.test.ts`
32. `tests/manager-research.test.ts`
33. `tests/research-autonomy.test.ts`
34. `tests/research.test.ts`
