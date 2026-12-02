//! AX coordinates are top-left screen points. ScreenCaptureKit supplies backing pixels.
use super::*;

pub fn geometry(
    width: u32,
    height: u32,
    origin_points: (f64, f64),
    backing_scale: f64,
) -> Result<WindowGeometry, ComputerUseError> {
    WindowGeometry::new(Platform::MacOs, width, height, origin_points, backing_scale)
}

/// Bind the bundled read-only AXUIElement / ScreenCaptureKit probe. Host acceptance
/// requires an operator-built sibling executable and explicit system permissions.
pub fn bind_probe(
    mode: NativeMode,
    ladder: &ExecutionLadder,
    pid: u32,
    cg_window_id: u32,
) -> Result<(ComputerUseRuntime<impl WindowAdapter>, OperatorControl), ComputerUseError> {
    probe::bind(
        Platform::MacOs,
        mode,
        ladder,
        pid,
        cg_window_id.into(),
        "athena-ax-probe",
    )
}
