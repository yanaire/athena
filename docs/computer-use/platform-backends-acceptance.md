# Platform backend acceptance

Physical GUI acceptance is **pending** for both Apple Silicon macOS (AX / ScreenCaptureKit) and Windows x64 (UIA / Windows Graphics Capture). Both backends are `DisabledByDefault`. On Linux both report `UnverifiedOnLinuxHost` and reject physical sessions before spawning a helper. On matching hardware, an operator can select `NativeMode::HostAcceptance` to exercise the read-only probe. The bundled platform helpers reject `resolve` and `dispatch`, so physical input remains disabled.

## Helper protocol

`helper_protocol.rs` binds one PID and window to a helper over private stdin and stdout. Version 1 uses one LF-terminated JSON frame per message, capped at 1 MiB including the LF. Every reply must match the outstanding request ID and carry either the matching operation or a protocol-defined error. `discover` returns the window scope. `observe` returns a window-frame digest, bounded accessibility tree, element identities and window geometry.

For an approved action, the controller rechecks the live target and `dispatch` references the immediately preceding `resolve` ID and the same action. A malformed reply, timeout or cancelled exchange retires the session and reaps the child. Linux exercises this path with `simulated_helper.py`, which counts applied actions in an in-memory Safe Test App.

## Apple Silicon macOS checklist

- [ ] Build `ax_probe.swift` with the macOS SDK as `athena-ax-probe` beside the host executable. Check that default activation is disabled.
- [ ] In host acceptance mode, grant Accessibility and Screen Recording access. Bind a PID and CGWindowID. Confirm that AXUIElement nodes and the ScreenCaptureKit frame describe only that window, including when another window is in front.
- [ ] On a Retina display, check that window-local backing pixels map to top-left AX screen points using the backing scale and window origin. Repeat after moving the window.
- [ ] Verify capture fails closed for denied permissions, ambiguous window matches and a closed target. Check that a replacement element with the same label has a distinct retained AX identity.

## Windows x64 checklist

- [ ] Build `uia_probe.cpp` with the Windows SDK and C++/WinRT as `athena-uia-probe.exe` beside the host executable. Check that default activation is disabled.
- [ ] In host acceptance mode, bind a PID and HWND. Confirm that the UI Automation tree and Windows Graphics Capture frame describe only that window, including when another window is in front.
- [ ] At non-100% display scaling, compare UIA screen rectangles with frame pixels using the physical window origin. DPI scales window-local device-independent coordinates. Repeat after moving between displays.
- [ ] Verify capture fails closed for an HWND owned by another process, a closed target and unavailable capture. Check that replacing a control with an identically labelled control changes its UIA runtime ID.

## Pi-free CAD routing and operator recovery

For each FreeCAD or KiCad operation and document, the trusted host supplies the available tiers to `CadFallback::select` in `cad_fallback.rs`. It selects the first available tier in `OfficialApiOrMcp > CliOrSdk > ScriptAutomation > ComputerUse`. GUI binding requires the last tier to be selected.

The human retains `OperatorControl`. Takeover interrupts pending input and pauses automation. After human edits, recheck all four tiers. A higher tier takes over with the GUI paused. If none is available, recovery fails and the GUI stays paused. Resume the GUI only through operator control when computer use is still selected. Resume invalidates earlier grants, so the next action requires a fresh observation and matching approval. Snapshots expire at two seconds. Emergency stop remains latched until an explicit operator reset.

For an STL export, `cad_fallback.rs` provides `verify_cad_stl_output`. It calls `cad_mesh::verify_stl_bytes` with the default mesh limits and accepts a watertight mesh only when its Euler characteristic matches the document's expectation and its signed volume falls within the supplied finite, inclusive range (cubic model units). The returned `MeshReport` includes the SHA-256 digest of the exact exported bytes.

## Verified on Linux

| Check | Result |
| --- | --- |
| `native_computer_use` | 10/10 passed |
| `native_computer_use_backends` | 7/7 passed |
| `native_computer_use_dispatch` | 15/15 passed |
| `native_computer_use_helper_protocol` | 11/11 passed |
| `moonshot_cad_mesh_bench` | 8 passed, 1 ignored (release-only performance budget) |
| `cargo fmt --check` | Passed |
| `cargo clippy -p athena-tooling --all-targets -- -D warnings` | Passed on stable (1.100.0) and 1.99.1 |
