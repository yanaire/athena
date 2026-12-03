//! Outer launcher policies. A declaration is portable metadata, not a host attestation.
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub use athena_core::engineering::process::{
    Platform, PlatformIsolation, PolicyVerification, WindowsIsolation,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemPolicy {
    HostPermissions,
    WritesInCanonicalWorkdir,
    /// A read-only host mount with a writable workspace. Managed workers may
    /// further restrict reads with Landlock.
    ReadOnlyHostWithWritableWorkdir,
    LandlockWhenAvailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicy {
    HostPermissions,
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceLimits {
    pub timeout: Duration,
    /// Independent cap for each captured pipe.
    pub max_stream_bytes: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerPolicy {
    Native,
    RegisteredCli,
    ManagedPython { cpu_seconds: u64, memory_mib: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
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
                (ReadOnlyHostWithWritableWorkdir, NetworkPolicy::Deny)
            }
            Platform::Linux => (
                ReadOnlyHostWithWritableWorkdir,
                NetworkPolicy::HostPermissions,
            ),
            Platform::Other => (HostPermissions, NetworkPolicy::HostPermissions),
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

    /// Pin the filesystem policy the trusted native launcher can enforce here.
    pub fn for_native_host(limits: ResourceLimits) -> Self {
        let mut policy = Self::for_platform(Platform::host(), WorkerPolicy::Native, limits);
        if policy.platform == Platform::Linux && !super::process::bubblewrap_available() {
            policy.filesystem = FilesystemPolicy::HostPermissions;
        }
        policy
    }

    /// Identifies the launcher rules and limits, independently of ephemeral work paths.
    pub fn hash(&self) -> String {
        crate::digest(&serde_json::to_vec(&(2, self)).expect("serializable launcher policy"))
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
        assert_eq!(
            native.filesystem,
            FilesystemPolicy::ReadOnlyHostWithWritableWorkdir
        );
        assert_eq!(managed.network, NetworkPolicy::Deny);
        assert_eq!(managed.filesystem, native.filesystem);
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
