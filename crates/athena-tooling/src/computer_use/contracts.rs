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
/// request records operator intent. Execution always uses the highest available tier.
#[derive(Debug)]
pub struct ExecutionLadder {
    highest_available: AutomationTier,
    justification: Option<String>,
}

impl ExecutionLadder {
    pub fn select(
        available: &[AutomationTier],
        computer_use_request: Option<&str>,
    ) -> Result<Self, ComputerUseError> {
        let justification = match computer_use_request.map(str::trim) {
            Some("") => return Err(ComputerUseError::MissingJustification),
            Some(_) if !available.contains(&AutomationTier::ComputerUse) => {
                return Err(ComputerUseError::TierUnavailable)
            }
            reason => reason.map(str::to_owned),
        };
        let highest_available = PRIORITY
            .into_iter()
            .find(|tier| available.contains(tier))
            .ok_or(ComputerUseError::TierUnavailable)?;
        Ok(Self {
            highest_available,
            justification,
        })
    }

    /// Historical selection for review, including an explicit operator request.
    pub fn selected(&self) -> AutomationTier {
        if self.justification.is_some() {
            AutomationTier::ComputerUse
        } else {
            self.highest_available
        }
    }

    /// Authoritative route for execution, including when the operator requested GUI.
    pub fn execution_tier(&self) -> AutomationTier {
        self.highest_available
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
