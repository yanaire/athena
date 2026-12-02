//! Serializable launch evidence shared by the launcher and persisted execution results.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Linux,
    #[serde(rename = "macos")]
    MacOs,
    Windows,
    Other,
}

impl Platform {
    pub fn host() -> Self {
        match std::env::consts::OS {
            "linux" => Self::Linux,
            "macos" => Self::MacOs,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }

    pub fn required_isolation(self) -> PlatformIsolation {
        match self {
            Self::MacOs => PlatformIsolation::SeatbeltAndProcessGroup,
            Self::Linux => PlatformIsolation::ProcessGroup,
            Self::Windows => PlatformIsolation::WindowsJobObject(WindowsIsolation {
                kill_process_tree_on_job_close: true,
                restricted_token_required: true,
                app_container_required: true,
            }),
            Self::Other => PlatformIsolation::Unsupported,
        }
    }

    /// A matching build target alone provides no runtime evidence.
    pub fn declaration_status(self) -> PolicyVerification {
        if self == Self::host() {
            PolicyVerification::Declared
        } else {
            PolicyVerification::UnverifiedByHostOS
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PolicyVerification {
    Verified,
    Declared,
    #[serde(rename = "unverified_by_host_os")]
    UnverifiedByHostOS,
}

/// Required Windows launch contract. A Job Object controls lifetime and resource
/// use. Security isolation also requires a Restricted Token and an AppContainer.
/// All three must be in place before any tool code runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WindowsIsolation {
    pub kill_process_tree_on_job_close: bool,
    pub restricted_token_required: bool,
    pub app_container_required: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlatformIsolation {
    ProcessGroup,
    SeatbeltAndProcessGroup,
    WindowsJobObject(WindowsIsolation),
    Unsupported,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ExecutionReceipt {
    pub program: PathBuf,
    pub tool_id: String,
    pub platform: Platform,
    pub isolation_level: PlatformIsolation,
    /// Evidence for the outer process boundary only. In particular a Linux
    /// process group makes no assertion about network or filesystem access.
    pub isolation_verification: PolicyVerification,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u128,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
    /// False if cleanup closed a pipe before observing EOF. Counts and hashes
    /// always cover exactly the captured bytes.
    pub streams_complete: bool,
    pub policy_hash: String,
}
