# Computer Use Independent Hardening & v0.4.0 M2 Compatibility Review (PR #64)

This document summarizes the Wave 7 independent hardening pass on `feat/native-computer-use-platform-backends` (Draft PR #64) and its compatibility boundary against Athena v0.4.0 M2 (`integration/athena-v0.4.0`, Draft PR #74).

## 1. Phase 7 P2 Fix & Protocol / Lifecycle Hardening

- **Bounded Outbound Frame Serialization (`crates/athena-tooling/src/computer_use/helper_protocol.rs`)**:
  - Replaced unbounded `serde_json::to_vec` serialization prior to size checks with a streaming bounded `std::io::Write` sink capped at `MAX_FRAME_BYTES` (1 MiB, including trailing `\n` and JSON escaping).
  - Unit & integration tests prove serialization aborts immediately at the 1 MiB ceiling without allocating the full oversized payload, and pre-transmission failures return `DispatchError::Rejected` (`!sent_to_worker`) rather than `DispatchError::Uncertain`.
- **Inbound Protocol & Process Lifecycle Hardening (`helper_protocol.rs`, `control.rs`, `native.rs`, `simulated_helper.py`)**:
  - Malformed, truncated, oversized, newline-less, or wrong-correlation-ID helper frames fail closed, retire the active session, and reap the helper child process.
  - Approval replay, wrong-target grants, expired/revoked leases, and stale observations deliver zero events.
  - Emergency stop / operator takeover / cancellation immediately kills and reaps in-flight helper subprocesses (verified via Linux `/proc/<pid>` + `waitpid` tests) and linearizes concurrent dispatch so actions never fire twice.
  - `simulated_helper.py` additionally rejects UTF-16 surrogate code points (`0xD800..=0xDFFF`) in input strings.

## 2. Compatibility Audit Against Athena v0.4.0 M2 (PR #74)

- **Strict Track Isolation**: PR #64 remains an independent Draft branch and is NOT merged into `integration/athena-v0.4.0` (PR #74).
- **Zero Dependency & Schema Drift**:
  - Zero changes to `Cargo.toml` / `Cargo.lock` (CycloneDX 1.5 SBOMs remain identical).
  - Zero changes to SQLite schema (`PRAGMA user_version = 1` untouched).
  - `#![forbid(unsafe_code)]` preserved across `crates/athena-tooling/src/computer_use/`.
- **Future Native IPC Readiness**: `athena_tooling::computer_use` remains self-contained and cleanly separable from `src-tauri/src/native/{notebook,plugin_sdk,compute,local_ai,engineering_v2,research_bundle}.rs`, ready for a future gated IPC track only after real macOS AX and Windows UIA host acceptance completes.

## 3. Honest Verification Matrix

| Surface / Backend | Default Policy | Current Verification Status |
| --- | --- | --- |
| Helper protocol framing, bounded outbound writer, approval/lease/stop/reap | Opt-in test harness only | **Verified on Ubuntu 24.04** (`simulated_helper.py` + `athena-tooling` tests) |
| KiCad / FreeCAD CAD-mesh STL verification fallback | Opt-in | **Verified on Ubuntu 24.04** (`moonshot_cad_mesh_bench` + STL topology check) |
| macOS Accessibility (`ax_probe.swift`) | `DisabledByDefault` | **Pending** real Apple Silicon hardware acceptance |
| Windows UI Automation (`uia_probe.cpp`) | `DisabledByDefault` | **Pending** real Windows 11 x64 hardware acceptance |
| Production Desktop Activation | `DisabledByDefault` | **Disabled** (fail-closed in both `Default` and `HostAcceptance` modes until real host verification) |
