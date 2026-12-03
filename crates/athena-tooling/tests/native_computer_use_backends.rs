#![forbid(unsafe_code)]

use athena_tooling::computer_use::{
    cad_fallback::{CadApplication, CadFallback},
    *,
};
use std::cell::Cell;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const WIDTH: u32 = 120;
const HEIGHT: u32 = 60;

fn scope(app: &str) -> AppWindowScope {
    AppWindowScope {
        app_id: app.into(),
        window_id: "dialog".into(),
        title: "Document properties".into(),
        sensitive_window_guard: SensitiveWindowGuard::Ordinary,
    }
}

fn observation(scope: &AppWindowScope, label: &str) -> WindowObservation {
    WindowObservation {
        screenshot: ScreenshotRef::from_capture(scope.clone(), WIDTH, HEIGHT, label.as_bytes())
            .unwrap(),
        accessibility: AccessibilityTree::new(AccessibilityNode {
            role: "button".into(),
            label: label.into(),
            bounds: Bounds {
                x: 12,
                y: 6,
                width: 36,
                height: 18,
            },
            actionable: true,
        }),
    }
}

fn snapshot(
    geometry: WindowGeometry,
    identity: ElementIdentity,
    acquired: Instant,
) -> (NativeSnapshot, LiveTarget) {
    let scope = scope("test.cad");
    let observation = observation(&scope, "Apply");
    let live = LiveTarget {
        scope,
        geometry,
        identity: identity.clone(),
        node: observation.accessibility.entries()[0].node.clone(),
        risk: ActionRisk::Ordinary,
        unobscured: true,
    };
    (
        NativeSnapshot::new(observation, vec![identity], geometry, acquired).unwrap(),
        live,
    )
}

#[test]
fn freshness_expires_at_the_ttl_even_for_an_unchanged_target() {
    let tick = Duration::from_nanos(1);
    let before_acquisition = Instant::now();
    let acquired = before_acquisition + tick;
    let (snapshot, live) = snapshot(
        macos::geometry(WIDTH, HEIGHT, (0.0, 0.0), 2.0).unwrap(),
        ElementIdentity::Ax(1),
        acquired,
    );
    assert_eq!(OBSERVATION_TTL, Duration::from_secs(2));
    let expires = acquired + OBSERVATION_TTL;
    for now in [acquired, expires - tick] {
        assert_eq!(
            snapshot.validate_target(&InputAction::Focus, &live, now),
            Ok(None)
        );
    }
    for now in [before_acquisition, expires, expires + tick] {
        assert_eq!(
            snapshot.validate_target(&InputAction::Focus, &live, now),
            Err(ComputerUseError::StaleObservation)
        );
    }
}

#[test]
fn replacement_ax_and_uia_elements_with_identical_visible_attributes_are_rejected() {
    let acquired = Instant::now();
    let mac = macos::geometry(WIDTH, HEIGHT, (0.0, 0.0), 2.0).unwrap();
    let win = windows::geometry(WIDTH, HEIGHT, (0, 0), 144).unwrap();
    for (geometry, id, replacement) in [
        (mac, ElementIdentity::Ax(1), ElementIdentity::Ax(2)),
        (
            win,
            ElementIdentity::Uia(vec![42, 1]),
            ElementIdentity::Uia(vec![42, 2]),
        ),
    ] {
        let (snapshot, mut live) = snapshot(geometry, id, acquired);
        let click = InputAction::Click { x: 12, y: 6 };
        assert_eq!(
            snapshot.validate_target(&click, &live, acquired),
            geometry.map(12, 6).map(Some)
        );
        live.identity = replacement;
        assert_eq!(
            snapshot.validate_target(&click, &live, acquired),
            Err(ComputerUseError::ElementChanged)
        );
    }
}

#[test]
fn backing_scale_and_dpi_map_local_pixels_into_their_respective_screen_units() {
    let mac = macos::geometry(WIDTH, HEIGHT, (-100.0, 20.0), 2.0).unwrap();
    let win = windows::geometry(WIDTH, HEIGHT, (-100, 20), 144).unwrap();
    assert_eq!(
        mac.map(30, 12).unwrap(),
        MappedPoint {
            window_logical: (15.0, 6.0),
            accessibility_screen: (-85.0, 26.0),
        }
    );
    assert_eq!(
        win.map(30, 12).unwrap(),
        MappedPoint {
            window_logical: (20.0, 8.0),
            accessibility_screen: (-70.0, 32.0),
        }
    );
    for geometry in [mac, win] {
        assert!(geometry.map(WIDTH - 1, HEIGHT - 1).is_ok());
        assert_eq!(geometry.map(WIDTH, 0), Err(ComputerUseError::InvalidInput));
        assert_eq!(geometry.map(0, HEIGHT), Err(ComputerUseError::InvalidInput));
    }
    assert_eq!(
        windows::geometry(WIDTH, HEIGHT, (0, 0), 0),
        Err(ComputerUseError::InvalidCapture)
    );
    assert_eq!(
        macos::geometry(WIDTH, HEIGHT, (0.0, 0.0), f64::NAN),
        Err(ComputerUseError::InvalidCapture)
    );
}

#[test]
fn clicks_must_remain_inside_the_element_and_use_the_observed_geometry() {
    let acquired = Instant::now();
    let geometry = windows::geometry(WIDTH, HEIGHT, (-100, 20), 144).unwrap();
    let (snapshot, mut live) = snapshot(geometry, ElementIdentity::Uia(vec![42, 1]), acquired);
    let validate = |x, y, target: &LiveTarget| {
        snapshot.validate_target(&InputAction::Click { x, y }, target, acquired)
    };
    assert!(validate(47, 23, &live).unwrap().is_some());
    for (x, y) in [(11, 6), (12, 5), (48, 23), (47, 24)] {
        assert_eq!(validate(x, y, &live), Err(ComputerUseError::ElementChanged));
    }
    for changed in [
        windows::geometry(WIDTH, HEIGHT, (-100, 20), 96).unwrap(),
        windows::geometry(WIDTH, HEIGHT, (-99, 20), 144).unwrap(),
    ] {
        live.geometry = changed;
        assert_eq!(
            validate(12, 6, &live),
            Err(ComputerUseError::GeometryChanged)
        );
    }
}

#[test]
fn cad_routes_choose_the_highest_available_tier_for_each_application() {
    use AutomationTier::*;
    let tiers = [ComputerUse, ScriptAutomation, CliOrSdk, OfficialApiOrMcp];
    for app in [CadApplication::FreeCad, CadApplication::KiCad] {
        assert_eq!(
            CadFallback::select(app, &[]).unwrap_err(),
            ComputerUseError::TierUnavailable
        );
        for (i, tier) in tiers.iter().enumerate() {
            let route = CadFallback::select(app, &tiers[..=i]).unwrap();
            assert_eq!(route.application, app);
            assert_eq!(route.ladder().selected(), *tier);
            assert_eq!(route.ladder().justification(), None);
        }
    }
}

// A read-only document window whose label can change during human takeover.
struct DocumentWindow<'a> {
    scope: AppWindowScope,
    label: &'a Cell<&'static str>,
}

impl WindowAdapter for DocumentWindow<'_> {
    fn resolve(&self, app: &str, window: &str) -> Result<AppWindowScope, ComputerUseError> {
        assert_eq!(
            (app, window),
            (self.scope.app_id.as_str(), self.scope.window_id.as_str())
        );
        Ok(self.scope.clone())
    }

    fn capture(
        &self,
        scope: &AppWindowScope,
        context: &ActionContext,
    ) -> Result<WindowObservation, ComputerUseError> {
        context.checkpoint()?;
        assert_eq!(scope, &self.scope);
        Ok(observation(scope, self.label.get()))
    }

    fn classify(
        &self,
        _: &AppWindowScope,
        _: &InputAction,
        _: &WindowObservation,
        _: &ActionContext,
    ) -> Result<ActionRisk, ComputerUseError> {
        panic!("read-only observation must not classify input")
    }

    fn dispatch(
        &mut self,
        _: &AppWindowScope,
        _: &InputAction,
        _: &WindowObservation,
        _: &ActionContext,
    ) -> Result<(), DispatchError> {
        panic!("read-only observation must not dispatch input")
    }
}

#[test]
fn cad_recovery_reprobes_tiers_and_invalidates_pre_takeover_grants() {
    use AutomationTier::*;
    for (app, app_id) in [
        (CadApplication::FreeCad, "test.freecad"),
        (CadApplication::KiCad, "test.kicad"),
    ] {
        let route = CadFallback::select(app, &[ComputerUse]).unwrap();
        let label = Cell::new("Original");
        let window = DocumentWindow {
            scope: scope(app_id),
            label: &label,
        };
        let (runtime, operator) = route.bind(window, app_id, "dialog").unwrap();
        let cancel = CancellationToken::new();
        assert_eq!(runtime.state(), ControlState::Running);
        assert_eq!(
            route.recover(&operator, &[ComputerUse]).unwrap_err(),
            ComputerUseError::InvalidTransition
        );
        let before = runtime.observe(None, &cancel).unwrap();
        let old_grant = operator.approve_observation(runtime.scope()).unwrap();
        operator.take_over().unwrap();
        assert_eq!(
            runtime.observe(None, &cancel),
            Err(ComputerUseError::HumanTakeover)
        );
        label.set("Edited by operator");

        assert_eq!(
            route.recover(&operator, &[]).unwrap_err(),
            ComputerUseError::TierUnavailable
        );
        assert_eq!(runtime.state(), ControlState::HumanTakeover);
        for tier in [ScriptAutomation, CliOrSdk, OfficialApiOrMcp] {
            let next = route.recover(&operator, &[ComputerUse, tier]).unwrap();
            assert_eq!(next.selected(), tier);
            assert_eq!(runtime.state(), ControlState::HumanTakeover);
        }

        let next = route.recover(&operator, &[ComputerUse]).unwrap();
        assert_eq!(next.selected(), ComputerUse);
        assert_eq!(runtime.state(), ControlState::Resumed);
        assert_eq!(
            runtime.observe(Some(old_grant), &cancel),
            Err(ComputerUseError::ApprovalMismatch)
        );
        let new_grant = operator.approve_observation(runtime.scope()).unwrap();
        let after = runtime.observe(Some(new_grant), &cancel).unwrap();
        assert_ne!(after.digest(), before.digest());
        assert_eq!(
            after.accessibility.entries()[0].node.label,
            "Edited by operator"
        );

        operator.emergency_stop().stop();
        assert_eq!(
            next.recover(&operator, &[ComputerUse]).unwrap_err(),
            ComputerUseError::InvalidTransition
        );
        assert_eq!(runtime.state(), ControlState::EmergencyStopped);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_reports_unverified_and_refuses_even_explicit_host_acceptance() {
    let ladder = ExecutionLadder::select(&[AutomationTier::ComputerUse], None).unwrap();
    for platform in [Platform::MacOs, Platform::Windows] {
        let descriptor = platform.descriptor();
        assert_eq!(
            descriptor.verification,
            HostVerification::UnverifiedOnLinuxHost
        );
        assert_eq!(descriptor.activation, BackendActivation::DisabledByDefault);
    }
    for mode in [NativeMode::Default, NativeMode::HostAcceptance] {
        assert!(matches!(
            macos::bind_probe(mode, &ladder, 123, 456),
            Err(ComputerUseError::UnsupportedHost)
        ));
        assert!(matches!(
            windows::bind_probe(mode, &ladder, 123, 456),
            Err(ComputerUseError::UnsupportedHost)
        ));
    }
}
