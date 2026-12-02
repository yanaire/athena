use super::{next_id, ActionRisk, AppWindowScope, ComputerUseError, InputAction};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlState {
    Running,
    HumanTakeover,
    Resumed,
    EmergencyStopped,
}

struct Control {
    state: ControlState,
    epoch: Arc<CancellationToken>,
}

impl Control {
    fn active(&self) -> Result<(), ComputerUseError> {
        match self.state {
            ControlState::Running | ControlState::Resumed => Ok(()),
            ControlState::HumanTakeover => Err(ComputerUseError::HumanTakeover),
            ControlState::EmergencyStopped => Err(ComputerUseError::EmergencyStopped),
        }
    }
}

#[derive(Clone)]
pub struct EmergencyStop(Arc<Mutex<Control>>);

impl EmergencyStop {
    pub(super) fn new() -> Self {
        Self(Arc::new(Mutex::new(Control {
            state: ControlState::Running,
            epoch: Arc::new(CancellationToken::new()),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Control> {
        self.0.lock().expect("computer use control poisoned")
    }

    /// Can be signalled independently of the runtime while it is preparing an action.
    pub fn stop(&self) {
        let mut control = self.lock();
        control.state = ControlState::EmergencyStopped;
        control.epoch.cancel();
    }

    pub fn state(&self) -> ControlState {
        self.lock().state
    }

    pub(super) fn begin(
        &self,
        cancel: &CancellationToken,
    ) -> Result<ActionContext, ComputerUseError> {
        let control = self.lock();
        control.active()?;
        let context = ActionContext {
            request: cancel.clone(),
            epoch: control.epoch.clone(),
        };
        context.checkpoint()?;
        Ok(context)
    }

    // Serialize a final, single window event with stop/takeover. Never hold this gate
    // while preparing, capturing evidence, or waiting for a GUI response.
    pub(super) fn while_active<T>(
        &self,
        context: &ActionContext,
        f: impl FnOnce() -> T,
    ) -> Result<T, ComputerUseError> {
        let control = self.lock();
        control.active()?;
        context.checkpoint()?;
        Ok(f())
    }
}

/// Passed through to adapter operations. Long-running preparation/capture must honor both tokens.
pub struct ActionContext {
    request: CancellationToken,
    epoch: Arc<CancellationToken>,
}

impl ActionContext {
    pub fn cancellation(&self) -> &CancellationToken {
        &self.request
    }
    pub fn interruption(&self) -> &CancellationToken {
        &self.epoch
    }
    pub fn checkpoint(&self) -> Result<(), ComputerUseError> {
        if self.request.is_cancelled() {
            return Err(ComputerUseError::Cancelled);
        }
        if self.epoch.is_cancelled() {
            return Err(ComputerUseError::ControlInterrupted);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalLevel {
    Standard,
    /// The human reviewed the exact operation, target (including its sensitivity), and effect.
    HumanConfirmed(ActionRisk),
}

#[derive(PartialEq, Eq)]
pub(super) enum Operation {
    Observe,
    Input(InputAction),
}

/// Non-cloneable, single-use capability issued by the trusted host. Never deserialize
/// an approval from a model or tool invocation.
pub struct ApprovalGrant {
    pub(super) id: u64,
    epoch: Arc<CancellationToken>,
    scope: AppWindowScope,
    operation: Operation,
    pub(super) level: ApprovalLevel,
}

impl ApprovalGrant {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn matches(
        &self,
        context: &ActionContext,
        scope: &AppWindowScope,
        action: Option<&InputAction>,
    ) -> bool {
        let operation_matches = match (&self.operation, action) {
            (Operation::Observe, None) => true,
            (Operation::Input(expected), Some(actual)) => expected == actual,
            _ => false,
        };
        Arc::ptr_eq(&self.epoch, &context.epoch) && self.scope == *scope && operation_matches
    }
}

/// Retain on the operator side of the trust boundary. The automation runner gets
/// the runtime and individual grants, never the authority to mint grants or reset a stop.
pub struct OperatorControl(pub(super) EmergencyStop);

impl OperatorControl {
    pub fn emergency_stop(&self) -> EmergencyStop {
        self.0.clone()
    }

    pub fn take_over(&self) -> Result<(), ComputerUseError> {
        let mut control = self.0.lock();
        control.active()?;
        control.state = ControlState::HumanTakeover;
        control.epoch.cancel();
        Ok(())
    }

    pub fn resume(&self) -> Result<(), ComputerUseError> {
        self.recover(ControlState::HumanTakeover, ControlState::Resumed)
    }

    pub fn reset_emergency_stop(&self) -> Result<(), ComputerUseError> {
        self.recover(ControlState::EmergencyStopped, ControlState::Running)
    }

    fn recover(&self, from: ControlState, to: ControlState) -> Result<(), ComputerUseError> {
        let mut control = self.0.lock();
        if control.state != from {
            return Err(ComputerUseError::InvalidTransition);
        }
        control.epoch = Arc::new(CancellationToken::new());
        control.state = to;
        Ok(())
    }

    pub fn approve_input(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        level: ApprovalLevel,
    ) -> Result<ApprovalGrant, ComputerUseError> {
        self.grant(scope, Operation::Input(action.clone()), level)
    }

    /// Called only after the human has approved reading this specific window.
    pub fn approve_observation(
        &self,
        scope: &AppWindowScope,
    ) -> Result<ApprovalGrant, ComputerUseError> {
        self.grant(
            scope,
            Operation::Observe,
            ApprovalLevel::HumanConfirmed(ActionRisk::Ordinary),
        )
    }

    fn grant(
        &self,
        scope: &AppWindowScope,
        operation: Operation,
        level: ApprovalLevel,
    ) -> Result<ApprovalGrant, ComputerUseError> {
        let control = self.0.lock();
        control.active()?;
        Ok(ApprovalGrant {
            id: next_id(),
            epoch: control.epoch.clone(),
            scope: scope.clone(),
            operation,
            level,
        })
    }
}
