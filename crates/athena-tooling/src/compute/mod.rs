//! Project-scoped local, SSH and scheduler compute.
#![forbid(unsafe_code)]

pub mod slurm;
pub mod ssh;
pub mod transfer;

use athena_core::{
    engineering::ExecutionStatus,
    v040::{ComputeTarget, ComputeTargetKind, ExecutionReceipt, JobRef, ProvenanceRef},
    EngineError,
};
use serde::Serialize;
use ssh::{
    CommandOutput, LoopbackTransport, OpenSshCliTransport, OutputSink, SshHostConfig, SshTransport,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub type Result<T> = std::result::Result<T, EngineError>;
fn invalid() -> EngineError {
    EngineError::new(
        "compute_invalid",
        "Invalid compute endpoint, scope or request.",
    )
}
fn protocol() -> EngineError {
    EngineError::new(
        "compute_protocol",
        "Compute endpoint returned an invalid response.",
    )
}
fn integrity() -> EngineError {
    EngineError::new(
        "compute_integrity",
        "Transfer content does not match its pin or checkpoint.",
    )
}

fn safe_component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn validate_relative(path: &str, directory: bool) -> Result<()> {
    if directory && path == "." {
        return Ok(());
    }
    if path.len() > 4096
        || !path
            .split('/')
            .all(|s| safe_component(s) && !s.starts_with(".athena-"))
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_root(path: &Path) -> Result<&str> {
    let s = path.to_str().ok_or_else(invalid)?;
    validate_relative(s.strip_prefix('/').ok_or_else(invalid)?, false)?;
    Ok(s)
}
fn validate_argv(argv: &[String]) -> Result<()> {
    let program = argv.first().ok_or_else(invalid)?;
    let name = program.strip_prefix('/').unwrap_or(program);
    validate_relative(name, false)?;
    if argv.len() > 256
        || argv
            .iter()
            .any(|s| s.len() > 16384 || s.chars().any(char::is_control))
        || argv.iter().map(String::len).sum::<usize>() > 65536
    {
        return Err(invalid());
    }
    Ok(())
}

fn record_digest(value: impl Serialize) -> String {
    crate::digest(&serde_json::to_vec(&value).expect("serializable compute record"))
}

// Constant program text. All request data travels in separate argv slots or on stdin.
// Directory descriptors keep lookups anchored even if a component is replaced by a link.
const WORKSPACE: &str = r#"
import os, sys, stat
DIR = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
def directory(parts, fd):
    for part in parts:
        if not part or part in ('.', '..') or '/' in part:
            raise ValueError()
        child = os.open(part, DIR, dir_fd=fd)
        os.close(fd)
        fd = child
    return fd

def workspace():
    root, project, subdir = sys.argv[1:4]
    del sys.argv[1:4]
    parts = root[1:].split('/') + [project]
    if subdir != '.':
        parts.extend(subdir.split('/'))
    fd = directory(parts, os.open('/', DIR))
    os.fchdir(fd)
    os.close(fd)
    if os.getcwd() != '/' + '/'.join(parts):
        raise ValueError()

def regular(parent, name, flags, mode=0o600):
    fd = os.open(name, flags | os.O_NOFOLLOW | os.O_NONBLOCK, mode, dir_fd=parent)
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        os.close(fd)
        raise ValueError()
    return fd
"#;
fn scoped_argv(
    root: &Path,
    project: &str,
    work_dir: &str,
    program: &str,
    args: &[String],
) -> Result<Vec<String>> {
    if !safe_component(project) || project.starts_with(".athena-") {
        return Err(invalid());
    }
    validate_relative(work_dir, true)?;
    let script = format!("{WORKSPACE}\n{program}\ntry:\n    workspace()\n    action()\nexcept Exception:\n    sys.exit(125)\n");
    let mut argv = vec![
        "/usr/bin/python3".into(),
        "-I".into(),
        "-c".into(),
        script,
        validate_root(root)?.into(),
        project.into(),
        work_dir.into(),
    ];
    argv.extend_from_slice(args);
    Ok(argv)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ComputeOrigin {
    Local,
    Fixture,
    Ssh,
    LiveScheduler,
}
impl ComputeOrigin {
    fn label(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Fixture => "fixture",
            Self::Ssh => "ssh",
            Self::LiveScheduler => "live_scheduler",
        }
    }
}

pub struct ComputeBroker<T> {
    target: ComputeTarget,
    root: PathBuf,
    transport: T,
    origin: ComputeOrigin,
    scope: String,
}

impl ComputeBroker<LoopbackTransport> {
    pub fn local(target: ComputeTarget, root: PathBuf) -> Result<Self> {
        if !matches!(
            target.kind,
            ComputeTargetKind::LocalCpu | ComputeTargetKind::LocalGpu
        ) {
            return Err(invalid());
        }
        Self::new(
            target,
            root,
            LoopbackTransport::default(),
            ComputeOrigin::Local,
            "localhost",
        )
    }
}
impl ComputeBroker<OpenSshCliTransport> {
    pub fn connect(target: ComputeTarget, config: SshHostConfig) -> Result<Self> {
        if matches!(
            target.kind,
            ComputeTargetKind::LocalCpu | ComputeTargetKind::LocalGpu
        ) {
            return Err(invalid());
        }
        let root = config.remote_root.clone();
        let endpoint = record_digest((&config.user, &config.host, config.port));
        let origin = if target.kind == ComputeTargetKind::SlurmCluster {
            ComputeOrigin::LiveScheduler
        } else {
            ComputeOrigin::Ssh
        };
        Self::new(
            target,
            root,
            OpenSshCliTransport::new(config)?,
            origin,
            &endpoint,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEnvironment {
    pub platform: String,
    pub architecture: String,
    pub scheduler_available: bool,
    pub gpu_devices: Vec<String>,
    pub origin: ComputeOrigin,
}
const DISCOVER: &str = r#"
import json, platform, shutil
def action():
    print(json.dumps([platform.system(), platform.machine(),
        all(shutil.which(p) for p in ('sbatch','squeue','sacct','scancel')),
        bool(shutil.which('nvidia-smi'))]))
"#;
const EXEC: &str = "\ndef action():\n    os.execvp(sys.argv[1], sys.argv[1:])\n";

#[derive(Clone, Serialize)]
pub struct ComputeJobSpec {
    pub job_id: String,
    pub project_id: String,
    pub work_dir: String,
    pub argv: Vec<String>,
}
impl ComputeJobSpec {
    pub fn validate(&self) -> Result<()> {
        if !safe_component(&self.job_id) || !safe_component(&self.project_id) {
            return Err(invalid());
        }
        validate_relative(&self.work_dir, true)?;
        validate_argv(&self.argv)
    }
}

/// Observed job state and evidence from one dispatch or scheduler observation.
#[derive(Clone, Debug)]
pub struct JobLifecycle {
    job: JobRef,
    origin: ComputeOrigin,
    input_digest: String,
    output_digests: Vec<String>,
    exit_code: Option<i32>,
}
impl JobLifecycle {
    pub fn job(&self) -> &JobRef {
        &self.job
    }
    pub fn origin(&self) -> ComputeOrigin {
        self.origin
    }
    pub fn receipt(&self, started_at: &str, finished_at: &str) -> Result<ExecutionReceipt> {
        let summary = format!("{} compute job {:?}", self.origin.label(), self.job.state);
        let receipt = ExecutionReceipt {
            receipt_id: record_digest((
                &self.job,
                self.origin,
                &self.input_digest,
                &self.output_digests,
                self.exit_code,
                started_at,
                finished_at,
            )),
            invocation_id: self.job.job_id.clone(),
            project_id: self.job.project_id.clone(),
            status: self.job.state,
            started_at: started_at.into(),
            finished_at: finished_at.into(),
            output_digests: self.output_digests.clone(),
            exit_code: self.exit_code,
            summary,
            provenance: ProvenanceRef {
                project_id: self.job.project_id.clone(),
                source_kind: self.origin.label().into(),
                source_id: self.job.target_id.clone(),
                digest: Some(self.input_digest.clone()),
                tool_version: Some(env!("CARGO_PKG_VERSION").into()),
                seed: None,
                recorded_at: Some(finished_at.into()),
            },
        };
        receipt.validate()?;
        Ok(receipt)
    }
}

impl<T: SshTransport> ComputeBroker<T> {
    pub fn fixture(target: ComputeTarget, root: PathBuf, transport: T) -> Result<Self> {
        Self::new(target, root, transport, ComputeOrigin::Fixture, "fixture")
    }

    fn new(
        target: ComputeTarget,
        root: PathBuf,
        transport: T,
        origin: ComputeOrigin,
        endpoint: &str,
    ) -> Result<Self> {
        target.validate()?;
        if !target.host_key_verification_required() {
            return Err(invalid());
        }
        let scope = record_digest((&target, validate_root(&root)?, origin, endpoint));
        Ok(Self {
            target,
            root,
            transport,
            origin,
            scope,
        })
    }

    pub fn target(&self) -> &ComputeTarget {
        &self.target
    }
    pub fn origin(&self) -> ComputeOrigin {
        self.origin
    }

    async fn invoke(
        &self,
        argv: &[String],
        input: &[u8],
        replay_safe: bool,
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<CommandOutput> {
        for attempt in 0..3 {
            if cancel.is_cancelled() {
                return Err(crate::cancelled());
            }
            match self.transport.attempt(argv, input, cancel, sink).await {
                Err(e) if e.code == "compute_disconnect" && replay_safe && attempt < 2 => {
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(crate::cancelled()),
                        _ = tokio::time::sleep(Duration::from_millis(50 << attempt)) => {}
                    }
                }
                result => return result,
            }
        }
        unreachable!()
    }

    async fn checked(
        &self,
        argv: &[String],
        input: &[u8],
        replay_safe: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let out = self
            .invoke(argv, input, replay_safe, cancel, &|_, _| {})
            .await?;
        if out.exit_code != Some(0) {
            return Err(protocol());
        }
        Ok(out.stdout)
    }

    pub async fn discover(
        &self,
        project: &str,
        cancel: &CancellationToken,
    ) -> Result<RemoteEnvironment> {
        let argv = scoped_argv(&self.root, project, ".", DISCOVER, &[])?;
        let data = self.checked(&argv, &[], true, cancel).await?;
        let (platform, architecture, scheduler_available, nvidia): (String, String, bool, bool) =
            serde_json::from_slice(&data).map_err(|_| protocol())?;
        let mut gpu_devices = Vec::new();
        if nvidia {
            let argv = scoped_argv(
                &self.root,
                project,
                ".",
                EXEC,
                &[
                    "nvidia-smi".into(),
                    "--query-gpu=name".into(),
                    "--format=csv,noheader".into(),
                ],
            )?;
            let output = self.invoke(&argv, &[], true, cancel, &|_, _| {}).await?;
            if output.exit_code == Some(0) {
                gpu_devices.extend(
                    std::str::from_utf8(&output.stdout)
                        .map_err(|_| protocol())?
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                );
            }
        }
        Ok(RemoteEnvironment {
            platform,
            architecture,
            scheduler_available,
            gpu_devices,
            origin: self.origin,
        })
    }

    /// Direct process targets. Scheduler jobs have a separate submit/poll lifecycle.
    pub async fn run(
        &self,
        spec: &ComputeJobSpec,
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<JobLifecycle> {
        spec.validate()?;
        if self.target.kind == ComputeTargetKind::SlurmCluster {
            return Err(invalid());
        }
        if matches!(
            self.target.kind,
            ComputeTargetKind::LocalGpu | ComputeTargetKind::RemoteGpuServer
        ) && self
            .discover(&spec.project_id, cancel)
            .await?
            .gpu_devices
            .is_empty()
        {
            return Err(EngineError::new(
                "compute_gpu_unavailable",
                "No accessible NVIDIA GPU was discovered.",
            ));
        }
        let argv = scoped_argv(
            &self.root,
            &spec.project_id,
            &spec.work_dir,
            EXEC,
            &spec.argv,
        )?;
        let result = self.invoke(&argv, &[], false, cancel, sink).await;
        let (state, exit_code, output_digests) = match result {
            Ok(out) => (
                if out.exit_code == Some(0) {
                    ExecutionStatus::Completed
                } else {
                    ExecutionStatus::Failed
                },
                out.exit_code,
                vec![crate::digest(&out.stdout), crate::digest(&out.stderr)],
            ),
            Err(e) if e.code == "cancelled" => (ExecutionStatus::Cancelled, None, vec![]),
            Err(e) if e.code == "tool_timeout" => (ExecutionStatus::TimedOut, None, vec![]),
            Err(e) if matches!(e.code, "compute_disconnect" | "compute_ssh") => {
                (ExecutionStatus::Interrupted, None, vec![])
            }
            Err(e) => return Err(e),
        };
        Ok(JobLifecycle {
            job: JobRef {
                job_id: spec.job_id.clone(),
                project_id: spec.project_id.clone(),
                target_id: self.target.target_id.clone(),
                remote_job_id: None,
                state,
            },
            origin: self.origin,
            input_digest: record_digest((&self.scope, spec)),
            output_digests,
            exit_code,
        })
    }
}
