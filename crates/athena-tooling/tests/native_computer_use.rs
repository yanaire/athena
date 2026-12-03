use athena_tooling::computer_use::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tokio_util::sync::CancellationToken;

const CAD: &str = "test.freecad";
const SYSTEM: &str = "test.system";
const MAIN: &str = "main";
const DIALOG: &str = "pad-dialog";
const WIDTH: u32 = 128;
const HEIGHT: u32 = 64;

fn node(role: &str, label: &str, actionable: bool) -> AccessibilityNode {
    AccessibilityNode {
        role: role.into(),
        label: label.into(),
        bounds: Bounds {
            x: 0,
            y: 0,
            width: WIDTH,
            height: HEIGHT,
        },
        actionable,
    }
}

struct TestWindow {
    scope: AppWindowScope,
    role: &'static str,
    value: RefCell<String>,
    captures: Cell<usize>,
    dispatches: Cell<usize>,
}

impl TestWindow {
    fn new(
        app: &str,
        id: &str,
        title: &str,
        guard: SensitiveWindowGuard,
        role: &'static str,
        value: &str,
    ) -> Self {
        Self {
            scope: AppWindowScope {
                app_id: app.into(),
                window_id: id.into(),
                title: title.into(),
                sensitive_window_guard: guard,
            },
            role,
            value: RefCell::new(value.into()),
            captures: Cell::new(0),
            dispatches: Cell::new(0),
        }
    }

    // A deterministic grayscale frame. Only the addressed window contributes pixels.
    fn frame(&self) -> Vec<u8> {
        let mut pixels = vec![0; (WIDTH * HEIGHT) as usize];
        for (pixel, byte) in pixels
            .iter_mut()
            .zip(self.scope.title.bytes().chain(self.value.borrow().bytes()))
        {
            *pixel = byte;
        }
        pixels
    }

    fn snapshot(&self) -> WindowObservation {
        let mut accessibility = AccessibilityTree::new(node("window", &self.scope.title, false));
        accessibility
            .push_child(0, node(self.role, &self.value.borrow(), true))
            .unwrap();
        WindowObservation {
            screenshot: ScreenshotRef::from_capture(
                self.scope.clone(),
                WIDTH,
                HEIGHT,
                &self.frame(),
            )
            .unwrap(),
            accessibility,
        }
    }

    // Each window contains one full-window control. Unknown input is rejected.
    fn risk(&self, action: &InputAction) -> Result<ActionRisk, ComputerUseError> {
        match (
            self.scope.app_id.as_str(),
            self.scope.window_id.as_str(),
            action,
        ) {
            (CAD, DIALOG, InputAction::TypeText(_)) | (_, _, InputAction::Focus) => {
                Ok(ActionRisk::Ordinary)
            }
            (
                CAD,
                MAIN,
                InputAction::Click {
                    x: 0..WIDTH,
                    y: 0..HEIGHT,
                },
            ) => Ok(ActionRisk::FileDeletion),
            (
                SYSTEM,
                MAIN,
                InputAction::Click {
                    x: 0..WIDTH,
                    y: 0..HEIGHT,
                },
            ) => Ok(ActionRisk::CheckoutOrPayment),
            _ => Err(ComputerUseError::InvalidInput),
        }
    }
}

type ClassifyHook = Box<dyn FnOnce(&ActionContext)>;

#[derive(Clone)]
struct TestApplicationAdapter {
    windows: Rc<[TestWindow; 3]>,
    // One synchronous interleaving between capture and dispatch, without sleeps.
    on_classify: Rc<Cell<Option<ClassifyHook>>>,
}

impl TestApplicationAdapter {
    fn new() -> Self {
        use SensitiveWindowGuard::{BankingOrPayment, Ordinary};
        Self {
            windows: Rc::new([
                TestWindow::new(
                    CAD,
                    MAIN,
                    "Model files",
                    Ordinary,
                    "button",
                    "Delete bracket.FCStd",
                ),
                TestWindow::new(CAD, DIALOG, "Pad parameters", Ordinary, "textbox", "10 mm"),
                TestWindow::new(
                    SYSTEM,
                    MAIN,
                    "System wallet",
                    BankingOrPayment,
                    "button",
                    "Pay invoice 47",
                ),
            ]),
            on_classify: Rc::default(),
        }
    }

    fn window(&self, app: &str, id: &str) -> Result<&TestWindow, ComputerUseError> {
        self.windows
            .iter()
            .find(|w| w.scope.app_id == app && w.scope.window_id == id)
            .ok_or(ComputerUseError::WindowUnavailable)
    }

    fn scoped(&self, scope: &AppWindowScope) -> Result<&TestWindow, ComputerUseError> {
        let window = self.window(&scope.app_id, &scope.window_id)?;
        if window.scope != *scope {
            return Err(ComputerUseError::ScopeMismatch);
        }
        Ok(window)
    }

    fn bind(&self, app: &str, id: &str) -> (ComputerUseRuntime<Self>, OperatorControl) {
        let ladder = ExecutionLadder::select(&[AutomationTier::ComputerUse], None).unwrap();
        ComputerUseRuntime::bind(self.clone(), &ladder, app, id).unwrap()
    }
}

impl WindowAdapter for TestApplicationAdapter {
    fn resolve(&self, app: &str, id: &str) -> Result<AppWindowScope, ComputerUseError> {
        Ok(self.window(app, id)?.scope.clone())
    }

    fn capture(
        &self,
        scope: &AppWindowScope,
        context: &ActionContext,
    ) -> Result<WindowObservation, ComputerUseError> {
        context.checkpoint()?;
        let window = self.scoped(scope)?;
        window.captures.set(window.captures.get() + 1);
        Ok(window.snapshot())
    }

    fn classify(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        _: &WindowObservation,
        context: &ActionContext,
    ) -> Result<ActionRisk, ComputerUseError> {
        context.checkpoint()?;
        let risk = self.scoped(scope)?.risk(action)?;
        if let Some(hook) = self.on_classify.take() {
            hook(context);
        }
        Ok(risk)
    }

    fn dispatch(
        &mut self,
        scope: &AppWindowScope,
        action: &InputAction,
        pre: &WindowObservation,
        context: &ActionContext,
    ) -> Result<(), DispatchError> {
        let window = self.scoped(scope).map_err(DispatchError::Rejected)?;
        window.dispatches.set(window.dispatches.get() + 1);
        let risk = window.risk(action).map_err(DispatchError::Rejected)?;
        if window.snapshot() != *pre {
            return Err(DispatchError::Rejected(ComputerUseError::ScopeMismatch));
        }
        context.checkpoint().map_err(DispatchError::Rejected)?;
        match (action, risk) {
            (InputAction::TypeText(text), ActionRisk::Ordinary) => {
                window.value.borrow_mut().clone_from(text)
            }
            (InputAction::Focus, ActionRisk::Ordinary) => (),
            (_, ActionRisk::FileDeletion) => window.value.borrow_mut().clear(),
            (_, ActionRisk::CheckoutOrPayment) => *window.value.borrow_mut() = "Paid".into(),
            _ => return Err(DispatchError::Rejected(ComputerUseError::InvalidInput)),
        }
        Ok(())
    }
}

#[test]
fn ladder_selects_highest_available_tier_and_enforces_it_at_bind() {
    use AutomationTier::*;
    let tiers = [ComputerUse, ScriptAutomation, CliOrSdk, OfficialApiOrMcp];
    for (i, expected) in tiers.iter().enumerate() {
        let ladder = ExecutionLadder::select(&tiers[..=i], None).unwrap();
        assert_eq!(ladder.selected(), *expected);
        assert_eq!(ladder.justification(), None);
        let bound = ComputerUseRuntime::bind(TestApplicationAdapter::new(), &ladder, CAD, DIALOG);
        if *expected == ComputerUse {
            assert!(bound.is_ok());
        } else {
            assert!(matches!(bound, Err(ComputerUseError::HigherTierSelected)));
        }
    }
    let requested = ExecutionLadder::select(&tiers, Some(" inspect the dialog ")).unwrap();
    assert_eq!(requested.selected(), ComputerUse);
    assert_eq!(requested.justification(), Some("inspect the dialog"));
    assert_eq!(
        ExecutionLadder::select(&tiers, Some(" ")).unwrap_err(),
        ComputerUseError::MissingJustification
    );
    assert_eq!(
        ExecutionLadder::select(&[CliOrSdk], Some("inspect")).unwrap_err(),
        ComputerUseError::TierUnavailable
    );
    assert_eq!(
        ExecutionLadder::select(&[], None).unwrap_err(),
        ComputerUseError::TierUnavailable
    );
}

#[test]
fn native_descriptors_identify_platform_interfaces_and_host_verification() {
    let expected = if cfg!(target_os = "linux") {
        HostVerification::UnverifiedOnLinuxHost
    } else {
        HostVerification::UnverifiedOnHost
    };
    for (platform, accessibility, capture) in [
        (Platform::MacOs, "AXUIElement", "ScreenCaptureKit"),
        (
            Platform::Windows,
            "UI Automation",
            "Windows Graphics Capture",
        ),
    ] {
        let descriptor = platform.descriptor();
        assert_eq!(descriptor.verification, expected);
        assert!(descriptor.accessibility.contains(accessibility));
        assert!(descriptor.capture.contains(capture));
        assert!(descriptor
            .targeting
            .to_lowercase()
            .contains("window-scoped"));
    }
}

#[test]
fn observation_exposes_only_the_bound_window_and_a_compact_sha256_reference() {
    let app = TestApplicationAdapter::new();
    let (runtime, _) = app.bind(CAD, DIALOG);
    let observed = runtime.observe(None, &CancellationToken::new()).unwrap();
    let window = app.window(CAD, DIALOG).unwrap();
    let expected_hash = format!("{:x}", Sha256::digest(window.frame()));
    assert_eq!(observed.screenshot.scope(), &window.scope);
    assert_eq!(observed.screenshot.sha256(), expected_hash);
    let wire = serde_json::to_value(&observed).unwrap();
    assert_eq!(
        wire["screenshot"],
        json!({
            "scope": window.scope, "width": WIDTH, "height": HEIGHT, "sha256": expected_hash
        })
    );
    assert!(wire.to_string().len() < 1024);
    let entries = observed.accessibility.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].node.label, "Pad parameters");
    assert_eq!(entries[1].node.label, "10 mm");
    assert_eq!(entries[1].parent, Some(0));
    assert!(entries[1].node.actionable);
    assert_eq!(app.window(CAD, MAIN).unwrap().captures.get(), 0);
    assert_eq!(app.window(SYSTEM, MAIN).unwrap().captures.get(), 0);
}

#[test]
fn accessibility_tree_enforces_depth_and_node_limits_independently() {
    let item = node("group", "Model feature", false);
    let mut deep = AccessibilityTree::new(item.clone());
    let mut parent = 0;
    for depth in 1..=MAX_TREE_DEPTH {
        parent = deep.push_child(parent, item.clone()).unwrap();
        assert_eq!(deep.entries()[parent].depth, depth);
    }
    assert!(!deep.truncated());
    assert_eq!(deep.push_child(parent, item.clone()), None);
    assert!(deep.truncated());
    assert_eq!(deep.entries().len(), MAX_TREE_DEPTH + 1);

    let mut wide = AccessibilityTree::new(item.clone());
    for index in 1..MAX_TREE_NODES {
        assert_eq!(wide.push_child(0, item.clone()), Some(index));
    }
    assert!(!wide.truncated());
    assert_eq!(wide.push_child(0, item), None);
    assert!(wide.truncated());
    assert_eq!(wide.entries().len(), MAX_TREE_NODES);
}

#[test]
fn cad_input_requires_matching_approval_and_appends_immutable_receipts() {
    use ComputerUseError::{ApprovalMismatch, ApprovalRequired};
    let app = TestApplicationAdapter::new();
    let (mut runtime, operator) = app.bind(CAD, DIALOG);
    let window = app.window(CAD, DIALOG).unwrap();
    let cancel = CancellationToken::new();
    let action = InputAction::TypeText("27 mm".into());
    let denied = runtime.execute(&action, None, &cancel);
    assert_eq!(denied.outcome, ActionOutcome::Denied(ApprovalRequired));
    assert_eq!(denied.approval_id, None);
    let first_record = serde_json::to_value(denied).unwrap();

    let wrong_window = operator
        .approve_input(
            &app.resolve(CAD, MAIN).unwrap(),
            &action,
            ApprovalLevel::Standard,
        )
        .unwrap();
    let wrong_action = operator
        .approve_input(
            runtime.scope(),
            &InputAction::Focus,
            ApprovalLevel::Standard,
        )
        .unwrap();
    for mismatch in [wrong_window, wrong_action] {
        assert_eq!(
            runtime.execute(&action, Some(mismatch), &cancel).outcome,
            ActionOutcome::Denied(ApprovalMismatch)
        );
    }
    assert_eq!(window.dispatches.get(), 0);
    let pre = runtime.observe(None, &cancel).unwrap().digest();
    let grant = operator
        .approve_input(runtime.scope(), &action, ApprovalLevel::Standard)
        .unwrap();
    let approval_id = grant.id();
    let receipt = runtime.execute(&action, Some(grant), &cancel);
    assert_eq!(receipt.outcome, ActionOutcome::Applied);
    assert_eq!(receipt.scope, window.scope);
    assert_eq!(receipt.approval_id, Some(approval_id));
    assert_eq!(receipt.pre_observation_digest.as_ref(), Some(&pre));
    let record = serde_json::to_string(receipt).unwrap();
    assert!(!record.contains("27 mm"));
    assert!(!record.contains("10 mm"));

    let post = runtime.observe(None, &cancel).unwrap();
    assert_ne!(pre, post.digest());
    assert_eq!(post.accessibility.entries()[1].node.label, "27 mm");
    let history = runtime.receipts();
    assert_eq!(history.len(), 4);
    assert_eq!(serde_json::to_value(&history[0]).unwrap(), first_record);
    assert!(history
        .windows(2)
        .all(|pair| pair[0].action_id < pair[1].action_id));
    assert_eq!(history[3].post_observation_digest, Some(post.digest()));
    assert_eq!(window.dispatches.get(), 1);
    assert_eq!(app.window(CAD, MAIN).unwrap().dispatches.get(), 0);
    assert_eq!(app.window(SYSTEM, MAIN).unwrap().dispatches.get(), 0);
}

#[test]
fn payment_window_requires_human_confirmation_before_capture_or_input() {
    let app = TestApplicationAdapter::new();
    let (mut runtime, operator) = app.bind(SYSTEM, MAIN);
    let window = app.window(SYSTEM, MAIN).unwrap();
    let cancel = CancellationToken::new();
    let action = InputAction::Focus;
    let grant = operator
        .approve_input(runtime.scope(), &action, ApprovalLevel::Standard)
        .unwrap();
    assert_eq!(
        runtime.observe(None, &cancel).unwrap_err(),
        ComputerUseError::HumanApprovalRequired
    );
    let denied = runtime.execute(&action, Some(grant), &cancel);
    assert_eq!(
        denied.outcome,
        ActionOutcome::Denied(ComputerUseError::HumanApprovalRequired)
    );
    assert_eq!(denied.pre_observation_digest, None);
    assert_eq!(window.captures.get(), 0);
    assert_eq!(window.dispatches.get(), 0);

    let read = operator.approve_observation(runtime.scope()).unwrap();
    let observed = runtime.observe(Some(read), &cancel).unwrap();
    assert_eq!(
        observed.accessibility.entries()[1].node.label,
        "Pay invoice 47"
    );
    let pay = InputAction::Click { x: 1, y: 1 };
    let grant = operator
        .approve_input(
            runtime.scope(),
            &pay,
            ApprovalLevel::HumanConfirmed(ActionRisk::CheckoutOrPayment),
        )
        .unwrap();
    assert_eq!(
        runtime.execute(&pay, Some(grant), &cancel).outcome,
        ActionOutcome::Applied
    );
    assert_eq!(&*window.value.borrow(), "Paid");
}

#[test]
fn deletion_in_an_ordinary_window_requires_confirmation_of_the_exact_effect() {
    let app = TestApplicationAdapter::new();
    let (mut runtime, operator) = app.bind(CAD, MAIN);
    let window = app.window(CAD, MAIN).unwrap();
    let click = InputAction::Click { x: 1, y: 1 };
    let cancel = CancellationToken::new();
    for level in [
        ApprovalLevel::Standard,
        ApprovalLevel::HumanConfirmed(ActionRisk::Ordinary),
    ] {
        let grant = operator
            .approve_input(runtime.scope(), &click, level)
            .unwrap();
        assert_eq!(
            runtime.execute(&click, Some(grant), &cancel).outcome,
            ActionOutcome::Denied(ComputerUseError::HumanApprovalRequired)
        );
    }
    assert_eq!(window.dispatches.get(), 0);
    assert_eq!(&*window.value.borrow(), "Delete bracket.FCStd");
    let grant = operator
        .approve_input(
            runtime.scope(),
            &click,
            ApprovalLevel::HumanConfirmed(ActionRisk::FileDeletion),
        )
        .unwrap();
    assert_eq!(
        runtime.execute(&click, Some(grant), &cancel).outcome,
        ActionOutcome::Applied
    );
    assert!(window.value.borrow().is_empty());
    assert_eq!(window.dispatches.get(), 1);
}

#[test]
fn emergency_stop_interrupts_prepared_input_and_requires_operator_reset() {
    let app = TestApplicationAdapter::new();
    let (mut runtime, operator) = app.bind(CAD, DIALOG);
    let window = app.window(CAD, DIALOG).unwrap();
    let cancel = CancellationToken::new();
    let action = InputAction::TypeText("20 mm".into());
    let approve = || operator.approve_input(&window.scope, &action, ApprovalLevel::Standard);
    let in_flight = approve().unwrap();
    let while_stopped = approve().unwrap();
    let before_reset = approve().unwrap();
    let stop = operator.emergency_stop();
    app.on_classify.set(Some(Box::new(move |context| {
        stop.stop();
        assert!(context.interruption().is_cancelled());
    })));
    let receipt = runtime.execute(&action, Some(in_flight), &cancel);
    assert_eq!(
        receipt.outcome,
        ActionOutcome::Denied(ComputerUseError::EmergencyStopped)
    );
    assert!(receipt.pre_observation_digest.is_some());
    assert_eq!(runtime.state(), ControlState::EmergencyStopped);
    assert_eq!(operator.resume(), Err(ComputerUseError::InvalidTransition));
    assert_eq!(
        operator.take_over(),
        Err(ComputerUseError::EmergencyStopped)
    );
    assert!(matches!(approve(), Err(ComputerUseError::EmergencyStopped)));
    assert_eq!(
        runtime.observe(None, &cancel).unwrap_err(),
        ComputerUseError::EmergencyStopped
    );
    assert_eq!(
        runtime
            .execute(&action, Some(while_stopped), &cancel)
            .outcome,
        ActionOutcome::Denied(ComputerUseError::EmergencyStopped)
    );
    operator.reset_emergency_stop().unwrap();
    assert_eq!(runtime.state(), ControlState::Running);
    assert_eq!(
        runtime
            .execute(&action, Some(before_reset), &cancel)
            .outcome,
        ActionOutcome::Denied(ComputerUseError::ApprovalMismatch)
    );
    assert_eq!(window.dispatches.get(), 0);
    assert_eq!(&*window.value.borrow(), "10 mm");
    assert_eq!(
        runtime
            .execute(&action, Some(approve().unwrap()), &cancel)
            .outcome,
        ActionOutcome::Applied
    );
    assert_eq!(&*window.value.borrow(), "20 mm");
}

#[test]
fn human_takeover_pauses_automation_and_resume_requires_fresh_approval() {
    let app = TestApplicationAdapter::new();
    let (mut runtime, operator) = app.bind(CAD, DIALOG);
    let window = app.window(CAD, DIALOG).unwrap();
    let action = InputAction::TypeText("35 mm".into());
    let cancel = CancellationToken::new();
    let approve = || operator.approve_input(&window.scope, &action, ApprovalLevel::Standard);
    assert_eq!(runtime.state(), ControlState::Running);
    let paused = approve().unwrap();
    let stale = approve().unwrap();
    operator.take_over().unwrap();
    assert_eq!(runtime.state(), ControlState::HumanTakeover);
    assert_eq!(
        operator.reset_emergency_stop(),
        Err(ComputerUseError::InvalidTransition)
    );
    assert_eq!(
        runtime.execute(&action, Some(paused), &cancel).outcome,
        ActionOutcome::Denied(ComputerUseError::HumanTakeover)
    );
    assert_eq!(
        runtime.observe(None, &cancel).unwrap_err(),
        ComputerUseError::HumanTakeover
    );
    assert!(matches!(approve(), Err(ComputerUseError::HumanTakeover)));
    // A human edits the CAD parameter while automation is paused.
    *window.value.borrow_mut() = "30 mm".into();
    operator.resume().unwrap();
    assert_eq!(runtime.state(), ControlState::Resumed);
    assert_eq!(
        runtime.execute(&action, Some(stale), &cancel).outcome,
        ActionOutcome::Denied(ComputerUseError::ApprovalMismatch)
    );
    assert_eq!(window.dispatches.get(), 0);
    let observed = runtime.observe(None, &cancel).unwrap();
    assert_eq!(observed.accessibility.entries()[1].node.label, "30 mm");
    let receipt = runtime.execute(&action, Some(approve().unwrap()), &cancel);
    assert_eq!(receipt.outcome, ActionOutcome::Applied);
    assert_eq!(receipt.pre_observation_digest, Some(observed.digest()));
    assert_eq!(&*window.value.borrow(), "35 mm");
}

#[test]
fn request_cancellation_reaches_adapter_and_blocks_dispatch_without_latching_stop() {
    let app = TestApplicationAdapter::new();
    let (mut runtime, operator) = app.bind(CAD, DIALOG);
    let window = app.window(CAD, DIALOG).unwrap();
    let action = InputAction::TypeText("50 mm".into());
    let approve = || {
        operator
            .approve_input(&window.scope, &action, ApprovalLevel::Standard)
            .unwrap()
    };
    let parent = CancellationToken::new();
    let request = parent.child_token();
    app.on_classify.set(Some(Box::new(move |context| {
        parent.cancel();
        assert!(context.cancellation().is_cancelled());
        assert!(!context.interruption().is_cancelled());
        assert_eq!(context.checkpoint(), Err(ComputerUseError::Cancelled));
    })));
    let receipt = runtime.execute(&action, Some(approve()), &request);
    assert_eq!(
        receipt.outcome,
        ActionOutcome::Denied(ComputerUseError::Cancelled)
    );
    assert!(receipt.pre_observation_digest.is_some());
    assert_eq!(receipt.post_observation_digest, None);
    assert_eq!(
        runtime.observe(None, &request).unwrap_err(),
        ComputerUseError::Cancelled
    );
    assert_eq!(
        runtime.execute(&action, Some(approve()), &request).outcome,
        ActionOutcome::Denied(ComputerUseError::Cancelled)
    );
    assert_eq!(window.captures.get(), 1);
    assert_eq!(window.dispatches.get(), 0);
    assert_eq!(runtime.state(), ControlState::Running);
    assert_eq!(
        runtime
            .execute(&action, Some(approve()), &CancellationToken::new())
            .outcome,
        ActionOutcome::Applied
    );
    assert_eq!(&*window.value.borrow(), "50 mm");
}
