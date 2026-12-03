//! Approval-gated, window-scoped computer use. This module supplies contracts and
//! a runtime. It installs no native input hooks and opens no desktop connections.
pub mod cad_fallback;
mod contracts;
mod control;
pub mod dispatch;
pub mod helper_protocol;
pub mod macos;
mod native;
mod observation;
mod probe;
pub mod windows;

pub use contracts::*;
pub use control::{
    ActionContext, ApprovalGrant, ApprovalLevel, ControlState, EmergencyStop, OperatorControl,
};
pub use native::NativeWindowHost as NativeBackend;
pub use native::*;
pub use observation::*;

use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use tokio_util::sync::CancellationToken;

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("computer use identifier space exhausted")
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum SensitiveWindowGuard {
    Ordinary,
    PasswordManager,
    BankingOrPayment,
    SystemSettings,
    Keychain,
    Unclassified,
}

/// Authoritative metadata returned by the adapter during discovery. The ID pair must
/// identify the same live window instance for the lifetime of a binding.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct AppWindowScope {
    pub app_id: String,
    pub window_id: String,
    pub title: String,
    pub sensitive_window_guard: SensitiveWindowGuard,
}

/// Coordinates are relative to the bound window. The observation runtime uses
/// screenshot pixels (u32). Native dispatch uses window-local logical units (f64).
/// Focus always means this window.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub enum InputAction<C = u32> {
    Click { x: C, y: C },
    TypeText(String),
    KeyChord(Vec<String>),
    Scroll { dx: i32, dy: i32 },
    Focus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
pub enum ActionRisk {
    Ordinary,
    FileDeletion,
    PrivilegeEscalation,
    CheckoutOrPayment,
    Unclassified,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum ComputerUseError {
    TierUnavailable,
    HigherTierSelected,
    MissingJustification,
    WindowUnavailable,
    ScopeMismatch,
    InvalidCapture,
    InvalidInput,
    StaleObservation,
    ElementChanged,
    GeometryChanged,
    UnsupportedHost,
    BackendDisabled,
    UnverifiedOnLinuxHost,
    UnverifiedOnHost,
    LeaseBusy,
    LeaseRevoked,
    ObservationConsumed,
    TargetOccluded,
    RateLimited,
    ApprovalRequired,
    ApprovalMismatch,
    HumanApprovalRequired,
    HumanTakeover,
    EmergencyStopped,
    InvalidTransition,
    ControlInterrupted,
    Cancelled,
    AdapterFailure,
    HelperProtocol,
    HelperTimeout,
}

impl std::fmt::Display for ComputerUseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ComputerUseError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchError {
    Rejected(ComputerUseError),
    /// The event may have reached the window. Retrying requires new operator review.
    Uncertain,
}

/// Trusted platform boundary. Implementations must address the bound window directly,
/// reject global shortcuts/events and refuse stale or reused window identities. Never
/// deliver input to whichever application happens to be foreground.
///
/// Discovery classifies sensitive windows before capture. Classification of input uses
/// the actual control, focus and app semantics; use Unclassified for unknown effects.
/// The runtime never accepts a caller's assertion that a window or action is ordinary.
pub trait WindowAdapter {
    fn resolve(&self, app_id: &str, window_id: &str) -> Result<AppWindowScope, ComputerUseError>;
    fn resolve_with_context(
        &self,
        app_id: &str,
        window_id: &str,
        context: &ActionContext,
    ) -> Result<AppWindowScope, ComputerUseError> {
        context.checkpoint()?;
        self.resolve(app_id, window_id)
    }
    /// Capture just this window, including its accessibility subtree. Fail closed if
    /// the live scope (including sensitivity) has changed.
    fn capture(
        &self,
        scope: &AppWindowScope,
        context: &ActionContext,
    ) -> Result<WindowObservation, ComputerUseError>;
    fn classify(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        pre: &WindowObservation,
        context: &ActionContext,
    ) -> Result<ActionRisk, ComputerUseError>;
    /// Commit one bounded, synchronous input event. Revalidate the live scope and
    /// classified target against the supplied snapshot at the point of injection.
    /// Check cancellation immediately before the effect. Never queue later input,
    /// wait for rendering, or call back into operator controls under the dispatch gate.
    fn dispatch(
        &mut self,
        scope: &AppWindowScope,
        action: &InputAction,
        pre: &WindowObservation,
        context: &ActionContext,
    ) -> Result<(), DispatchError>;
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum ActionOutcome {
    Denied(ComputerUseError),
    Applied,
    AppliedWithoutPostObservation(ComputerUseError),
    DispatchUncertain,
}

/// Entries are append-only in a runtime and exposed by shared reference. Missing digests
/// mean that evidence was unavailable or the runtime was forbidden to capture it.
#[derive(Debug, Serialize)]
pub struct ActionReceipt {
    pub action_id: u64,
    pub scope: AppWindowScope,
    pub pre_observation_digest: Option<String>,
    pub post_observation_digest: Option<String>,
    pub approval_id: Option<u64>,
    pub outcome: ActionOutcome,
    pub timestamp: SystemTime,
}

pub struct ComputerUseRuntime<A> {
    adapter: A,
    scope: AppWindowScope,
    stop: EmergencyStop,
    receipts: Vec<ActionReceipt>,
}

fn bind_scope(
    ladder: &ExecutionLadder,
    app_id: &str,
    window_id: &str,
    resolve: impl FnOnce() -> Result<AppWindowScope, ComputerUseError>,
) -> Result<AppWindowScope, ComputerUseError> {
    if ladder.execution_tier() != AutomationTier::ComputerUse {
        return Err(ComputerUseError::HigherTierSelected);
    }
    if app_id.trim().is_empty() || window_id.trim().is_empty() {
        return Err(ComputerUseError::WindowUnavailable);
    }
    let scope = resolve()?;
    if scope.app_id != app_id || scope.window_id != window_id {
        return Err(ComputerUseError::ScopeMismatch);
    }
    Ok(scope)
}

impl<A: WindowAdapter> ComputerUseRuntime<A> {
    pub fn bind(
        adapter: A,
        ladder: &ExecutionLadder,
        app_id: &str,
        window_id: &str,
    ) -> Result<(Self, OperatorControl), ComputerUseError> {
        Self::bind_with_control(adapter, ladder, app_id, window_id, EmergencyStop::new)
    }

    fn bind_with_control(
        adapter: A,
        ladder: &ExecutionLadder,
        app_id: &str,
        window_id: &str,
        control: impl FnOnce() -> EmergencyStop,
    ) -> Result<(Self, OperatorControl), ComputerUseError> {
        let scope = bind_scope(ladder, app_id, window_id, || {
            adapter.resolve(app_id, window_id)
        })?;
        let stop = control();
        let operator = OperatorControl(stop.clone());
        Ok((
            Self {
                adapter,
                scope,
                stop,
                receipts: Vec::new(),
            },
            operator,
        ))
    }

    pub fn scope(&self) -> &AppWindowScope {
        &self.scope
    }
    pub fn state(&self) -> ControlState {
        self.stop.state()
    }
    pub fn receipts(&self) -> &[ActionReceipt] {
        &self.receipts
    }

    fn capture(&self, context: &ActionContext) -> Result<WindowObservation, ComputerUseError> {
        self.stop.while_active(context, || ())?;
        if self
            .adapter
            .resolve_with_context(&self.scope.app_id, &self.scope.window_id, context)?
            != self.scope
        {
            return Err(ComputerUseError::ScopeMismatch);
        }
        context.checkpoint()?;
        let observation = self.adapter.capture(&self.scope, context)?;
        if observation.screenshot.scope() != &self.scope {
            return Err(ComputerUseError::ScopeMismatch);
        }
        self.stop.while_active(context, || observation)
    }

    pub fn observe(
        &self,
        grant: Option<ApprovalGrant>,
        cancel: &CancellationToken,
    ) -> Result<WindowObservation, ComputerUseError> {
        let context = self.stop.begin(cancel)?;
        if let Some(grant) = grant {
            if !grant.matches(&context, &self.scope, None) {
                return Err(ComputerUseError::ApprovalMismatch);
            }
        } else if self.scope.sensitive_window_guard != SensitiveWindowGuard::Ordinary {
            return Err(ComputerUseError::HumanApprovalRequired);
        }
        self.capture(&context)
    }

    /// Consume the grant even when the attempt is denied. The receipt never contains typed
    /// text, keystrokes, screenshots or accessibility labels.
    pub fn execute(
        &mut self,
        action: &InputAction,
        grant: Option<ApprovalGrant>,
        cancel: &CancellationToken,
    ) -> &ActionReceipt {
        let mut receipt = ActionReceipt {
            action_id: next_id(),
            scope: self.scope.clone(),
            pre_observation_digest: None,
            post_observation_digest: None,
            approval_id: grant.as_ref().map(ApprovalGrant::id),
            outcome: ActionOutcome::Applied,
            timestamp: SystemTime::now(),
        };
        let result = self.try_input(action, grant.as_ref(), cancel, &mut receipt);
        receipt.outcome = result.unwrap_or_else(ActionOutcome::Denied);
        self.receipts.push(receipt);
        self.receipts.last().expect("receipt just appended")
    }

    fn try_input(
        &mut self,
        action: &InputAction,
        grant: Option<&ApprovalGrant>,
        cancel: &CancellationToken,
        receipt: &mut ActionReceipt,
    ) -> Result<ActionOutcome, ComputerUseError> {
        let context = self.stop.begin(cancel)?;
        let grant = grant.ok_or(ComputerUseError::ApprovalRequired)?;
        if !grant.matches(&context, &self.scope, Some(action)) {
            return Err(ComputerUseError::ApprovalMismatch);
        }
        if self.scope.sensitive_window_guard != SensitiveWindowGuard::Ordinary
            && grant.level == ApprovalLevel::Standard
        {
            return Err(ComputerUseError::HumanApprovalRequired);
        }
        let pre = self.capture(&context)?;
        receipt.pre_observation_digest = Some(pre.digest());
        if let InputAction::Click { x, y } = action {
            if *x >= pre.screenshot.width || *y >= pre.screenshot.height {
                return Err(ComputerUseError::InvalidInput);
            }
        }
        let risk = self.adapter.classify(&self.scope, action, &pre, &context)?;
        grant.level.authorize(&self.scope, risk)?;

        let dispatched = self.stop.while_active(&context, || {
            self.adapter.dispatch(&self.scope, action, &pre, &context)
        })?;
        if let Err(DispatchError::Rejected(reason)) = dispatched {
            return Err(reason);
        }
        let post = self
            .capture(&context)
            .map(|observation| observation.digest());
        let outcome = match (dispatched, &post) {
            (Err(DispatchError::Uncertain), _) => ActionOutcome::DispatchUncertain,
            (_, Err(error)) => ActionOutcome::AppliedWithoutPostObservation(*error),
            (_, Ok(_)) => ActionOutcome::Applied,
        };
        receipt.post_observation_digest = post.ok();
        Ok(outcome)
    }
}
