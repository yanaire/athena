# Research Bundle Product Integration (v0.4.0 M2)

This document describes how Athena's Reproducible Research Bundle format (`project.athena`, `athena-storage::research_bundle`) is connected to Athena Desktop's Native IPC (`src-tauri/src/native/research_bundle.rs`), Project UI (`ui/native-research-bundle.js`), and Workspace bridge (`ui/native-workspace-bridge.js`).

## 1. Phase 7 P2 Hardening — Directory-Anchored `openat` + `O_NOFOLLOW`

- In `crates/athena-storage/src/research_bundle.rs`, Unix file reads (`regular_file`) and staged writes (`stage_file`) walk one path component per syscall using `rustix::fs::{open, openat, mkdirat}` with `OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC` (plus `OFlags::NONBLOCK` on reads and `OFlags::CREATE | OFlags::EXCL` on staged writes) and validate `metadata().is_file()` on the opened file handle.
- This eliminates multi-component symlink-replacement TOCTOU windows during bundle export and staging while keeping Windows compilation clean and warning-free (`#[cfg(not(unix))]`).

## 2. Native IPC Commands (`src-tauri/src/native/research_bundle.rs`)

| Command | Purpose |
| --- | --- |
| `native_bundle_export_preview` | Scans the active project's publications, notebooks, receipts, and datasets under the selected `DatasetInclusionPolicy` (`RedistributableEmbed` vs `NonRedistributableDigestRef`), runs secret scanning, and returns counts, licenses, total bytes, and verdict. |
| `native_bundle_export` | Exports a sealed `project.athena` bundle into `DesktopStore::v040_project_dir(&project_id, "bundles")`, refusing export if any secret (API key, OAuth token, SSH credential, PEM key) is detected. |
| `native_bundle_import_preview` | Opens the native `.athena` picker, validates header, seal, entry digests, path safety, archive-bomb limits, and project ID conflict status against `DesktopStore` without mutating any project. |
| `native_bundle_import_atomic` | Requires explicit `ImportApproval` matching the previewed `bundle_sha256`, rejects overwriting existing projects, imports via crash-safe staging, registers the imported project and publications in `DesktopStore`, and returns the ready-to-open `importedProjectId`. |
| `native_bundle_verify_reproduction` | Evaluates numerical and digest reproduction of the imported project against its recorded `ReproductionManifest` and `NumericalTolerance`. |

## 3. UI & Verification

- **UI Controller**: `athena-backend-handoff/athena-codex-ui/ui/native-research-bundle.js` (`window.AthenaNativeResearchBundle`) mounted into the Project Explorer via `ui/native-workspace-bridge.js` for export preview, license-aware dataset policy selection, bundle export, import preview, explicit approval & atomic import, one-click reopen of imported projects, and reproduction verification display.
- **Rust Tests**:
  - `crates/athena-storage/tests/reproducible_research_bundle.rs`: storage-level bundle sealing, traversal/symlink/dirfd `openat`/`O_NOFOLLOW`, archive-bomb, secret exclusion, license refs, and `exit(86)` crash recovery.
  - `src-tauri/src/native/research_bundle.rs` (`native::research_bundle::tests`): end-to-end `DesktopStore` product round-trip, conflict rejection, secret blocking, interrupted import crash recovery (`exit(86)`), and cross-project isolation.
- **DOM / Contract QA**: `athena-backend-handoff/athena-codex-ui/qa/research-bundle-product-test.cjs` (pure Node + `linkedom`, CI-safe across Linux/macOS/Windows).
