//! Route selection and platform contracts. Platform descriptors advertise intended interfaces only.
use super::ComputerUseError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AutomationTier {
    OfficialApiOrMcp,
    CliOrSdk,
    ScriptAutomation,
    ComputerUse,
}

const PRIORITY: [AutomationTier; 4] = [
    AutomationTier::OfficialApiOrMcp,
    AutomationTier::CliOrSdk,
    AutomationTier::ScriptAutomation,
    AutomationTier::ComputerUse,
];

/// The host supplies the available tiers for this particular task. A justified explicit
/// request can override their order, but cannot make an unavailable adapter available.
#[derive(Debug)]
pub struct ExecutionLadder {
    selected: AutomationTier,
    justification: Option<String>,
}

impl ExecutionLadder {
    pub fn select(
        available: &[AutomationTier],
        computer_use_request: Option<&str>,
    ) -> Result<Self, ComputerUseError> {
        if let Some(reason) = computer_use_request {
            if reason.trim().is_empty() {
                return Err(ComputerUseError::MissingJustification);
            }
            if !available.contains(&AutomationTier::ComputerUse) {
                return Err(ComputerUseError::TierUnavailable);
            }
            return Ok(Self {
                selected: AutomationTier::ComputerUse,
                justification: Some(reason.trim().to_owned()),
            });
        }
        let selected = PRIORITY
            .into_iter()
            .find(|tier| available.contains(tier))
            .ok_or(ComputerUseError::TierUnavailable)?;
        Ok(Self {
            selected,
            justification: None,
        })
    }

    pub fn selected(&self) -> AutomationTier {
        self.selected
    }
    pub fn justification(&self) -> Option<&str> {
        self.justification.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostVerification {
    VerifiedOnHost,
    UnverifiedOnLinuxHost,
    UnverifiedOnHost,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum BackendActivation {
    DisabledByDefault,
}

#[derive(Debug)]
pub struct PlatformDescriptor {
    pub accessibility: &'static str,
    pub capture: &'static str,
    pub targeting: &'static str,
    pub verification: HostVerification,
    pub activation: BackendActivation,
}

impl Platform {
    pub fn descriptor(self) -> PlatformDescriptor {
        let (accessibility, capture, targeting) = match self {
            Self::MacOs => (
                "Accessibility API (AXUIElement)",
                "ScreenCaptureKit",
                "App/window discovery and window-scoped control",
            ),
            Self::Windows => (
                "UI Automation (UIA)",
                "Windows Graphics Capture (WGC)",
                "Window-scoped control",
            ),
        };
        PlatformDescriptor {
            accessibility,
            capture,
            targeting,
            activation: BackendActivation::DisabledByDefault,
            // Even building on the target OS does not constitute a native GUI test.
            verification: if cfg!(target_os = "linux") {
                HostVerification::UnverifiedOnLinuxHost
            } else {
                HostVerification::UnverifiedOnHost
            },
        }
    }
}
