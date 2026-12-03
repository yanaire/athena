//! Task-specific routing for the host's FreeCAD and KiCad integrations.
use super::{
    AutomationTier, ComputerUseError, ComputerUseRuntime, ControlState, ExecutionLadder,
    OperatorControl, WindowAdapter,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CadApplication {
    FreeCad,
    KiCad,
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
        self.ladder.selected()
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
        if self.application == CadApplication::FreeCad {
            super::dispatch::FreeCadTakeoverGuard::enter(self, &operator)?;
        }
        Ok((runtime, operator))
    }
}
