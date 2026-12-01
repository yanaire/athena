# Athena v0.0.1 Unified Integration, Engineering & Release Acceptance Report

This report records the original integration candidate. See the [installation guide](../installation.md) for the v0.2.0 desktop targets.

> Branch: `integration/athena-unified-engineering-desktop`
> Target Version: `0.0.1`
> Target Platforms: macOS Apple Silicon (`aarch64-apple-darwin`), macOS Intel (`x86_64-apple-darwin`), Windows x64 (`x86_64-pc-windows-msvc`); Linux x86_64 used as development and CI verification host.

## 1. Baseline & Integrated Branches / PRs

| Reference | SHA | Role / Integration Disposition |
|---|---|---|
| `origin/main` | `de1b59050d3a8501672412e8e049f131a0d9e04e` | Repository base (**untouched — never merged directly into `main`**) |
| PR #42 (`feature/athena-complete-product-ui`) | `5631c019c5d4af9faa3e4d5faf1f2f446be666f9` | Included as ancestor of PR #44 (confirmed via `git merge-base --is-ancestor`) |
| PR #43 (`feat/athena-core-native-complete`) | `65e7e30037e0e888f3868f49f8c5530b70f530ff` | Included as ancestor of PR #44 (confirmed via `git merge-base --is-ancestor`) |
| PR #44 (`feat/athena-native-release-integration`) | `2c271c8ec74c593177d14ae9549e058fd711d194` | **Base of `integration/athena-unified-engineering-desktop`** (Bot-first UI + Native Rust Engine) |
| PR #45 (`feat/athena-engineering-ecosystem`) | `972bab6d7a512c0e42780d63289e558680a52d76` | **Merged cleanly (`0a16024`)**; 4 shared files (`native-engine-contract-test.cjs`, `desktop.rs`, `publication.rs`, `native.rs`) auto-merged with zero conflicts |
| Surfaces (`feat/athena-surfaces-integration`) | `e0a866b64e09f7362105dd9b078171f69bbe659f` | **Selectively ported** (not wholesale merged) to preserve PR #44's Bot-first branding & native desktop bridge; aligned to PR #45's 17-MIME `publication.rs` & 10 `SurfaceKind`s |

## 2. Defects Fixed

1. **Windows Native CI (`native-engine (windows-2022)`) Failure — `crates/athena-tooling/src/plugins/managed.rs:137`**:
   - Root cause: `let mut builder = fs::DirBuilder::new();` only called `builder.mode(0o700)` under `#[cfg(unix)]`, triggering `-D unused-mut` under `cargo clippy ... -- -D warnings` on Windows.
   - Fix (`0526e7e`): Platform-specific `#[cfg(unix)]` / `#[cfg(not(unix))]` `DirBuilder` binding with zero warning suppressions or Clippy relaxations. Audited all other `#[cfg(unix)]` blocks across `crates/` and `src-tauri/`.
2. **CodeQL & Linux EMG Candidate CI Gate Skipped on Non-#44 Branches**:
   - Root cause: `.github/workflows/verify.yml` gated `candidate-codeql` and Linux EMG candidate steps exclusively on `github.head_ref == 'feat/athena-native-release-integration'`.
   - Fix (`0526e7e`): Extended branch predicate to include `integration/athena-unified-engineering-desktop`, and added `naming-regression-test.cjs`, `surfaces-contract-test.cjs`, `mcp-app-live-server-test.mjs`, `native-engineering-surfaces-test.mjs`, and `surfaces-vertical-slice-test.mjs` to the `browser-chat` CI job.
3. **Engineering SDK IPCs Unwired in Desktop UI**:
   - PR #45 registered `native_engineering_{catalog,configure,status,submit,chat}` and `native_publication_figure` in `src-tauri`, but `ui/native-engineering.js` only invoked `engineering_run`.
   - Fix: Wired all 5 Engineering SDK IPCs into `ui/native-engineering.js`, `ui/native-results.js`, and `integrations/native-desktop.js`, connecting execution receipts and `SurfaceKind` descriptors directly into Athena Surfaces.
4. **Structured Filter Object Rendering (`[object Object]` in EMG Scientific Signal)**:
   - Real PR #45 `emg_features` emits structured `filter` objects (`{ family: "Butterworth", order: 4, highPassHz: 100, forwardBackward: true }`). Formatted cleanly as a full-width metadata line in `ui/engineering-renderers.js`.
5. **External MCP App CSP Domain Hardening (Requirement #10)**:
   - Upgraded `ui/mcp-app-host.js` so external server-requested `_meta.ui.csp` `connectDomains` / `resourceDomains` are **denied by default** unless explicitly admitted by `hostPolicy.allowedCspDomains`, plus theme sync (`ui/notifications/host-context-changed`), `ui/request-display-mode`, and dynamic `ui://` resource loading.

## 3. User-Facing Naming Audit (Requirement #5)

- **Requirement**: Zero user-facing exposure of `HYRA`, `HYRA 2.0`, `PaperOrchestra`, or `Paper Orchestra`. Keep internal module names/IDs where needed for compatibility; preserve `Team | Flow | Results | Tools` and `Research Plan`, `Experiments`, `Verification`, `Manuscript Progress`.
- **Automated Regression Guard**: `athena-backend-handoff/athena-codex-ui/qa/naming-regression-test.cjs` scans `app.html`, `src-tauri/frontend/native.html`, mounted `AthenaHyraWorkspace`, `AthenaPaperStudio`, `AthenaCommandPalette`, and all UI JS user-facing string literals. **3/3 PASS (0 leaks)**.

## 4. Engineering Plugin Support Matrix & Windows `unsupported` Root Cause (Requirement #7)

### Why New PR #45 Plugins Report `unsupported` on Windows x64
Inspection of `crates/athena-tooling/src/plugins/catalog.rs:114` and `crates/athena-tooling/src/plugins/process.rs:24-44` confirms:
- All 8 PR #45 manifests explicitly declare `platforms: ["linux", "macos"]`.
- `process.rs` relies on POSIX `PATH="/usr/bin:/bin"`, `#[cfg(unix)] command.process_group(0)`, and `rustix::process::kill_process_group(pid, Signal::KILL)` for child-tree termination, plus Linux `seccomp`/`prlimit` and macOS `sandbox-exec`. Windows Job Objects / AppContainer process policies are not yet implemented, so Windows honestly reports `unsupported` rather than executing unsandboxed local processes.

| Plugin / Engine | Linux x86_64 | macOS arm64 / Intel | Windows x64 | Status Classification |
|---|---|---|---|---|
| NumPy, SciPy, SymPy, Pandas, Polars, Matplotlib | PR #45 CLI receipts verified | `sandbox-exec` policy implemented; requires installed Python/wheels | `unsupported` (no Win Job Object policy) | Live verified (Linux CLI) / Implemented (macOS) / Unsupported (Win) |
| NeuroKit2, MNE, WFDB, NiBabel | PR #45 CLI receipts verified | `sandbox-exec` policy implemented | `unsupported` | Live verified (Linux CLI) / Unsupported (Win) |
| ngspice (AC/DC/Transient + Bode) | PR #45 CLI receipts verified (44.2) | `sandbox-exec` policy + legacy `engineering_run` | Legacy `engineering_run` available; SDK manifest `unsupported` | Live verified (Linux CLI) / Integration tested (UI) |
| KiCad (ERC/DRC) | PR #45 CLI receipts verified (9.0.2) | `sandbox-exec` policy implemented | `unsupported` | Live verified (Linux CLI) / Unsupported (Win) |
| FreeCAD / CadQuery | PR #45 CLI receipts verified (CQ 2.7.0, FC 1.0.0) | `sandbox-exec` policy + legacy `engineering_run` | Legacy `engineering_run` available; SDK manifest `unsupported` | Live verified (Linux CLI) / Integration tested (UI) |
| Gmsh + scikit-fem | PR #45 CLI receipts verified (Gmsh 4.15.0) | `sandbox-exec` policy implemented | `unsupported` | Live verified (Linux CLI) / Unsupported (Win) |
| scikit-learn + PyTorch CPU | PR #45 CLI receipts verified (x86_64 lock) | x86_64/arm64 lock pending macOS wheel check | `unsupported` | Live verified (Linux CLI) / Unsupported (Win) |
| MATLAB | Blocked (requires licensed MATLAB R2026a) | Blocked (license) | Blocked (license) | Blocked |

## 5. Athena Surfaces & 10 Engineering Renderers Status (Requirements #8 & #9)

| Priority | Surface Renderer | Real Input Schema Bound | Status |
|---|---|---|---|
| 1 | CSV / Data Table (`csv-statistics`, `data_table`) | `statistics.json`, arbitrary RFC-4180 CSV (`dc.csv`) | Live verified (Pi host E2E) & Integration tested (Native UI) |
| 2 | Scientific Chart (`chart`) | Verified SHA-256 PNG/SVG via `publication_figure` + `{ points, xMinimum, xMaximum }` | Contract & Integration tested |
| 3 | Scientific Signal (`scientific_signal`) | PR #45 `emg_features` + signal CSV (`RMS`, `peakHz`, channel/window selection → re-run) | Integration tested (Native UI + real PR #45 receipts) |
| 4 | Circuit / Bode Plot (`circuit`, `rc-step-response`) | PR #45 `rc-low-pass-bode.csv` + `ngspice/rc_analysis` + KiCad ERC/DRC + R/C re-sim | Integration tested (Native UI + real PR #45 receipts) |
| 5 | CAD / 3D (`cad3d`) | PR #45 `cadquery/drilled_block` (`dimensionsMm`, volume, STEP/STL, explicit **"3D preview only"** notice) | Integration tested (Native UI + real PR #45 receipts) |
| 6 | Mesh / Scientific Field (`mesh`, `scientific_field`) | PR #45 Gmsh `.msh` + scikit-fem `.vtu` XML (`NumberOfPoints`/`NumberOfCells`, 70 MPa stress) + heat CSV | Integration tested (Native UI + real PR #45 receipts) |
| 7 | Machine Learning Dashboard (`training_dashboard`) | PR #45 `iris-pytorch-training.csv` + `confusion.csv` + **Data Leakage Check** badge | Integration tested (Native UI + real PR #45 receipts) |
| 8 | Medical Imaging (`medical_imaging`) | PR #45 NiBabel NIfTI shape/slice stats + safe original `.nii` save | Contract tested |
| 9 | Paper / PDF / LaTeX | PR #44 verified SHA-256 `pdf-viewer.mjs` + Manuscript Progress editor | Integration tested (`native-pdf-browser-test.mjs`) |
| 10 | Notebook / Code / Fallback (`json`) | Safe escaped `<pre>` + SHA-256 receipt + Save original | Contract & Integration tested |

## 6. Large Dataset Storage Boundary (Requirement #11)

- `crates/athena-storage/src/publication.rs` retains its immutable **8 MiB SQLite BLOB cap** (`MAX_PUBLICATION_BYTES`) and **17 validated MIME types**. SQLite limits were intentionally **not** weakened.
- `crates/athena-core/src/surface.rs` defines and unit-tests `LargeDatasetReference::validate()` (`host_stream_range_only`, 64 KiB–16 MiB chunks, 64-hex SHA-256, same-project ≤8 MiB preview publication).
- **Separated Milestone (Honest Status — `Implemented` contract / `Blocked` live transport)**: Managed external Blob Store persistence, atomic chunked commit/GC/recovery, and Native Tauri IPC range-query streaming endpoints remain explicitly deferred to a dedicated storage milestone to avoid destabilizing v0.0.1 SQLite storage invariants.

## 7. Security Verification Matrix (Requirement #15)

| Security Boundary | Verification Evidence | Platform Caveat |
|---|---|---|
| Cross-project access & publication scope | Rust `athena-storage` tests (`publication.rs`, `engineering.rs`) + `LargeDatasetReference` cross-project preview rejection | Enforced in Rust storage on all OSes |
| Path traversal & symlink/hardlink escape | Rust `athena-storage` (`store.rs`, `migration.rs`) + `athena-tooling` (`analysis.rs`, `plugins/mod.rs`) | Unix `O_NOFOLLOW`/inode checks; Windows ACL helper verified on Windows CI |
| Untrusted Plugin execution & Command injection | Typed JSON schema validation + `env_clear()` + pinned SHA-256 executable verification + `DesktopApprover` | **Not a full OS VM sandbox**: Linux uses `seccomp`/`prlimit`/process groups (Landlock unavailable on dev kernel); macOS uses `sandbox-exec`; Windows plugins `unsupported` |
| Untrusted HTML / SVG & External iframe isolation | `AthenaSurfaceRenderer` rejects `<script>`/`on*`/`eval`; figures render via `<img>` (never inline SVG); `AthenaMcpAppHost` enforces `sandbox="allow-scripts"` (no `allow-same-origin`), deny-by-default CSP domain policy, verified in live Chromium (`parent=true, storage=true`) | Enforced in browser/WebView |
| Unauthorized tool calls & Stale approval | `AthenaMcpAppHost` Permission Broker blocks denied `tools/call` (0 server calls); Rust `engineering::configure` & `DesktopApprover` reject stale revisions and re-check active selection | Enforced in Rust + UI |
| Credential leakage & Package tampering | `history-secrets` (Gitleaks) + `http_mcp` secret-echo refusal + SHA-256 plugin/wheel locks + SHA-256 publication verification | Continuous CI gate |
| Cancellation & process cleanup | Rust `ProcessGroup` `SIGKILL` on drop (`process.rs`) + PR #45 12.4 ms SIGINT reaping + `integration-test.cjs` `Destroy` leak test | Unix process groups; Windows Job Object pending |

## 8. Native Rust Default Engine Switch Assessment (Requirement #16)

**Decision: MAINTAIN DUAL-ENGINE STRUCTURE (Pi default, Native Rust opt-in). DO NOT SWITCH DEFAULT YET.**

Blocking criteria preventing default switch for v0.0.1:
1. **Windows Engineering SDK Support**: All 8 PR #45 engineering plugins remain `unsupported` on Windows x64 pending Job Object/AppContainer isolation.
2. **Installed Desktop Acceptance for Unified Surface + Engineering Flows**: macOS Apple Silicon, macOS Intel, and Windows x64 installed-app manual/automated acceptance runs must pass on CI artifacts from this integrated revision (and macOS signing/notarization & Windows Authenticode signing remain unsigned preview builds).
3. **Full Legacy Data & Auth Migration Parity**: While `athena-storage/src/migration.rs` validates legacy SQLite keys/indexes/artifacts, seamless end-to-end provider OAuth/ChatGPT account migration and zero-regression rollback across real user profiles require dedicated soak testing before flipping the default engine.
