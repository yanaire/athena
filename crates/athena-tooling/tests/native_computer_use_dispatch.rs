#![forbid(unsafe_code)]

use athena_tooling::computer_use::{
    cad_fallback::{CadApplication, CadFallback},
    dispatch::*,
    *,
};
use std::{
    sync::{Arc, Barrier, Mutex},
    thread,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

use ActionOutcome::{Applied, Denied, DispatchUncertain};
use ComputerUseError as Error;

struct Scene {
    live: LiveTarget,
    acquired: Option<Instant>,
    captures: usize,
    events: Vec<(InputAction, Option<MappedPoint>)>,
    delivery: Result<(), DispatchError>,
    on_classify: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Clone)]
struct Host(Arc<Mutex<Scene>>);

impl Host {
    fn new(window: &str) -> Self {
        let live = LiveTarget {
            scope: AppWindowScope {
                app_id: "test.freecad".into(),
                window_id: window.into(),
                title: "Document".into(),
                sensitive_window_guard: SensitiveWindowGuard::Ordinary,
            },
            geometry: macos::geometry(40, 20, (-10.0, 1.0), 2.0).unwrap(),
            identity: ElementIdentity::Ax(1),
            node: AccessibilityNode {
                role: "button".into(),
                label: "Private label".into(),
                bounds: Bounds {
                    x: 0,
                    y: 0,
                    width: 40,
                    height: 20,
                },
                actionable: true,
            },
            risk: ActionRisk::Ordinary,
            unobscured: true,
        };
        Self(Arc::new(Mutex::new(Scene {
            live,
            acquired: None,
            captures: 0,
            events: Vec::new(),
            delivery: Ok(()),
            on_classify: None,
        })))
    }

    fn bind(
        &self,
        config: DispatchConfig,
    ) -> Result<(SafeDispatchController<Self>, OperatorControl), Error> {
        let scope = self.discover()?;
        let ladder = ExecutionLadder::select(&[AutomationTier::ComputerUse], None)?;
        SafeDispatchController::bind(
            self.clone(),
            &ladder,
            &scope.app_id,
            &scope.window_id,
            config,
        )
    }
}

impl NativeWindowHost for Host {
    fn discover(&self) -> Result<AppWindowScope, Error> {
        Ok(self.0.lock().unwrap().live.scope.clone())
    }

    fn snapshot(&self, _: &AppWindowScope, ctx: &ActionContext) -> Result<NativeSnapshot, Error> {
        ctx.checkpoint()?;
        let mut scene = self.0.lock().unwrap();
        scene.captures += 1;
        let target = &scene.live;
        let observation = WindowObservation {
            screenshot: ScreenshotRef::from_capture(target.scope.clone(), 40, 20, b"frame")?,
            accessibility: AccessibilityTree::new(target.node.clone()),
        };
        NativeSnapshot::new(
            observation,
            vec![target.identity.clone()],
            target.geometry,
            scene.acquired.unwrap_or_else(Instant::now),
        )
    }

    fn classify_target(
        &self,
        _: &AppWindowScope,
        _: &InputAction,
        ctx: &ActionContext,
    ) -> Result<LiveTarget, Error> {
        ctx.checkpoint()?;
        let mut scene = self.0.lock().unwrap();
        if let Some(hook) = scene.on_classify.take() {
            hook();
        }
        Ok(scene.live.clone())
    }

    fn dispatch(&mut self, permit: ApprovedNativeInput<'_>) -> Result<(), DispatchError> {
        let mut scene = self.0.lock().unwrap();
        permit.commit(&scene.live.clone(), |action, point| {
            if !matches!(scene.delivery, Err(DispatchError::Rejected(_))) {
                scene.events.push((action.clone(), point));
            }
            scene.delivery
        })
    }
}

struct Fixture {
    host: Host,
    controller: SafeDispatchController<Host>,
    operator: OperatorControl,
    lease: DispatchLease,
    cancel: CancellationToken,
}

impl Fixture {
    fn new(window: &str) -> Self {
        Self::configured(window, DispatchConfig::default())
    }
    fn configured(window: &str, config: DispatchConfig) -> Self {
        let host = Host::new(window);
        let (controller, operator) = host.bind(config).unwrap();
        let lease = controller.acquire_lease().unwrap();
        Self {
            host,
            controller,
            operator,
            lease,
            cancel: CancellationToken::new(),
        }
    }
    fn observe(&self, action: InputAction<f64>) -> DispatchObservation {
        self.controller
            .observe(&self.lease, &action, &self.cancel)
            .unwrap()
    }
    fn send(&mut self, obs: &mut DispatchObservation, level: ApprovalLevel) -> DispatchReceipt {
        let grant = self.operator.approve_dispatch(obs, level).unwrap();
        self.controller
            .dispatch(&self.lease, obs, Some(grant), &self.cancel)
    }
}

#[test]
fn dispatch_maps_the_reviewed_click_and_audits_success_and_replay() {
    let mut f = Fixture::new("receipts");
    let click = InputAction::Click { x: 3.0, y: 2.5 };
    let mut obs = f.observe(click.clone());
    assert_eq!(obs.action(), &click);
    assert_eq!(obs.target().identity, ElementIdentity::Ax(1));
    assert_eq!(obs.digest(), obs.observation().digest());
    let grant = f
        .operator
        .approve_dispatch(&obs, ApprovalLevel::Standard)
        .unwrap();
    let id = grant.id();
    let first = f
        .controller
        .dispatch(&f.lease, &mut obs, Some(grant), &f.cancel);
    assert_eq!(first.outcome, Applied);
    assert_eq!(first.approval_id, Some(id));
    assert_eq!(
        (first.observation_id, first.lease_id),
        (obs.id(), f.lease.id())
    );
    assert_eq!(first.observation_digest, obs.digest());
    assert!(obs.is_consumed());
    let second = f.send(&mut obs, ApprovalLevel::Standard);
    assert_eq!(second.outcome, Denied(Error::ObservationConsumed));
    assert!(second.sequence > first.sequence);
    let audit = f.controller.audit();
    assert_eq!(
        audit.iter().map(|e| &e.receipt).collect::<Vec<_>>(),
        [&first, &second]
    );
    assert!(!serde_json::to_string(&audit)
        .unwrap()
        .contains("Private label"));
    assert_eq!(
        f.host.0.lock().unwrap().events,
        [(
            InputAction::Click { x: 6, y: 5 },
            Some(MappedPoint {
                window_logical: (3.0, 2.5),
                accessibility_screen: (-7.0, 3.5)
            })
        )]
    );
}

#[test]
fn concurrent_bindings_have_one_winner_per_window() {
    let host = Host::new("contended");
    let barrier = Arc::new(Barrier::new(2));
    let contenders: Vec<_> = (0..2)
        .map(|_| {
            let (controller, _) = host.bind(DispatchConfig::default()).unwrap();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                controller.acquire_lease()
            })
        })
        .collect();
    let results: Vec<_> = contenders.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(Error::LeaseBusy)))
            .count(),
        1
    );
    let other = Fixture::new("independent");
    assert!(other
        .controller
        .observe(&other.lease, &InputAction::Focus, &other.cancel)
        .is_ok());
    drop(results);
    assert!(host
        .bind(DispatchConfig::default())
        .unwrap()
        .0
        .acquire_lease()
        .is_ok());
}

#[test]
fn expiry_rejects_dispatch_and_old_handles_cannot_release_the_successor() {
    let mut f = Fixture::configured(
        "expired",
        DispatchConfig {
            lease_ttl: Duration::from_millis(100),
            ..DispatchConfig::default()
        },
    );
    let mut obs = f.observe(InputAction::Focus);
    thread::sleep(Duration::from_millis(110));
    assert_eq!(
        f.send(&mut obs, ApprovalLevel::Standard).outcome,
        Denied(Error::LeaseRevoked)
    );
    let (next, _) = f.host.bind(DispatchConfig::default()).unwrap();
    let lease = next.acquire_lease().unwrap();
    drop(f.lease);
    assert!(matches!(next.acquire_lease(), Err(Error::LeaseBusy)));
    assert!(next.observe(&lease, &InputAction::Focus, &f.cancel).is_ok());
    assert!(f.host.0.lock().unwrap().events.is_empty());
}

#[test]
fn observations_and_leases_cannot_cross_bindings_or_be_reused_on_a_new_lease() {
    let mut f = Fixture::new("owners");
    let mut obs = f.observe(InputAction::Focus);
    let (mut peer, _) = f.host.bind(DispatchConfig::default()).unwrap();
    assert!(matches!(
        peer.observe(&f.lease, &InputAction::Focus, &f.cancel),
        Err(Error::LeaseRevoked)
    ));
    let mut second = f.observe(InputAction::Focus);
    let grant = f
        .operator
        .approve_dispatch(&second, ApprovalLevel::Standard)
        .unwrap();
    assert_eq!(
        peer.dispatch(&f.lease, &mut second, Some(grant), &f.cancel)
            .outcome,
        Denied(Error::LeaseRevoked)
    );
    drop(f.lease);
    f.lease = f.controller.acquire_lease().unwrap();
    assert_eq!(
        f.send(&mut obs, ApprovalLevel::Standard).outcome,
        Denied(Error::LeaseRevoked)
    );
    assert_eq!(peer.audit(), f.controller.audit());
}

#[test]
fn capture_rejects_cached_frames_and_dispatch_rechecks_freshness_after_approval() {
    let mut f = Fixture::new("freshness");
    f.host.0.lock().unwrap().acquired = Some(Instant::now() - Duration::from_millis(1));
    assert!(matches!(
        f.controller
            .observe(&f.lease, &InputAction::Focus, &f.cancel),
        Err(Error::StaleObservation)
    ));
    f.host.0.lock().unwrap().acquired = None;
    let mut obs = f.observe(InputAction::Focus);
    let grant = f
        .operator
        .approve_dispatch(&obs, ApprovalLevel::Standard)
        .unwrap();
    thread::sleep(OBSERVATION_TTL);
    assert_eq!(
        f.controller
            .dispatch(&f.lease, &mut obs, Some(grant), &f.cancel)
            .outcome,
        Denied(Error::StaleObservation)
    );
    assert!(f.host.0.lock().unwrap().events.is_empty());
}

#[test]
fn commit_rechecks_geometry_identity_semantics_and_visibility() {
    let mut f = Fixture::new("target");
    let original = f.host.0.lock().unwrap().live.clone();
    for (i, error) in [
        Error::GeometryChanged,
        Error::ElementChanged,
        Error::ElementChanged,
        Error::ElementChanged,
        Error::TargetOccluded,
        Error::ScopeMismatch,
    ]
    .into_iter()
    .enumerate()
    {
        f.host.0.lock().unwrap().live = original.clone();
        let mut obs = f.observe(InputAction::Focus);
        {
            let mut scene = f.host.0.lock().unwrap();
            match i {
                0 => scene.live.geometry = macos::geometry(40, 20, (1.0, 2.0), 2.0).unwrap(),
                1 => scene.live.identity = ElementIdentity::Ax(2),
                2 => scene.live.node.label = "Replaced".into(),
                3 => scene.live.risk = ActionRisk::FileDeletion,
                4 => scene.live.unobscured = false,
                _ => scene.live.scope.sensitive_window_guard = SensitiveWindowGuard::Keychain,
            }
        }
        assert_eq!(
            f.send(&mut obs, ApprovalLevel::Standard).outcome,
            Denied(error)
        );
    }
    assert!(f.host.0.lock().unwrap().events.is_empty());
    assert_eq!(f.controller.audit().len(), 6);
}

#[test]
fn sensitive_discovery_and_obscured_or_invalid_observations_fail_before_dispatch() {
    let f = Fixture::new("protected");
    for guard in [
        SensitiveWindowGuard::PasswordManager,
        SensitiveWindowGuard::SystemSettings,
        SensitiveWindowGuard::BankingOrPayment,
        SensitiveWindowGuard::Keychain,
        SensitiveWindowGuard::Unclassified,
    ] {
        f.host.0.lock().unwrap().live.scope.sensitive_window_guard = guard;
        assert!(matches!(
            f.host.bind(DispatchConfig::default()),
            Err(Error::ScopeMismatch)
        ));
        assert!(matches!(
            f.controller
                .observe(&f.lease, &InputAction::Focus, &f.cancel),
            Err(Error::ScopeMismatch)
        ));
    }
    assert_eq!(f.host.0.lock().unwrap().captures, 0);
    f.host.0.lock().unwrap().live.scope.sensitive_window_guard = SensitiveWindowGuard::Ordinary;
    for x in [-1.0, 20.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            f.controller
                .observe(&f.lease, &InputAction::Click { x, y: 0.0 }, &f.cancel),
            Err(Error::InvalidInput)
        ));
    }
    f.host.0.lock().unwrap().live.unobscured = false;
    assert!(matches!(
        f.controller
            .observe(&f.lease, &InputAction::Focus, &f.cancel),
        Err(Error::TargetOccluded)
    ));
}

#[test]
fn missing_substituted_and_wrong_operation_grants_spend_the_observation() {
    let mut f = Fixture::new("approvals");
    let mut a = f.observe(InputAction::Focus);
    let mut b = f.observe(InputAction::TypeText("secret input".into()));
    assert_eq!(a.digest(), b.digest());
    assert_ne!(a.id(), b.id());
    let grant = f
        .operator
        .approve_dispatch(&a, ApprovalLevel::Standard)
        .unwrap();
    assert_eq!(
        f.controller
            .dispatch(&f.lease, &mut b, Some(grant), &f.cancel)
            .outcome,
        Denied(Error::ApprovalMismatch)
    );
    assert_eq!(
        f.controller
            .dispatch(&f.lease, &mut a, None, &f.cancel)
            .outcome,
        Denied(Error::ApprovalRequired)
    );
    assert_eq!(
        f.send(&mut a, ApprovalLevel::Standard).outcome,
        Denied(Error::ObservationConsumed)
    );
    let mut c = f.observe(InputAction::Focus);
    let grant = f
        .operator
        .approve_observation(f.controller.scope())
        .unwrap();
    assert_eq!(
        f.controller
            .dispatch(&f.lease, &mut c, Some(grant), &f.cancel)
            .outcome,
        Denied(Error::ApprovalMismatch)
    );
    assert!(!serde_json::to_string(&f.controller.audit())
        .unwrap()
        .contains("secret input"));
    assert!(f.host.0.lock().unwrap().events.is_empty());
}

#[test]
fn human_approval_must_match_the_classified_risk() {
    let mut f = Fixture::new("risk");
    f.host.0.lock().unwrap().live.risk = ActionRisk::FileDeletion;
    for level in [
        ApprovalLevel::Standard,
        ApprovalLevel::HumanConfirmed(ActionRisk::Ordinary),
    ] {
        let mut obs = f.observe(InputAction::Focus);
        assert_eq!(
            f.send(&mut obs, level).outcome,
            Denied(Error::HumanApprovalRequired)
        );
    }
    let mut obs = f.observe(InputAction::Focus);
    assert_eq!(
        f.send(
            &mut obs,
            ApprovalLevel::HumanConfirmed(ActionRisk::FileDeletion)
        )
        .outcome,
        Applied
    );
    assert_eq!(f.host.0.lock().unwrap().events.len(), 1);
}

#[test]
fn rate_limit_survives_release_and_rebinding_with_a_shorter_interval() {
    let mut f = Fixture::configured(
        "rate",
        DispatchConfig {
            min_interval: Duration::from_secs(30),
            ..DispatchConfig::default()
        },
    );
    let mut obs = f.observe(InputAction::Focus);
    assert_eq!(f.send(&mut obs, ApprovalLevel::Standard).outcome, Applied);
    let mut obs = f.observe(InputAction::Focus);
    assert_eq!(
        f.send(&mut obs, ApprovalLevel::Standard).outcome,
        Denied(Error::RateLimited)
    );
    let host = f.host.clone();
    drop(f);
    let (mut next, operator) = host.bind(DispatchConfig::default()).unwrap();
    let lease = next.acquire_lease().unwrap();
    let cancel = CancellationToken::new();
    let mut obs = next.observe(&lease, &InputAction::Focus, &cancel).unwrap();
    let grant = operator
        .approve_dispatch(&obs, ApprovalLevel::Standard)
        .unwrap();
    assert_eq!(
        next.dispatch(&lease, &mut obs, Some(grant), &cancel)
            .outcome,
        Denied(Error::RateLimited)
    );
    assert_eq!(host.0.lock().unwrap().events.len(), 1);
    assert_eq!(next.audit().len(), 3);
}

#[test]
fn takeover_and_emergency_stop_latch_across_bindings_and_revoke_old_leases() {
    let mut f = Fixture::new("interrupt");
    let (_, operator) = f.host.bind(DispatchConfig::default()).unwrap();
    for stopped in [Error::HumanTakeover, Error::EmergencyStopped] {
        let mut obs = f.observe(InputAction::Focus);
        let grant = f
            .operator
            .approve_dispatch(&obs, ApprovalLevel::Standard)
            .unwrap();
        if stopped == Error::HumanTakeover {
            operator.take_over().unwrap();
        } else {
            operator.emergency_stop().stop();
        }
        assert!(matches!(f.controller.acquire_lease(), Err(e) if e == stopped));
        assert_eq!(
            f.controller
                .dispatch(&f.lease, &mut obs, Some(grant), &f.cancel)
                .outcome,
            Denied(stopped)
        );
        if stopped == Error::HumanTakeover {
            operator.resume().unwrap();
        } else {
            operator.reset_emergency_stop().unwrap();
        }
        assert!(matches!(
            f.controller
                .observe(&f.lease, &InputAction::Focus, &f.cancel),
            Err(Error::LeaseRevoked)
        ));
        f.lease = f.controller.acquire_lease().unwrap();
    }
    assert!(f.host.0.lock().unwrap().events.is_empty());
}

#[test]
fn interrupted_preparation_and_cancelled_dispatch_cannot_issue_an_event() {
    let mut f = Fixture::new("preparation");
    let (_, operator) = f.host.bind(DispatchConfig::default()).unwrap();
    f.host.0.lock().unwrap().on_classify = Some(Box::new(move || operator.take_over().unwrap()));
    assert!(matches!(
        f.controller
            .observe(&f.lease, &InputAction::Focus, &f.cancel),
        Err(Error::HumanTakeover)
    ));
    f.operator.resume().unwrap();
    f.lease = f.controller.acquire_lease().unwrap();
    let mut obs = f.observe(InputAction::Focus);
    f.cancel.cancel();
    assert_eq!(
        f.send(&mut obs, ApprovalLevel::Standard).outcome,
        Denied(Error::Cancelled)
    );
    assert!(f.host.0.lock().unwrap().events.is_empty());
}

#[test]
fn uncertain_delivery_requires_review_of_that_receipt_even_after_reset_and_rebind() {
    let mut f = Fixture::new("uncertain");
    f.host.0.lock().unwrap().delivery = Err(DispatchError::Uncertain);
    let mut obs = f.observe(InputAction::Focus);
    let receipt = f.send(&mut obs, ApprovalLevel::Standard);
    assert_eq!(receipt.outcome, DispatchUncertain);
    assert!(matches!(
        f.controller.acquire_lease(),
        Err(Error::LeaseRevoked)
    ));
    assert_eq!(
        f.send(&mut obs, ApprovalLevel::Standard).outcome,
        Denied(Error::LeaseRevoked)
    );
    f.operator.emergency_stop().stop();
    f.operator.reset_emergency_stop().unwrap();
    let host = f.host.clone();
    drop(f);
    let (next, operator) = host.bind(DispatchConfig::default()).unwrap();
    assert!(matches!(next.acquire_lease(), Err(Error::LeaseRevoked)));
    assert_eq!(
        operator.review_uncertain_dispatch(receipt.sequence + 1),
        Err(Error::InvalidTransition)
    );
    assert!(matches!(next.acquire_lease(), Err(Error::LeaseRevoked)));
    operator
        .review_uncertain_dispatch(receipt.sequence)
        .unwrap();
    assert_eq!(
        operator.review_uncertain_dispatch(receipt.sequence),
        Err(Error::InvalidTransition)
    );
    assert!(next.acquire_lease().is_ok());
    assert_eq!(next.audit()[0].receipt, receipt);
    assert_eq!(host.0.lock().unwrap().events.len(), 1);
}

#[test]
fn definitive_backend_rejection_is_audited_and_allows_a_fresh_attempt() {
    let mut f = Fixture::new("rejected");
    f.host.0.lock().unwrap().delivery = Err(DispatchError::Rejected(Error::AdapterFailure));
    let mut obs = f.observe(InputAction::Focus);
    assert_eq!(
        f.send(&mut obs, ApprovalLevel::Standard).outcome,
        Denied(Error::AdapterFailure)
    );
    f.host.0.lock().unwrap().delivery = Ok(());
    let mut obs = f.observe(InputAction::Focus);
    assert_eq!(f.send(&mut obs, ApprovalLevel::Standard).outcome, Applied);
    let audit = f.controller.audit();
    assert_eq!(audit.len(), 2);
    assert!(audit[1].receipt.sequence > audit[0].receipt.sequence);
    assert_eq!(f.host.0.lock().unwrap().events.len(), 1);
}

struct CadWindow(AppWindowScope);
impl WindowAdapter for CadWindow {
    fn resolve(&self, _: &str, _: &str) -> Result<AppWindowScope, Error> {
        Ok(self.0.clone())
    }
    fn capture(&self, _: &AppWindowScope, _: &ActionContext) -> Result<WindowObservation, Error> {
        unreachable!()
    }
    fn classify(
        &self,
        _: &AppWindowScope,
        _: &InputAction,
        _: &WindowObservation,
        _: &ActionContext,
    ) -> Result<ActionRisk, Error> {
        unreachable!()
    }
    fn dispatch(
        &mut self,
        _: &AppWindowScope,
        _: &InputAction,
        _: &WindowObservation,
        _: &ActionContext,
    ) -> Result<(), DispatchError> {
        unreachable!()
    }
}

#[test]
fn freecad_gui_binding_revokes_inflight_work_and_recovery_reprobes_the_ladder() {
    use AutomationTier::*;
    let mut f = Fixture::new("cad-fallback");
    let route = CadFallback::select(CadApplication::FreeCad, &[ComputerUse]).unwrap();
    let mut obs = f.observe(InputAction::Focus);
    let grant = f
        .operator
        .approve_dispatch(&obs, ApprovalLevel::Standard)
        .unwrap();
    let (_, operator) = route
        .bind(
            CadWindow(f.controller.scope().clone()),
            "test.freecad",
            "cad-fallback",
        )
        .unwrap();
    assert_eq!(
        f.controller
            .dispatch(&f.lease, &mut obs, Some(grant), &f.cancel)
            .outcome,
        Denied(Error::LeaseRevoked)
    );
    f.lease = f.controller.acquire_lease().unwrap();
    let guard = FreeCadTakeoverGuard::enter(&route, &operator).unwrap();
    assert!(matches!(
        f.controller
            .observe(&f.lease, &InputAction::Focus, &f.cancel),
        Err(Error::LeaseRevoked)
    ));
    guard.take_over().unwrap();
    assert_eq!(
        guard.recover(&[ComputerUse, CliOrSdk]).unwrap().selected(),
        CliOrSdk
    );
    assert!(matches!(
        f.controller.acquire_lease(),
        Err(Error::HumanTakeover)
    ));
    assert!(matches!(guard.recover(&[]), Err(Error::TierUnavailable)));
    assert_eq!(
        guard.recover(&[ComputerUse]).unwrap().selected(),
        ComputerUse
    );
    f.lease = f.controller.acquire_lease().unwrap();
    let mut fresh = f.observe(InputAction::Focus);
    assert_eq!(f.send(&mut fresh, ApprovalLevel::Standard).outcome, Applied);
}
