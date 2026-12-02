# Platform backend acceptance

Both backends are **UnverifiedOnLinuxHost / DisabledByDefault** pending verification on real Apple Silicon macOS and Windows x64 hosts, respectively. Linux rejects even explicit `NativeMode::HostAcceptance`. On matching hardware, an operator can select that mode to exercise the read-only probe.

The Rust adapter binds one process and window. A sibling helper supplies discovery and snapshots over a subprocess connection. Each snapshot pairs a window-frame digest with a bounded accessibility tree, element identities and window geometry. The bundled helpers support observation only. Input acceptance requires a separate dispatch implementation that revalidates the live target, geometry, risk and approval immediately before a single scoped event.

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

For each FreeCAD or KiCad operation and document, the trusted host determines availability and selects the first available tier in `OfficialApiOrMcp > CliOrSdk > ScriptAutomation > ComputerUse`. GUI binding requires the last tier to be selected.

The human retains `OperatorControl`. Takeover interrupts pending input and pauses automation. After human edits, recheck all four tiers. A higher tier takes over with the GUI paused. If none is available, recovery fails and the GUI stays paused. Resume the GUI only through operator control when computer use is still selected. Resume invalidates earlier grants, so the next action requires a fresh observation and matching approval. Snapshots expire at two seconds. Emergency stop remains latched until an explicit operator reset.

## Verified on Linux

| Check | Result |
| --- | --- |
| `native_computer_use` | 10/10 passed |
| `native_computer_use_backends` | 7/7 passed |
| `cargo fmt -p athena-tooling -- --check` | Passed |
| Cargo Clippy with `-D warnings` | Passed |
