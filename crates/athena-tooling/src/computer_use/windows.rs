//! UIA bounding rectangles and WGC frames use physical pixels. DPI scales local DIPs only.
use super::*;

pub fn geometry(
    width: u32,
    height: u32,
    physical_origin: (i32, i32),
    window_dpi: u32,
) -> Result<WindowGeometry, ComputerUseError> {
    WindowGeometry::new(
        Platform::Windows,
        width,
        height,
        (physical_origin.0.into(), physical_origin.1.into()),
        f64::from(window_dpi) / 96.0,
    )
}

/// Bind the bundled read-only UI Automation / Windows Graphics Capture probe.
pub fn bind_probe(
    mode: NativeMode,
    ladder: &ExecutionLadder,
    pid: u32,
    hwnd: u64,
) -> Result<(ComputerUseRuntime<impl WindowAdapter>, OperatorControl), ComputerUseError> {
    probe::bind(
        Platform::Windows,
        mode,
        ladder,
        pid,
        hwnd,
        "athena-uia-probe.exe",
    )
}
