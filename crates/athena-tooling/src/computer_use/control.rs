use super::{
    dispatch::{DispatchObservation, DispatchState},
    helper_protocol::{HelperChild, Session},
    next_id, ActionRisk, AppWindowScope, ComputerUseError, InputAction, SensitiveWindowGuard,
};
use std::{
    process::Command,
    sync::{Arc, Mutex, MutexGuard, Weak},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlState {
    Running,
    HumanTakeover,
    Resumed,
    EmergencyStopped,
}

pub(super) struct Control {
    state: ControlState,
    epoch: Arc<CancellationToken>,
    pub(super) dispatch: DispatchState,
}

impl Control {
    pub(super) fn active(&self) -> Result<(), ComputerUseError> {
        match self.state {
            ControlState::Running | ControlState::Resumed => Ok(()),
            ControlState::HumanTakeover => Err(ComputerUseError::HumanTakeover),
            ControlState::EmergencyStopped => Err(ComputerUseError::EmergencyStopped),
        }
    }

    pub(super) fn begin(
        &self,
        cancel: &CancellationToken,
    ) -> Result<ActionContext, ComputerUseError> {
        self.active()?;
        let context = ActionContext {
            request: cancel.clone(),
            epoch: self.epoch.clone(),
        };
        context.checkpoint()?;
        Ok(context)
    }

    fn interrupt(&mut self) {
        self.dispatch.revoke();
        self.epoch.cancel();
    }
}

#[derive(Clone)]
pub struct EmergencyStop(Arc<WindowControl>);

struct WindowControl {
    control: Mutex<Control>,
    // Separate from the commit gate so stop can interrupt blocked helper I/O.
    // None latches the stop against opening another helper until operator reset.
    helpers: Mutex<Option<Vec<Weak<HelperChild>>>>,
}

impl EmergencyStop {
    pub(super) fn new() -> Self {
        Self(Arc::new(WindowControl {
            control: Mutex::new(Control {
                state: ControlState::Running,
                epoch: Arc::new(CancellationToken::new()),
                dispatch: DispatchState::default(),
            }),
            helpers: Mutex::new(Some(Vec::new())),
        }))
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Control> {
        self.0
            .control
            .lock()
            .expect("computer use control poisoned")
    }

    pub(super) fn spawn_helper(&self, command: Command) -> Result<Session, ComputerUseError> {
        let mut helpers = self.0.helpers.lock().expect("helper registry poisoned");
        let live = helpers.as_mut().ok_or(ComputerUseError::EmergencyStopped)?;
        live.retain(|child| child.strong_count() != 0);
        let session = Session::spawn(command)?;
        live.push(Arc::downgrade(&session.child));
        Ok(session)
    }

    pub(super) fn can_unbind(&self) -> bool {
        if Arc::strong_count(&self.0) != 1 {
            return false;
        }
        let control = self.lock();
        control.active().is_ok() && control.dispatch.can_unbind()
    }

    /// Can be signalled independently of the runtime while it is preparing an action.
    pub fn stop(&self) {
        let mut helpers = self.0.helpers.lock().expect("helper registry poisoned");
        for child in helpers
            .take()
            .into_iter()
            .flatten()
            .filter_map(|child| child.upgrade())
        {
            child.reap();
        }
        let mut control = self.lock();
        control.state = ControlState::EmergencyStopped;
        control.interrupt();
    }

    pub fn state(&self) -> ControlState {
        self.lock().state
    }

    pub(super) fn begin(
        &self,
        cancel: &CancellationToken,
    ) -> Result<ActionContext, ComputerUseError> {
        self.lock().begin(cancel)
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

impl ApprovalLevel {
    pub(super) fn authorize(
        self,
        scope: &AppWindowScope,
        risk: ActionRisk,
    ) -> Result<(), ComputerUseError> {
        match self {
            Self::Standard
                if scope.sensitive_window_guard == SensitiveWindowGuard::Ordinary
                    && risk == ActionRisk::Ordinary =>
            {
                Ok(())
            }
            Self::HumanConfirmed(reviewed) if reviewed == risk => Ok(()),
            _ => Err(ComputerUseError::HumanApprovalRequired),
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Operation {
    Observe,
    Input(InputAction),
    Dispatch { observation_id: u64, digest: String },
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

    pub(super) fn matches_dispatch(
        &self,
        context: &ActionContext,
        obs: &DispatchObservation,
    ) -> bool {
        Arc::ptr_eq(&self.epoch, &context.epoch)
            && self.scope == *obs.observation().screenshot.scope()
            && matches!(&self.operation, Operation::Dispatch { observation_id, digest }
                if *observation_id == obs.id() && digest == obs.digest())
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
        control.interrupt();
        Ok(())
    }

    /// Applying a CAD GUI fallback starts a new control epoch, even if a previous
    /// agent was already driving this document.
    pub(super) fn enter_gui_fallback(&self) -> Result<(), ComputerUseError> {
        let mut control = self.0.lock();
        control.active()?;
        control.interrupt();
        control.epoch = Arc::new(CancellationToken::new());
        Ok(())
    }

    pub fn resume(&self) -> Result<(), ComputerUseError> {
        self.recover(ControlState::HumanTakeover, ControlState::Resumed)
    }

    pub fn reset_emergency_stop(&self) -> Result<(), ComputerUseError> {
        let mut helpers = self.0 .0.helpers.lock().expect("helper registry poisoned");
        self.recover(ControlState::EmergencyStopped, ControlState::Running)?;
        *helpers = Some(Vec::new());
        Ok(())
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

    /// Review the action and target retained with this exact native observation.
    pub fn approve_dispatch(
        &self,
        obs: &DispatchObservation,
        level: ApprovalLevel,
    ) -> Result<ApprovalGrant, ComputerUseError> {
        self.grant(
            obs.observation().screenshot.scope(),
            Operation::Dispatch {
                observation_id: obs.id(),
                digest: obs.digest().to_owned(),
            },
            level,
        )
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
