use super::{AppWindowScope, ComputerUseError};
use crate::digest;
use serde::Serialize;

/// A digest of the adapter's captured window image. Pixel data never enters the wire model.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ScreenshotRef {
    scope: AppWindowScope,
    pub width: u32,
    pub height: u32,
    sha256: String,
}

impl ScreenshotRef {
    pub fn from_capture(
        scope: AppWindowScope,
        width: u32,
        height: u32,
        bytes: &[u8],
    ) -> Result<Self, ComputerUseError> {
        if width == 0 || height == 0 || bytes.is_empty() {
            return Err(ComputerUseError::InvalidCapture);
        }
        Ok(Self {
            scope,
            width,
            height,
            sha256: digest(bytes),
        })
    }

    /// A trusted native helper has already hashed the captured frame in-process.
    pub(super) fn from_native_digest(
        scope: AppWindowScope,
        width: u32,
        height: u32,
        sha256: String,
    ) -> Result<Self, ComputerUseError> {
        if width == 0
            || height == 0
            || sha256.len() != 64
            || !sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ComputerUseError::InvalidCapture);
        }
        Ok(Self {
            scope,
            width,
            height,
            sha256,
        })
    }

    pub fn scope(&self) -> &AppWindowScope {
        &self.scope
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// Window-local coordinates, in the same units as the screenshot.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Bounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AccessibilityNode {
    pub role: String,
    pub label: String,
    pub bounds: Bounds,
    pub actionable: bool,
}

pub const MAX_TREE_DEPTH: usize = 8;
pub const MAX_TREE_NODES: usize = 128;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TreeEntry {
    pub parent: Option<usize>,
    pub depth: usize,
    pub node: AccessibilityNode,
}

/// A single root at depth zero. Adapters add nodes while traversing the live window
/// and skip a subtree when insertion returns None.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AccessibilityTree {
    entries: Vec<TreeEntry>,
    truncated: bool,
}

impl AccessibilityTree {
    pub fn new(root: AccessibilityNode) -> Self {
        Self {
            entries: vec![TreeEntry {
                parent: None,
                depth: 0,
                node: root,
            }],
            truncated: false,
        }
    }

    pub fn push_child(&mut self, parent: usize, node: AccessibilityNode) -> Option<usize> {
        let depth = self.entries.get(parent)?.depth + 1;
        if depth > MAX_TREE_DEPTH || self.entries.len() >= MAX_TREE_NODES {
            self.truncated = true;
            return None;
        }
        let index = self.entries.len();
        self.entries.push(TreeEntry {
            parent: Some(parent),
            depth,
            node,
        });
        Some(index)
    }

    pub fn entries(&self) -> &[TreeEntry] {
        &self.entries
    }
    pub(super) fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WindowObservation {
    pub screenshot: ScreenshotRef,
    pub accessibility: AccessibilityTree,
}

impl WindowObservation {
    pub fn digest(&self) -> String {
        // All fields serialize to infallible JSON primitives or ordered structs/sequences.
        digest(&serde_json::to_vec(self).expect("window observation is serializable"))
    }
}
