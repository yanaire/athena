//! Observations from a helper pinned to one PID/window pair.
use super::{helper_protocol::HelperProcessBackend, *};
use serde::{Deserialize, Serialize};
use std::time::Instant;

pub(super) fn bind(
    platform: Platform,
    mode: NativeMode,
    ladder: &ExecutionLadder,
    pid: u32,
    window: u64,
) -> Result<(ComputerUseRuntime<impl WindowAdapter>, OperatorControl), ComputerUseError> {
    platform.bind_backend(
        mode,
        ladder,
        &pid.to_string(),
        &window.to_string(),
        move || HelperProcessBackend::open_probe(platform, mode, pid, window),
    )
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    pub pid: u32,
    pub window: u64,
    pub title: String,
}

impl Discovery {
    pub(super) fn valid(&self) -> bool {
        self.pid != 0 && self.window != 0 && !self.title.chars().any(char::is_control)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Id {
    Ax(u64),
    Uia(Vec<i32>),
}

impl Id {
    fn identity(&self) -> ElementIdentity {
        match self {
            Self::Ax(id) => ElementIdentity::Ax(*id),
            Self::Uia(id) => ElementIdentity::Uia(id.clone()),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeNode {
    pub parent: Option<usize>,
    pub id: Id,
    pub role: String,
    pub label: String,
    pub bounds: [u32; 4],
    pub actionable: bool,
}

impl ProbeNode {
    fn node(&self) -> AccessibilityNode {
        let [x, y, width, height] = self.bounds;
        AccessibilityNode {
            role: self.role.clone(),
            label: self.label.clone(),
            bounds: Bounds {
                x,
                y,
                width,
                height,
            },
            actionable: self.actionable,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub scope: Discovery,
    pub width: u32,
    pub height: u32,
    pub origin: (f64, f64),
    pub scale: f64,
    pub sha256: String,
    pub nodes: Vec<ProbeNode>,
    pub truncated: bool,
}

impl Capture {
    pub(super) fn valid(&self) -> bool {
        self.scope.valid()
            && self.width != 0
            && self.height != 0
            && self.origin.0.is_finite()
            && self.origin.1.is_finite()
            && self.scale.is_finite()
            && self.scale > 0.0
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && (1..=MAX_TREE_NODES).contains(&self.nodes.len())
            && self.nodes.iter().all(|n| {
                !n.role.is_empty() && !n.role.chars().chain(n.label.chars()).any(char::is_control)
            })
    }

    fn geometry(&self, platform: Platform) -> Result<WindowGeometry, ComputerUseError> {
        WindowGeometry::new(platform, self.width, self.height, self.origin, self.scale)
    }

    pub(super) fn target(
        &self,
        platform: Platform,
        scope: AppWindowScope,
        index: usize,
        risk: ActionRisk,
        unobscured: bool,
    ) -> Result<LiveTarget, ComputerUseError> {
        let record = self
            .nodes
            .get(index)
            .ok_or(ComputerUseError::InvalidCapture)?;
        Ok(LiveTarget {
            scope,
            geometry: self.geometry(platform)?,
            identity: record.id.identity(),
            node: record.node(),
            risk,
            unobscured,
        })
    }

    pub(super) fn snapshot(
        self,
        platform: Platform,
        scope: AppWindowScope,
        acquired: Instant,
    ) -> Result<NativeSnapshot, ComputerUseError> {
        let geometry = self.geometry(platform)?;
        let screenshot =
            ScreenshotRef::from_native_digest(scope, self.width, self.height, self.sha256)?;
        let mut tree = None;
        let mut ids = Vec::new();
        for record in self.nodes {
            let node = record.node();
            match (&mut tree, record.parent) {
                (None, None) => tree = Some(AccessibilityTree::new(node)),
                (Some(t), Some(parent)) => {
                    t.push_child(parent, node)
                        .ok_or(ComputerUseError::InvalidCapture)?;
                }
                _ => return Err(ComputerUseError::InvalidCapture),
            }
            ids.push(record.id.identity());
        }
        let mut accessibility = tree.ok_or(ComputerUseError::InvalidCapture)?;
        if self.truncated {
            accessibility.mark_truncated();
        }
        NativeSnapshot::new(
            WindowObservation {
                screenshot,
                accessibility,
            },
            ids,
            geometry,
            acquired,
        )
    }
}
