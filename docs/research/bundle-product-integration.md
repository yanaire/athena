# Research Bundle Product Integration (v0.4.0 M2)

This document describes how Athena's Reproducible Research Bundle format (`project.athena`, `athena-storage::research_bundle`) is connected to Athena Desktop's Native IPC (`src-tauri/src/native/research_bundle.rs`), Project UI (`ui/native-research-bundle.js`), and Workspace bridge (`ui/native-workspace-bridge.js`).

## 1. Phase 7 P2 Hardening — Directory-Anchored `openat` + `O_NOFOLLOW`

- In `crates/athena-storage/src/research_bundle.rs`, Unix file reads (`regular_file`) and staged writes (`stage_file`) walk one path component per syscall using `rustix::fs::{open, openat, mkdirat}` with `OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC` (plus `OFlags::NONBLOCK` on reads and `OFlags::CREATE | OFlags::EXCL` on staged writes) and validate `metadata().is_file()` on the opened file handle.
- Directory-relative opens prevent reads and staged file writes from following replaced path components on Unix. The Windows implementation checks ancestor directories and opens files with reparse-point protection.

## 2. Native IPC Commands (`src-tauri/src/native/research_bundle.rs`)

| Command | Purpose |
| --- | --- |
| `native_bundle_export_preview` | Scans the active project's publications, notebooks, receipts, and datasets under the selected `DatasetInclusionPolicy` (`RedistributableEmbed` vs `NonRedistributableDigestRef`), runs secret scanning, and returns counts, licenses, total bytes, and verdict. |
| `native_bundle_export` | Writes a sealed `project-<export UUID>.athena` in the selected project's bundle directory. Each export has a separate path, and supported credential markers block the export. |
| `native_bundle_import_preview` | Opens the native `.athena` picker, validates header, seal, entry digests, path safety, archive-bomb limits, and project ID conflict status against `DesktopStore` without mutating any project. |
| `native_bundle_import_atomic` | Requires explicit `ImportApproval` matching the previewed `bundle_sha256`, rejects overwriting existing projects, imports via crash-safe staging, registers the imported project and publications in `DesktopStore`, and returns the ready-to-open `importedProjectId`. |
| `native_bundle_restore_dataset` | Verifies an embedded edition's archive bytes and registers its pinned dataset ID, version, and recorded format in the selected project. |
| `native_bundle_verify_reproduction` | Lists archived inputs and expected outputs, then compares supplied metrics and newer publication editions against the imported manifest. |

## Rerun in the imported project

Record the expected numerical values in **Expected metrics (JSON)** when previewing the export. The preview and sealed bundle include those expectations.

1. Import the approved bundle, open the imported project, and choose **Inspect imported inputs and outputs** in the Research Bundle panel.
2. Use **Restore into dataset registry** for each embedded dataset you need. The archive stays intact, and a conflicting existing edition blocks restoration. Digest-only entries require separate acquisition. Older bundles without dataset format metadata restore the bytes and version with no recorded format.
3. Run the analysis using the normal notebook or tool controls and publish each output under its original name. Enter the new publication edition numbers and any observed metrics. The comparison checks recorded digests and numerical tolerances. Every supplied publication must be a distinct edition newer than the imported history for its name. The comparison uses supplied observations and neither launches code nor attests how that code ran.

Exports include validated plugin receipts and committed Engineering v2 receipts whose output pins match the export's publication editions. The exporter reads committed engineering records and leaves pending publication recovery to the engineering service.

## 3. UI & Verification

- **UI Controller**: `athena-backend-handoff/athena-codex-ui/ui/native-research-bundle.js` (`window.AthenaNativeResearchBundle`) mounted into the Project Explorer via `ui/native-workspace-bridge.js` for export preview, license-aware dataset policy selection, bundle export, import preview, explicit approval & atomic import, one-click reopen of imported projects, and reproduction verification display.
- **Rust Tests**:
  - `crates/athena-storage/tests/reproducible_research_bundle.rs`: storage-level bundle sealing, traversal/symlink/dirfd `openat`/`O_NOFOLLOW`, archive-bomb, secret exclusion, license refs, and `exit(86)` crash recovery.
  - `src-tauri/src/native/research_bundle.rs` (`native::research_bundle::tests`): end-to-end `DesktopStore` product round-trip, conflict rejection, secret blocking, interrupted import crash recovery (`exit(86)`), and cross-project isolation.
- **DOM / Contract QA**: `athena-backend-handoff/athena-codex-ui/qa/research-bundle-product-test.cjs` (pure Node + `linkedom`, CI-safe across Linux/macOS/Windows).
