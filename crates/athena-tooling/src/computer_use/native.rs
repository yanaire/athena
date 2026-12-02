//! Shared boundary between the approval runtime and a trusted, retained native window.
use super::*;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

/// Measured from acquisition of the oldest part of a frame/tree pair.
pub const OBSERVATION_TTL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElementIdentity {
    /// Session-local token for a retained AXUIElement. A label or child index is insufficient.
    Ax(u64),
    /// UIA GetRuntimeId() within the bound window and provider lifetime.
    Uia(Vec<i32>),
}

impl ElementIdentity {
    fn valid_for(&self, platform: Platform) -> bool {
        match (platform, self) {
            (Platform::MacOs, Self::Ax(token)) => *token != 0,
            (Platform::Windows, Self::Uia(id)) => !id.is_empty(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowGeometry {
    platform: Platform,
    width: u32,
    height: u32,
    origin: (f64, f64),
    pixels_per_point: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MappedPoint {
    /// Points on macOS, device-independent pixels on Windows.
    pub window_logical: (f64, f64),
    /// AX screen points on macOS, physical UIA screen pixels on Windows.
    pub accessibility_screen: (f64, f64),
}

impl WindowGeometry {
    pub(super) fn new(
        platform: Platform,
        width: u32,
        height: u32,
        origin: (f64, f64),
        pixels_per_point: f64,
    ) -> Result<Self, ComputerUseError> {
        if width == 0
            || height == 0
            || !pixels_per_point.is_finite()
            || pixels_per_point <= 0.0
            || !origin.0.is_finite()
            || !origin.1.is_finite()
        {
            return Err(ComputerUseError::InvalidCapture);
        }
        Ok(Self {
            platform,
            width,
            height,
            origin,
            pixels_per_point,
        })
    }

    pub fn map(&self, x: u32, y: u32) -> Result<MappedPoint, ComputerUseError> {
        if x >= self.width || y >= self.height {
            return Err(ComputerUseError::InvalidInput);
        }
        let pixels = (f64::from(x), f64::from(y));
        let local = (
            pixels.0 / self.pixels_per_point,
            pixels.1 / self.pixels_per_point,
        );
        let offset = match self.platform {
            Platform::MacOs => local,
            Platform::Windows => pixels,
        };
        let screen = (self.origin.0 + offset.0, self.origin.1 + offset.1);
        if ![local.0, local.1, screen.0, screen.1]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(ComputerUseError::InvalidCapture);
        }
        Ok(MappedPoint {
            window_logical: local,
            accessibility_screen: screen,
        })
    }
}

/// Internal evidence accompanying PR #61's wire observation. Native identifiers,
/// the monotonic clock and desktop coordinates stay out of model-visible receipts.
#[derive(Debug)]
pub struct NativeSnapshot {
    observation: WindowObservation,
    elements: Vec<ElementIdentity>,
    geometry: WindowGeometry,
    acquired: Instant,
}

impl NativeSnapshot {
    pub fn new(
        observation: WindowObservation,
        elements: Vec<ElementIdentity>,
        geometry: WindowGeometry,
        acquired: Instant,
    ) -> Result<Self, ComputerUseError> {
        let entries = observation.accessibility.entries();
        if (geometry.width, geometry.height)
            != (observation.screenshot.width, observation.screenshot.height)
            || entries.len() != elements.len()
        {
            return Err(ComputerUseError::InvalidCapture);
        }
        for (i, (entry, id)) in entries.iter().zip(&elements).enumerate() {
            let b = entry.node.bounds;
            if !id.valid_for(geometry.platform)
                || elements[..i].contains(id)
                || b.x
                    .checked_add(b.width)
                    .is_none_or(|end| end > geometry.width)
                || b.y
                    .checked_add(b.height)
                    .is_none_or(|end| end > geometry.height)
            {
                return Err(ComputerUseError::InvalidCapture);
            }
        }
        Ok(Self {
            observation,
            elements,
            geometry,
            acquired,
        })
    }

    pub fn observation(&self) -> &WindowObservation {
        &self.observation
    }

    pub fn check_fresh(&self, now: Instant) -> Result<(), ComputerUseError> {
        // Windows can report zero elapsed time for slightly reversed instants.
        if now < self.acquired || now.duration_since(self.acquired) >= OBSERVATION_TTL {
            return Err(ComputerUseError::StaleObservation);
        }
        Ok(())
    }

    /// Called during classification and immediately before a bounded semantic event.
    pub fn validate_target(
        &self,
        action: &InputAction,
        target: &LiveTarget,
        now: Instant,
    ) -> Result<Option<MappedPoint>, ComputerUseError> {
        self.check_fresh(now)?;
        if &target.scope != self.observation.screenshot.scope() {
            return Err(ComputerUseError::ScopeMismatch);
        }
        if target.geometry != self.geometry {
            return Err(ComputerUseError::GeometryChanged);
        }
        let index = self
            .elements
            .iter()
            .position(|id| *id == target.identity)
            .ok_or(ComputerUseError::ElementChanged)?;
        let node = &self.observation.accessibility.entries()[index].node;
        if node != &target.node || !node.actionable {
            return Err(ComputerUseError::ElementChanged);
        }
        if let InputAction::Click { x, y } = *action {
            let point = self.geometry.map(x, y)?;
            let b = node.bounds;
            if x < b.x || y < b.y || x - b.x >= b.width || y - b.y >= b.height {
                return Err(ComputerUseError::ElementChanged);
            }
            return Ok(Some(point));
        }
        Ok(None)
    }
}

/// The provider must hit-test clicks and resolve the actual focused/semantic recipient
/// of other actions within the retained window. Risk includes current CAD semantics.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveTarget {
    pub scope: AppWindowScope,
    pub geometry: WindowGeometry,
    pub identity: ElementIdentity,
    pub node: AccessibilityNode,
    pub risk: ActionRisk,
}

/// A single-use commit scoped to this dispatch under the runtime's stop gate.
pub struct ApprovedNativeInput<'a> {
    action: &'a InputAction,
    snapshot: &'a NativeSnapshot,
    classified: LiveTarget,
    context: &'a ActionContext,
}

impl ApprovedNativeInput<'_> {
    pub fn action(&self) -> &InputAction {
        self.action
    }

    /// Supply the current target from the pinned native window. `effect` must use
    /// that very element and issue at most one synchronous event. No global events,
    /// queued input, rendering waits or operator callbacks are permitted.
    pub fn commit(
        self,
        live: &LiveTarget,
        effect: impl FnOnce(&InputAction, Option<MappedPoint>) -> Result<(), DispatchError>,
    ) -> Result<(), DispatchError> {
        let point = self
            .snapshot
            .validate_target(self.action, live, Instant::now())
            .map_err(DispatchError::Rejected)?;
        if live != &self.classified {
            return Err(DispatchError::Rejected(ComputerUseError::ElementChanged));
        }
        self.context.checkpoint().map_err(DispatchError::Rejected)?;
        effect(self.action, point)
    }
}

/// Safe host SDK boundary. Each instance pins one process/window lifetime. Reused
/// handles, changed ownership, disconnected providers and ambiguous roots fail closed.
pub trait NativeWindowHost {
    fn discover(&self) -> Result<AppWindowScope, ComputerUseError>;
    fn snapshot(
        &self,
        scope: &AppWindowScope,
        context: &ActionContext,
    ) -> Result<NativeSnapshot, ComputerUseError>;
    fn classify_target(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        context: &ActionContext,
    ) -> Result<LiveTarget, ComputerUseError>;
    /// Re-resolve the live recipient and risk, then consume the permit with commit.
    fn dispatch(&mut self, permit: ApprovedNativeInput<'_>) -> Result<(), DispatchError>;
}

struct NativeAdapter<H> {
    platform: Platform,
    host: H,
    snapshot: RefCell<Option<NativeSnapshot>>,
    classified: RefCell<Option<(InputAction, LiveTarget)>>,
}

impl<H: NativeWindowHost> WindowAdapter for NativeAdapter<H> {
    fn resolve(&self, app_id: &str, window_id: &str) -> Result<AppWindowScope, ComputerUseError> {
        let scope = self.host.discover()?;
        if scope.app_id != app_id || scope.window_id != window_id {
            return Err(ComputerUseError::ScopeMismatch);
        }
        Ok(scope)
    }

    fn capture(
        &self,
        scope: &AppWindowScope,
        context: &ActionContext,
    ) -> Result<WindowObservation, ComputerUseError> {
        self.snapshot.take();
        self.classified.take();
        context.checkpoint()?;
        let snapshot = self.host.snapshot(scope, context)?;
        if snapshot.geometry.platform != self.platform
            || snapshot.observation.screenshot.scope() != scope
        {
            return Err(ComputerUseError::ScopeMismatch);
        }
        snapshot.check_fresh(Instant::now())?;
        let observation = snapshot.observation.clone();
        self.snapshot.replace(Some(snapshot));
        Ok(observation)
    }

    fn classify(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        pre: &WindowObservation,
        context: &ActionContext,
    ) -> Result<ActionRisk, ComputerUseError> {
        self.classified.take();
        context.checkpoint()?;
        let live = self.host.classify_target(scope, action, context)?;
        let snapshot = self.snapshot.borrow();
        let snapshot = snapshot
            .as_ref()
            .filter(|s| &s.observation == pre)
            .ok_or(ComputerUseError::StaleObservation)?;
        snapshot.validate_target(action, &live, Instant::now())?;
        let risk = live.risk;
        self.classified.replace(Some((action.clone(), live)));
        Ok(risk)
    }

    fn dispatch(
        &mut self,
        scope: &AppWindowScope,
        action: &InputAction,
        pre: &WindowObservation,
        context: &ActionContext,
    ) -> Result<(), DispatchError> {
        let fail = DispatchError::Rejected;
        let snapshot = self
            .snapshot
            .take()
            .ok_or(fail(ComputerUseError::StaleObservation))?;
        let (expected, classified) = self
            .classified
            .take()
            .ok_or(fail(ComputerUseError::ApprovalMismatch))?;
        if &expected != action || &classified.scope != scope || &snapshot.observation != pre {
            return Err(fail(ComputerUseError::ApprovalMismatch));
        }
        context.checkpoint().map_err(fail)?;
        snapshot.check_fresh(Instant::now()).map_err(fail)?;
        self.host.dispatch(ApprovedNativeInput {
            action,
            snapshot: &snapshot,
            classified,
            context,
        })
    }
}

/// Production is disabled until native acceptance has been reviewed. Acceptance
/// sessions require an explicit operator entry point on the matching hardware target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMode {
    Default,
    HostAcceptance,
}

impl Platform {
    pub fn check_activation(self, mode: NativeMode) -> Result<(), ComputerUseError> {
        let matching = match self {
            Self::MacOs => cfg!(all(target_os = "macos", target_arch = "aarch64")),
            Self::Windows => cfg!(all(target_os = "windows", target_arch = "x86_64")),
        };
        if !matching {
            return Err(ComputerUseError::UnsupportedHost);
        }
        match mode {
            NativeMode::Default => Err(ComputerUseError::BackendDisabled),
            NativeMode::HostAcceptance => Ok(()),
        }
    }

    /// The closure opens a trusted SDK session only after the host gate succeeds.
    pub fn bind_backend<H: NativeWindowHost>(
        self,
        mode: NativeMode,
        ladder: &ExecutionLadder,
        app_id: &str,
        window_id: &str,
        open: impl FnOnce() -> Result<H, ComputerUseError>,
    ) -> Result<(ComputerUseRuntime<impl WindowAdapter>, OperatorControl), ComputerUseError> {
        self.check_activation(mode)?;
        if ladder.selected() != AutomationTier::ComputerUse {
            return Err(ComputerUseError::HigherTierSelected);
        }
        ComputerUseRuntime::bind(
            NativeAdapter {
                platform: self,
                host: open()?,
                snapshot: RefCell::default(),
                classified: RefCell::default(),
            },
            ladder,
            app_id,
            window_id,
        )
    }
}
