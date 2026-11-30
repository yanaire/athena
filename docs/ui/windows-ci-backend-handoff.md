# Windows CI Failure Investigation & Codex Backend Handoff

## Executive Summary

During PR #42 (`feature/athena-complete-product-ui`), the GitHub Actions workflow **`desktop-windows-x64`** failed on **1 out of 345 tests**, while **`apple-silicon`** passed (17m 51s) and **`history-secrets`** passed (11s).

- **Failed Workflow Run:** `46378517629` (Job `141711722734`, `desktop-windows-x64`)
- **Failed Test:** `tests/manager-research.test.ts:376:1` — `paper outlining, editorial revision, independent frozen reviews and exact exports survive restart`
- **Pass Rate:** `344 / 345` tests passed (`1` failed)
- **Root Cause Category:** Backend runtime / Pi manuscript edit persistence test on Windows (`runtime/` + `tests/`), **unrelated to UI/frontend changes in PR #42**.

## Observed CI Failure Detail

From GitHub Actions job `141711722734` (`desktop-windows-x64`):

```text
✖ paper outlining, editorial revision, independent frozen reviews and exact exports survive restart
  tests/manager-research.test.ts:376:1
  AssertionError [ERR_ASSERTION]: Expected values to be strictly equal:
  + actual - expected
  + 'failed'
  - 'changes_required'
  Message / failure reason: "Edit manuscript did not succeed."
```

## Proof of Zero Frontend Involvement

1. **Files modified by PR #42:** Strictly confined to `athena-backend-handoff/athena-codex-ui/**`, `docs/ui/**`, and `ui-evidence/**`. PR #42 did **not** modify any files in `runtime/`, `tests/`, `crates/`, or `scripts/`.
2. **Test execution path:** `tests/manager-research.test.ts` exercises the Node.js task manager, SQLite/store restart recovery, WASI workers, and Pi agent orchestration directly without mounting any browser DOM or loading `athena-preview.html` / `athena-codex-ui/ui/*`.
3. **Platform behavior:** The exact same test passed on `apple-silicon` (macOS runner) and on Linux (`Node v24.22.3`), and previously exhibited intermittent instability/timeouts on Windows runners starting from PR #39 (`tests/manager-research.test.ts:376` under `--test-concurrency=2`).

## Separate UI CI Failure (Fixed in PR #42)

By contrast, the **`browser-chat`** CI failure on PR #42 (`f854111`) **was** a UI regression:
- **Failure:** `athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs:129` timed out clicking `[data-flow-tab="results"]` because `ui/research-team.css` hid `#ac-flow-nav` on `data-side-view="workbench"`.
- **Resolution:** Fixed in commit `b67c56d` by restricting `#ac-flow-nav` hiding strictly to `team`, `tools`, `hyra`, `surface`, and `knowledge`, preserving `#ac-flow-nav` on `research` and `workbench`.
- **Verification:** `node athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs` verified **15/15 PASS** locally after the fix.

## Action Items for Codex / Backend Maintainers

1. Investigate why the manuscript edit step returns `"Edit manuscript did not succeed."` (`status: 'failed'` instead of `'changes_required'`) specifically on Windows (`desktop-windows-x64`) in `tests/manager-research.test.ts:376:1` (candidate areas: Windows file-lock/rename timing across SQLite/store restart, CRLF/path separator normalization in manuscript edit tool, or timeout under `--test-concurrency=2`).
2. Do not suppress or skip `tests/manager-research.test.ts:376` from frontend PRs; resolve in the backend runtime / test harness or as part of the Rust Native Engine migration.
