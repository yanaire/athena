//! Outer launcher policies. A declaration is portable metadata, not a host attestation.
use serde::Serialize;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyVerification {
    Verified,
    Declared,
    #[serde(rename = "unverified_by_host_os")]
    UnverifiedByHostOS,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemPolicy {
    HostPermissions,
    WritesInCanonicalWorkdir,
    LandlockWhenAvailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicy {
    HostPermissions,
    Deny,
}

/// Required Windows launch contract. A Job Object controls lifetime and resource
/// use. Security isolation also requires a Restricted Token and an AppContainer.
/// All three must be in place before any tool code runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WindowsIsolation {
    pub kill_process_tree_on_job_close: bool,
    pub restricted_token_required: bool,
    pub app_container_required: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformIsolation {
    ProcessGroup,
    SeatbeltAndProcessGroup,
    WindowsJobObject(WindowsIsolation),
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ResourceLimits {
    pub timeout: Duration,
    /// Independent cap for each captured pipe.
    pub max_stream_bytes: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerPolicy {
    Native,
    RegisteredCli,
    ManagedPython { cpu_seconds: u64, memory_mib: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ExecutionPolicy {
    pub platform: Platform,
    pub isolation: PlatformIsolation,
    pub filesystem: FilesystemPolicy,
    pub network: NetworkPolicy,
    pub clear_inherited_environment: bool,
    pub limits: ResourceLimits,
    pub worker: WorkerPolicy,
}

impl ExecutionPolicy {
    pub fn for_platform(platform: Platform, worker: WorkerPolicy, limits: ResourceLimits) -> Self {
        use FilesystemPolicy::*;
        let (filesystem, network) = match platform {
            Platform::MacOs | Platform::Windows => (WritesInCanonicalWorkdir, NetworkPolicy::Deny),
            Platform::Linux if matches!(worker, WorkerPolicy::ManagedPython { .. }) => {
                (LandlockWhenAvailable, NetworkPolicy::Deny)
            }
            Platform::Linux | Platform::Other => (HostPermissions, NetworkPolicy::HostPermissions),
        };
        Self {
            platform,
            isolation: platform.required_isolation(),
            filesystem,
            network,
            clear_inherited_environment: true,
            limits,
            worker,
        }
    }

    /// Identifies the launcher rules and limits, independently of ephemeral work paths.
    pub fn hash(&self) -> String {
        crate::digest(&serde_json::to_vec(&(1, self)).expect("serializable launcher policy"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: ResourceLimits = ResourceLimits {
        timeout: Duration::from_secs(3),
        max_stream_bytes: 256,
    };

    #[test]
    fn windows_lifetime_and_security_requirements_are_independent() {
        let p = ExecutionPolicy::for_platform(Platform::Windows, WorkerPolicy::Native, LIMITS);
        let PlatformIsolation::WindowsJobObject(required) = p.isolation else {
            panic!("missing Windows policy")
        };
        assert!(required.kill_process_tree_on_job_close);
        assert!(required.restricted_token_required && required.app_container_required);
        assert_eq!(p.filesystem, FilesystemPolicy::WritesInCanonicalWorkdir);
        assert_eq!(p.network, NetworkPolicy::Deny);
        assert_ne!(
            p.platform.declaration_status(),
            PolicyVerification::Verified
        );
    }

    #[test]
    fn linux_native_and_managed_policies_describe_different_permissions() {
        let native = ExecutionPolicy::for_platform(Platform::Linux, WorkerPolicy::Native, LIMITS);
        let managed = ExecutionPolicy::for_platform(
            Platform::Linux,
            WorkerPolicy::ManagedPython {
                cpu_seconds: 4,
                memory_mib: 256,
            },
            LIMITS,
        );
        assert_eq!(native.network, NetworkPolicy::HostPermissions);
        assert_eq!(native.filesystem, FilesystemPolicy::HostPermissions);
        assert_eq!(managed.network, NetworkPolicy::Deny);
        assert_eq!(managed.filesystem, FilesystemPolicy::LandlockWhenAvailable);
        assert_eq!(native.isolation, PlatformIsolation::ProcessGroup);
        assert_ne!(native.hash(), managed.hash());
        let mut changed = native.clone();
        changed.limits.max_stream_bytes += 1;
        assert_ne!(native.hash(), changed.hash());
        changed = native.clone();
        changed.limits.timeout += Duration::from_millis(1);
        assert_ne!(native.hash(), changed.hash());
    }

    #[test]
    fn macos_declares_sandboxed_writes_network_denial_and_scrubbed_environment() {
        let p = ExecutionPolicy::for_platform(Platform::MacOs, WorkerPolicy::Native, LIMITS);
        assert_eq!(p.isolation, PlatformIsolation::SeatbeltAndProcessGroup);
        assert!(p.clear_inherited_environment);
        assert_eq!(p.network, NetworkPolicy::Deny);
        assert_eq!(p.filesystem, FilesystemPolicy::WritesInCanonicalWorkdir);
        if Platform::host() != Platform::MacOs {
            assert_eq!(
                p.platform.declaration_status(),
                PolicyVerification::UnverifiedByHostOS
            );
        }
    }
}
