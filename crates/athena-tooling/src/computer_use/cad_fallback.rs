//! Task-specific routing for the host's FreeCAD and KiCad integrations.
use super::{
    AutomationTier, ComputerUseError, ComputerUseRuntime, ControlState, ExecutionLadder,
    OperatorControl, WindowAdapter,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CadApplication {
    FreeCad,
    KiCad,
    SafeTestApp,
}

/// Availability is established by the trusted host for this operation and document.
/// Both CAD integrations exhaust the same ordered ladder, including after human edits.
#[derive(Debug)]
pub struct CadFallback {
    pub application: CadApplication,
    ladder: ExecutionLadder,
}

impl CadFallback {
    pub fn select(
        application: CadApplication,
        available: &[AutomationTier],
    ) -> Result<Self, ComputerUseError> {
        Ok(Self {
            application,
            ladder: ExecutionLadder::select(available, None)?,
        })
    }

    pub fn ladder(&self) -> &ExecutionLadder {
        &self.ladder
    }

    pub fn selected(&self) -> AutomationTier {
        self.ladder.execution_tier()
    }

    /// Re-probe task capabilities after the human edits the document. Leave the GUI
    /// paused if a higher tier can now finish the task or no tier is available.
    pub fn recover(
        &self,
        operator: &OperatorControl,
        available: &[AutomationTier],
    ) -> Result<Self, ComputerUseError> {
        if self.selected() != AutomationTier::ComputerUse
            || operator.emergency_stop().state() != ControlState::HumanTakeover
        {
            return Err(ComputerUseError::InvalidTransition);
        }
        let next = Self::select(self.application, available)?;
        if next.selected() == AutomationTier::ComputerUse {
            operator.resume()?;
        }
        Ok(next)
    }

    /// Keep the operator handle with the human. Takeover interrupts this runtime,
    /// resume invalidates previous grants, and execute captures the current window.
    pub fn bind<A: WindowAdapter>(
        &self,
        adapter: A,
        app_id: &str,
        window_id: &str,
    ) -> Result<(ComputerUseRuntime<A>, OperatorControl), ComputerUseError> {
        let (runtime, operator) = ComputerUseRuntime::bind_with_control(
            adapter,
            &self.ladder,
            app_id,
            window_id,
            || super::dispatch::window_control(app_id, window_id),
        )?;
        operator.enter_gui_fallback()?;
        Ok((runtime, operator))
    }
}

/// Accept a closed, positively wound CAD solid with the document's expected topology
/// and volume range (cubic model units). The receipt hashes the exact exported bytes.
pub fn verify_cad_stl_output(
    bytes: &[u8],
    expected_euler: i64,
    volume: std::ops::RangeInclusive<f64>,
) -> Result<crate::cad_mesh::MeshReport, athena_core::EngineError> {
    use crate::cad_mesh::{verify_stl_bytes, MeshLimits};
    let report = verify_stl_bytes(bytes, MeshLimits::default())?;
    if !report.watertight
        || report.euler_characteristic != expected_euler
        || !volume.start().is_finite()
        || !volume.end().is_finite()
        || !volume.contains(&report.signed_volume)
    {
        return Err(athena_core::EngineError::new(
            "cad_stl_mismatch",
            "STL does not match the expected closed solid, topology or volume.",
        ));
    }
    Ok(report)
}
