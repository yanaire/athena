//! Lease- and approval-gated dispatch to one retained native window.
#![forbid(unsafe_code)]

use super::{
    bind_scope,
    cad_fallback::{CadApplication, CadFallback},
    control::Control,
    next_id, ActionOutcome, AppWindowScope, ApprovalGrant, ApprovedNativeInput, AutomationTier,
    ComputerUseError, DispatchError, EmergencyStop, ExecutionLadder, InputAction, LiveTarget,
    NativeSnapshot, NativeWindowHost, OperatorControl, SensitiveWindowGuard, WindowObservation,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio_util::sync::CancellationToken;

pub(super) fn window_control(app_id: &str, window_id: &str) -> EmergencyStop {
    type Windows = HashMap<(String, String), EmergencyStop>;
    static WINDOWS: LazyLock<Mutex<Windows>> = LazyLock::new(Mutex::default);
    let mut windows = WINDOWS.lock().expect("window registry poisoned");
    windows.retain(|_, stop| !stop.can_unbind());
    windows
        .entry((app_id.to_owned(), window_id.to_owned()))
        .or_insert_with(EmergencyStop::new)
        .clone()
}

/// Set by the trusted host when binding the window.
#[derive(Clone, Copy, Debug)]
pub struct DispatchConfig {
    pub lease_ttl: Duration,
    /// Minimum time between possibly delivered events on this window, across leases.
    pub min_interval: Duration,
}

impl Default for DispatchConfig {
    fn default() -> Self {
        Self {
            lease_ttl: Duration::from_secs(30),
            min_interval: Duration::from_millis(250),
        }
    }
}

#[derive(Default)]
pub(super) struct DispatchState {
    lease_id: Option<u64>,
    expires_at: Option<Instant>,
    // Preserve the issuing controller's interval even if the next lease changes policy.
    last_delivery: Option<(Instant, Duration)>,
    uncertain_receipt: Option<u64>,
    audit: Vec<DispatchAuditEntry>,
}

impl DispatchState {
    pub(super) fn revoke(&mut self) {
        self.lease_id = None;
        self.expires_at = None;
    }

    fn leased(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|expiry| now < expiry)
    }

    fn cooling_down(&self, now: Instant, min_interval: Duration) -> bool {
        self.last_delivery.is_some_and(|(last, interval)| {
            now.saturating_duration_since(last) < interval.max(min_interval)
        })
    }

    pub(super) fn can_unbind(&self) -> bool {
        let now = Instant::now();
        self.uncertain_receipt.is_none()
            && !self.leased(now)
            && !self.cooling_down(now, Duration::ZERO)
    }
}

/// Dropping a lease releases only its own reservation. Expired or revoked handles
/// cannot release the next holder's lease.
pub struct DispatchLease {
    id: u64,
    controller_id: u64,
    stop: EmergencyStop,
}

impl DispatchLease {
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for DispatchLease {
    fn drop(&mut self) {
        let mut control = self.stop.lock();
        if control.dispatch.lease_id == Some(self.id) {
            control.dispatch.revoke();
        }
    }
}

/// Immutable review evidence for one action. Its ID distinguishes even identical
/// frames and binds the grant to the retained action, target and issuing lease.
pub struct DispatchObservation {
    id: u64,
    digest: String,
    lease_id: u64,
    snapshot: NativeSnapshot,
    action: InputAction<f64>,
    pixel_action: InputAction,
    target: LiveTarget,
    consumed: bool,
}

impl DispatchObservation {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn observation(&self) -> &WindowObservation {
        self.snapshot.observation()
    }

    pub fn action(&self) -> &InputAction<f64> {
        &self.action
    }

    pub fn target(&self) -> &LiveTarget {
        &self.target
    }

    pub fn is_consumed(&self) -> bool {
        self.consumed
    }
}

/// Evidence for one attempt. Receipts omit input text, keys, pixels and element labels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DispatchReceipt {
    pub sequence: u64,
    pub lease_id: u64,
    pub observation_id: u64,
    pub observation_digest: String,
    pub approval_id: Option<u64>,
    pub outcome: ActionOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DispatchAuditEntry {
    pub timestamp: SystemTime,
    pub receipt: DispatchReceipt,
}

pub struct SafeDispatchController<H> {
    id: u64,
    host: H,
    scope: AppWindowScope,
    stop: EmergencyStop,
    config: DispatchConfig,
}

impl<H: NativeWindowHost> SafeDispatchController<H> {
    /// The trusted host supplies a pinned window provider. Binding installs no input hooks.
    pub fn bind(
        host: H,
        ladder: &ExecutionLadder,
        app_id: &str,
        window_id: &str,
        config: DispatchConfig,
    ) -> Result<(Self, OperatorControl), ComputerUseError> {
        let scope = bind_scope(ladder, app_id, window_id, || host.discover())?;
        if scope.sensitive_window_guard != SensitiveWindowGuard::Ordinary {
            return Err(ComputerUseError::ScopeMismatch);
        }
        if config.lease_ttl.is_zero() || config.min_interval.is_zero() {
            return Err(ComputerUseError::InvalidInput);
        }
        let stop = window_control(app_id, window_id);
        let operator = OperatorControl(stop.clone());
        Ok((
            Self {
                id: next_id(),
                host,
                scope,
                stop,
                config,
            },
            operator,
        ))
    }

    pub fn scope(&self) -> &AppWindowScope {
        &self.scope
    }

    pub fn acquire_lease(&self) -> Result<DispatchLease, ComputerUseError> {
        let mut control = self.stop.lock();
        control.active()?;
        let state = &mut control.dispatch;
        if state.uncertain_receipt.is_some() {
            return Err(ComputerUseError::LeaseRevoked);
        }
        let now = Instant::now();
        if state.leased(now) {
            return Err(ComputerUseError::LeaseBusy);
        }
        let expires_at = now
            .checked_add(self.config.lease_ttl)
            .ok_or(ComputerUseError::InvalidInput)?;
        let id = next_id();
        state.lease_id = Some(id);
        state.expires_at = Some(expires_at);
        Ok(DispatchLease {
            id,
            controller_id: self.id,
            stop: self.stop.clone(),
        })
    }

    fn check_lease(
        &self,
        control: &Control,
        lease: &DispatchLease,
    ) -> Result<Instant, ComputerUseError> {
        control.active()?;
        if lease.controller_id != self.id || control.dispatch.lease_id != Some(lease.id) {
            return Err(ComputerUseError::LeaseRevoked);
        }
        control
            .dispatch
            .expires_at
            .filter(|expiry| Instant::now() < *expiry)
            .ok_or(ComputerUseError::LeaseRevoked)
    }

    /// Capture and classify outside the stop gate. A callback or expiry during
    /// either operation invalidates the result before it can be issued for review.
    pub fn observe(
        &self,
        lease: &DispatchLease,
        action: &InputAction<f64>,
        cancel: &CancellationToken,
    ) -> Result<DispatchObservation, ComputerUseError> {
        let context = {
            let control = self.stop.lock();
            self.check_lease(&control, lease)?;
            control.begin(cancel)?
        };
        if self.host.discover_with_context(&context)? != self.scope {
            return Err(ComputerUseError::ScopeMismatch);
        }
        context.checkpoint()?;
        let start = Instant::now();
        let snapshot = self.host.snapshot(&self.scope, &context)?;
        snapshot.check_acquired_since(start)?;
        if snapshot.observation().screenshot.scope() != &self.scope {
            return Err(ComputerUseError::ScopeMismatch);
        }
        context.checkpoint()?;
        let pixel_action = snapshot.pixel_action(action)?;
        let target = self
            .host
            .classify_target(&self.scope, &pixel_action, &context)?;
        let digest = snapshot.observation().digest();
        let control = self.stop.lock();
        self.check_lease(&control, lease)?;
        context.checkpoint()?;
        snapshot.validate_target(&pixel_action, &target, Instant::now())?;
        Ok(DispatchObservation {
            id: next_id(),
            digest,
            lease_id: lease.id,
            snapshot,
            action: action.clone(),
            pixel_action,
            target,
            consumed: false,
        })
    }

    /// Spend the observation and grant on every attempt, including denials.
    /// The commit, uncertain-delivery latch, and audit append share the stop gate.
    pub fn dispatch(
        &mut self,
        lease: &DispatchLease,
        obs: &mut DispatchObservation,
        grant: Option<ApprovalGrant>,
        cancel: &CancellationToken,
    ) -> DispatchReceipt {
        let stop = self.stop.clone();
        let mut control = stop.lock();
        let sequence = next_id();
        let was_consumed = std::mem::replace(&mut obs.consumed, true);
        let result = (|| {
            let expires_at = self.check_lease(&control, lease)?;
            let context = control.begin(cancel)?;
            if obs.lease_id != lease.id {
                return Err(ComputerUseError::LeaseRevoked);
            }
            if was_consumed {
                return Err(ComputerUseError::ObservationConsumed);
            }
            obs.snapshot.check_fresh(Instant::now())?;
            let approval = grant.as_ref().ok_or(ComputerUseError::ApprovalRequired)?;
            if !approval.matches_dispatch(&context, obs) {
                return Err(ComputerUseError::ApprovalMismatch);
            }
            approval.level.authorize(&self.scope, obs.target.risk)?;
            if control
                .dispatch
                .cooling_down(Instant::now(), self.config.min_interval)
            {
                return Err(ComputerUseError::RateLimited);
            }
            let permit = ApprovedNativeInput {
                action: &obs.pixel_action,
                snapshot: &obs.snapshot,
                classified: &obs.target,
                context: &context,
                expires_at,
            };
            match self.host.dispatch(permit) {
                Err(DispatchError::Rejected(reason)) => Err(reason),
                result => {
                    control.dispatch.last_delivery =
                        Some((Instant::now(), self.config.min_interval));
                    if result == Err(DispatchError::Uncertain) {
                        control.dispatch.revoke();
                        control.dispatch.uncertain_receipt = Some(sequence);
                        Ok(ActionOutcome::DispatchUncertain)
                    } else {
                        Ok(ActionOutcome::Applied)
                    }
                }
            }
        })();
        let receipt = DispatchReceipt {
            sequence,
            lease_id: lease.id,
            observation_id: obs.id,
            observation_digest: obs.digest.clone(),
            approval_id: grant.as_ref().map(ApprovalGrant::id),
            outcome: result.unwrap_or_else(ActionOutcome::Denied),
        };
        control.dispatch.audit.push(DispatchAuditEntry {
            timestamp: SystemTime::now(),
            receipt: receipt.clone(),
        });
        receipt
    }

    pub fn audit(&self) -> Vec<DispatchAuditEntry> {
        self.stop.lock().dispatch.audit.clone()
    }
}

impl OperatorControl {
    /// The operator reviewed the ambiguous event identified by this audit sequence.
    /// A subsequent attempt still requires a new lease, capture and approval.
    pub fn review_uncertain_dispatch(&self, sequence: u64) -> Result<(), ComputerUseError> {
        let mut control = self.0.lock();
        if control.dispatch.uncertain_receipt != Some(sequence) {
            return Err(ComputerUseError::InvalidTransition);
        }
        control.dispatch.uncertain_receipt = None;
        Ok(())
    }
}

/// Operator-side FreeCAD routing. Entering GUI fallback invalidates every lease
/// and grant issued before the switch, including those held by another binding.
pub struct FreeCadTakeoverGuard<'a> {
    fallback: &'a CadFallback,
    operator: &'a OperatorControl,
}

impl<'a> FreeCadTakeoverGuard<'a> {
    pub fn enter(
        fallback: &'a CadFallback,
        operator: &'a OperatorControl,
    ) -> Result<Self, ComputerUseError> {
        if fallback.application != CadApplication::FreeCad {
            return Err(ComputerUseError::ScopeMismatch);
        }
        if fallback.selected() != AutomationTier::ComputerUse {
            return Err(ComputerUseError::HigherTierSelected);
        }
        operator.enter_gui_fallback()?;
        Ok(Self { fallback, operator })
    }

    pub fn take_over(&self) -> Result<(), ComputerUseError> {
        self.operator.take_over()
    }

    pub fn recover(&self, available: &[AutomationTier]) -> Result<CadFallback, ComputerUseError> {
        self.fallback.recover(self.operator, available)
    }
}
