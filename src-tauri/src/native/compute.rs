//! Wave 8 registers these commands and one managed ComputeService per desktop.
#![forbid(unsafe_code)]

use super::{require_selected_project, NativeHost, Result};
use athena_core::{
    engineering::Receipt,
    v040::{ComputeTarget, ComputeTargetKind},
    EngineError,
};
use athena_runtime::CancellationToken;
use athena_storage::publication::MAX_PUBLICATION_BYTES;
use athena_tooling::compute::{
    slurm::{sbatch_script, SlurmJobSpec},
    ssh::{AuthBrokerRef, LoopbackTransport, SshHostConfig, SshTransport},
    ComputeBroker, RemoteEnvironment,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tauri::State;
use tempfile::{NamedTempFile, TempDir};
use uuid::Uuid;

const CHUNK: usize = 64 * 1024;
const LOG_LIMIT: usize = 64 * 1024;

fn invalid() -> EngineError {
    EngineError::new("compute_invalid", "Invalid compute request.")
}
fn storage(_: impl std::fmt::Display) -> EngineError {
    EngineError::new("compute_storage", "Compute state is unavailable.")
}
fn pending() -> EngineError {
    EngineError::new(
        "compute_pending",
        "Real lab execution is pending acceptance.",
    )
}
fn lock<T>(m: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    m.lock().map_err(storage)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn segment(s: &str) -> bool {
    s.len() <= 64
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(path);
    match created {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result.map_err(storage)?,
    }
    if !fs::symlink_metadata(path).map_err(storage)?.is_dir() {
        return Err(invalid());
    }
    Ok(())
}
fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(invalid)?;
    let mut file = NamedTempFile::new_in(parent).map_err(storage)?;
    file.write_all(bytes).map_err(storage)?;
    file.as_file().sync_all().map_err(storage)?;
    file.persist(path).map_err(storage)?;
    #[cfg(unix)]
    File::open(parent)
        .and_then(|d| d.sync_all())
        .map_err(storage)?;
    Ok(())
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    save(path, &serde_json::to_vec(value).map_err(storage)?)
}
fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_reader(File::open(path).map_err(storage)?).map_err(storage)
}
fn unix_runner() -> Result<()> {
    if cfg!(unix) {
        Ok(())
    } else {
        Err(EngineError::new(
            "compute_platform",
            "This execution adapter requires a Unix host.",
        ))
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum TargetKind {
    LocalCpu,
    LocalGpu,
    RemoteSsh,
    SlurmCluster,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum ExecutionOrigin {
    LocalDirect,
    SimulatedFixture,
    RealRemoteSsh,
    RealSlurmCluster,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Endpoint {
    host: String,
    user: String,
    port: u16,
    remote_root: String,
}
impl Endpoint {
    fn validate(&self) -> Result<()> {
        let dns = self.host.len() <= 253
            && self.host.split('.').all(|s| {
                (1..=63).contains(&s.len())
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        let root = self.remote_root.strip_prefix('/').ok_or_else(invalid)?;
        if !(dns || self.host.parse::<std::net::Ipv6Addr>().is_ok())
            || !segment(&self.user)
            || self.port == 0
            || root.len() > 4095
            || !root.split('/').all(|part| {
                !part.is_empty()
                    && part.len() <= 255
                    && !matches!(part, "." | "..")
                    && !part.starts_with('-')
                    && !part.starts_with(".athena-")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn config(&self, path: PathBuf) -> SshHostConfig {
        SshHostConfig {
            host: self.host.clone(),
            user: self.user.clone(),
            port: self.port,
            remote_root: self.remote_root.clone().into(),
            known_hosts_path: path,
            auth: AuthBrokerRef::SshAgent,
            strict_host_key_checking: "yes".into(),
            connect_timeout_secs: 4,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Registration {
    target_id: String,
    kind: TargetKind,
    #[serde(default)]
    fixture: bool,
    endpoint: Option<Endpoint>,
}
impl Registration {
    fn origin(&self) -> Result<ExecutionOrigin> {
        if !segment(&self.target_id) {
            return Err(invalid());
        }
        match (self.kind, self.fixture, &self.endpoint) {
            (TargetKind::LocalCpu | TargetKind::LocalGpu, false, None) => {
                Ok(ExecutionOrigin::LocalDirect)
            }
            (TargetKind::SlurmCluster, true, None) => Ok(ExecutionOrigin::SimulatedFixture),
            (TargetKind::RemoteSsh | TargetKind::SlurmCluster, false, Some(e)) => {
                e.validate()?;
                Ok(if self.kind == TargetKind::RemoteSsh {
                    ExecutionOrigin::RealRemoteSsh
                } else {
                    ExecutionOrigin::RealSlurmCluster
                })
            }
            _ => Err(invalid()),
        }
    }
    fn broker_target(&self) -> Result<ComputeTarget> {
        ComputeTarget::new(
            &self.target_id,
            match self.kind {
                TargetKind::LocalCpu => ComputeTargetKind::LocalCpu,
                TargetKind::LocalGpu => ComputeTargetKind::LocalGpu,
                TargetKind::RemoteSsh => ComputeTargetKind::SshHost,
                TargetKind::SlurmCluster => ComputeTargetKind::SlurmCluster,
            },
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Target {
    project_id: String,
    registration: Registration,
    origin: ExecutionOrigin,
    connection: String,
    fingerprint: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct TargetRecord {
    view: Target,
    known_hosts: Option<String>,
}
impl TargetRecord {
    fn pinned_config(&self) -> Result<(NamedTempFile, SshHostConfig)> {
        let line = self.known_hosts.as_ref().ok_or_else(|| {
            EngineError::new("compute_pin_required", "Approve the SSH host key first.")
        })?;
        let mut pin = NamedTempFile::new().map_err(storage)?;
        pin.write_all(line.as_bytes()).map_err(storage)?;
        let path = pin.path().canonicalize().map_err(storage)?;
        let config = self
            .view
            .registration
            .endpoint
            .as_ref()
            .ok_or_else(invalid)?
            .config(path);
        Ok((pin, config))
    }
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Discovery {
    target: Target,
    platform: String,
    architecture: String,
    gpu_devices: Vec<String>,
    scheduler_available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Submission {
    job_id: String,
    target_id: String,
    samples: u32,
    interval_ms: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum JobState {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    project_id: String,
    job_id: String,
    target_id: String,
    state: JobState,
    origin: ExecutionOrigin,
    result_sha256: Option<String>,
    result_bytes: Option<usize>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Logs {
    job: Job,
    stdout: String,
    stderr: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checkpoint {
    sha256: String,
    quota: usize,
    offset: usize,
    prefix_sha256: String,
    publication_name: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Download {
    project_id: String,
    job_id: String,
    offset: usize,
    receipt: Option<Receipt>,
}

#[derive(Clone)]
struct Live {
    cancel: CancellationToken,
    done: CancellationToken,
}

pub(crate) struct ComputeService {
    host: Arc<NativeHost>,
    base: PathBuf,
    // Serialize short record operations. Workers run and cancel outside this lock.
    live: Arc<Mutex<HashMap<PathBuf, Live>>>,
}
impl ComputeService {
    #[allow(dead_code)] // Constructed by the Wave 8 desktop registration.
    pub(crate) fn new(host: Arc<NativeHost>, database: &Path) -> Self {
        Self {
            host,
            base: database.with_extension("v040"),
            live: Default::default(),
        }
    }
    fn dir(&self, project: &str) -> Result<PathBuf> {
        if !segment(project) {
            return Err(invalid());
        }
        require_selected_project(&self.host.store, project)?;
        let parent = self.base.join(project);
        for dir in [&self.base, &parent, &parent.join("compute")] {
            directory(dir)?;
        }
        self.host.store.v040_project_dir(project, "compute")
    }
    fn target_path(&self, project: &str, id: &str) -> Result<PathBuf> {
        if !segment(id) {
            return Err(invalid());
        }
        // Hash the identifier so case-insensitive filesystems preserve case-sensitive identity.
        Ok(self
            .dir(project)?
            .join(format!("target-{}.json", digest(id.as_bytes()))))
    }
    fn record(&self, project: &str, id: &str) -> Result<TargetRecord> {
        let r: TargetRecord = read_json(&self.target_path(project, id)?)?;
        if r.view.project_id != project
            || r.view.registration.target_id != id
            || r.view.registration.origin()? != r.view.origin
        {
            return Err(invalid());
        }
        Ok(r)
    }
    fn register(&self, project: &str, registration: Registration) -> Result<Target> {
        let _guard = lock(&self.live)?;
        let path = self.target_path(project, &registration.target_id)?;
        if path.try_exists().map_err(storage)? {
            return Err(EngineError::new(
                "compute_duplicate_target",
                "Target ID already registered.",
            ));
        }
        let origin = registration.origin()?;
        let connection = if registration.endpoint.is_some() {
            "ApprovalRequired"
        } else {
            "Unprobed"
        }
        .into();
        let record = TargetRecord {
            view: Target {
                project_id: project.into(),
                registration,
                origin,
                connection,
                fingerprint: None,
            },
            known_hosts: None,
        };
        write_json(&path, &record)?;
        Ok(record.view)
    }
    fn list(&self, project: &str) -> Result<Vec<Target>> {
        let mut views = vec![];
        for entry in fs::read_dir(self.dir(project)?).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            if entry.file_name().to_string_lossy().starts_with("target-") {
                let record: TargetRecord = read_json(&entry.path())?;
                if record.view.project_id != project {
                    return Err(invalid());
                }
                views.push(record.view);
            }
        }
        views.sort_by(|a, b| a.registration.target_id.cmp(&b.registration.target_id));
        Ok(views)
    }
    fn approve(&self, project: &str, id: &str, line: &str, fingerprint: &str) -> Result<Target> {
        unix_runner()?;
        let _guard = lock(&self.live)?;
        let mut record = self.record(project, id)?;
        if line.len() > 16384
            || line.chars().any(char::is_control)
            || line.split_ascii_whitespace().count() != 3
        {
            return Err(invalid());
        }
        record.known_hosts = Some(format!("{}\n", line.trim()));
        let (_guard, config) = record.pinned_config()?;
        config.validate()?;
        let out = Command::new("/usr/bin/ssh-keygen")
            .env_clear()
            .args(["-l", "-E", "sha256", "-f"])
            .arg(&config.known_hosts_path)
            .stdin(Stdio::null())
            .output()
            .map_err(storage)?;
        let output = String::from_utf8(out.stdout).map_err(storage)?;
        if !out.status.success()
            || !fingerprint.starts_with("SHA256:")
            || output.split_ascii_whitespace().nth(1) != Some(fingerprint)
        {
            return Err(EngineError::new(
                "compute_pin_mismatch",
                "The host key differs from the reviewed SHA-256 fingerprint.",
            ));
        }
        record.view.fingerprint = Some(fingerprint.into());
        record.view.connection = "Pinned".into();
        write_json(&self.target_path(project, id)?, &record)?;
        Ok(record.view)
    }

    async fn discover(&self, project: &str, id: &str) -> Result<Discovery> {
        let mut record = self.record(project, id)?;
        unix_runner()?;
        let target = record.view.registration.broker_target()?;
        let token = CancellationToken::new();
        let probe = async {
            if record.view.registration.endpoint.is_some() {
                let (_pin, config) = record.pinned_config()?;
                ComputeBroker::connect(target, config)?
                    .discover(project, &token)
                    .await
            } else {
                let (_scratch, root) = scratch(project)?;
                let broker = if record.view.origin == ExecutionOrigin::SimulatedFixture {
                    ComputeBroker::fixture(target, root, LoopbackTransport::default())?
                } else {
                    ComputeBroker::local(target, root)?
                };
                broker.discover(project, &token).await
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(20), probe)
            .await
            .unwrap_or_else(|_| {
                Err(EngineError::new(
                    "compute_timeout",
                    "Environment probe timed out.",
                ))
            });
        let _guard = lock(&self.live)?;
        let current = self.record(project, id)?;
        if current.known_hosts != record.known_hosts {
            return Err(EngineError::new(
                "compute_pin_changed",
                "Host key changed during discovery.",
            ));
        }
        if record.view.registration.endpoint.is_some() && record.known_hosts.is_none() {
            return Err(result.err().unwrap_or_else(invalid));
        }
        record.view.connection = match &result {
            Ok(env)
                if record.view.registration.kind == TargetKind::LocalGpu
                    && env.gpu_devices.is_empty() =>
            {
                "GpuUnavailable"
            }
            Ok(_) => "Available",
            Err(_) => "Unavailable",
        }
        .into();
        write_json(&self.target_path(project, id)?, &record)?;
        let RemoteEnvironment {
            platform,
            architecture,
            scheduler_available,
            gpu_devices,
            ..
        } = result?;
        Ok(Discovery {
            target: record.view,
            platform,
            architecture,
            scheduler_available,
            gpu_devices,
        })
    }

    fn job_dir(&self, project: &str, id: &str) -> Result<PathBuf> {
        if !segment(id) {
            return Err(invalid());
        }
        Ok(self
            .dir(project)?
            .join(format!("job-{}", digest(id.as_bytes()))))
    }
    fn job(&self, project: &str, id: &str) -> Result<Job> {
        let dir = self.job_dir(project, id)?;
        let guard = lock(&self.live)?;
        let path = dir.join("record.json");
        let mut job: Job = read_json(&path)?;
        if job.project_id != project || job.job_id != id {
            return Err(invalid());
        }
        if job.state == JobState::Running && !guard.contains_key(&dir) {
            job.state = JobState::Interrupted;
            write_json(&path, &job)?;
        }
        Ok(job)
    }
    fn submit(&self, project: &str, request: Submission) -> Result<Job> {
        unix_runner()?;
        let record = self.record(project, &request.target_id)?;
        if record.view.registration.endpoint.is_some() {
            record.pinned_config()?;
            return Err(pending());
        }
        if !(1..=100000).contains(&request.samples)
            || request.interval_ms > 1000
            || u64::from(request.samples) * u64::from(request.interval_ms) > 120000
        {
            return Err(invalid());
        }
        let dir = self.job_dir(project, &request.job_id)?;
        let mut active = lock(&self.live)?;
        if active.len() >= 8 {
            return Err(EngineError::new(
                "compute_busy",
                "Eight compute jobs are active.",
            ));
        }
        // Exclusive creation reserves this non-replayable ID before any process starts.
        // Build the complete reservation in a private staging directory.
        let parent = dir.parent().ok_or_else(invalid)?;
        let stage = tempfile::tempdir_in(parent).map_err(storage)?;
        let job = Job {
            project_id: project.into(),
            job_id: request.job_id.clone(),
            target_id: request.target_id.clone(),
            state: JobState::Running,
            origin: record.view.origin,
            result_sha256: None,
            result_bytes: None,
        };
        write_json(&stage.path().join("record.json"), &job)?;
        for name in ["stdout", "stderr"] {
            save(&stage.path().join(name), &[])?;
        }
        if dir.try_exists().map_err(storage)? {
            return Err(EngineError::new(
                "compute_duplicate_job",
                "Job ID already reserved. Retrieve its status.",
            ));
        }
        fs::rename(stage.path(), &dir).map_err(storage)?;
        #[cfg(unix)]
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(storage)?;
        let live = Live {
            cancel: CancellationToken::new(),
            done: CancellationToken::new(),
        };
        active.insert(dir.clone(), live.clone());
        let registry = self.live.clone();
        let mut finished = job.clone();
        tokio::spawn(async move {
            let result = execute(
                &dir,
                &finished,
                record.view.registration.kind,
                &request,
                &live.cancel,
            )
            .await;
            finished.state = match result {
                Ok(bytes) => {
                    finished.result_sha256 = Some(digest(&bytes));
                    finished.result_bytes = Some(bytes.len());
                    JobState::Completed
                }
                Err(e) if e.code == "cancelled" => JobState::Cancelled,
                Err(e) => {
                    let _ = OpenOptions::new()
                        .append(true)
                        .open(dir.join("stderr"))
                        .and_then(|mut f| writeln!(f, "{}", e.message));
                    JobState::Failed
                }
            };
            if let Ok(mut active) = registry.lock() {
                // On storage failure the reservation remains and recovery reports Interrupted.
                let _ = write_json(&dir.join("record.json"), &finished);
                active.remove(&dir);
            }
            live.done.cancel();
        });
        Ok(job)
    }
    fn logs(&self, project: &str, id: &str) -> Result<Logs> {
        let job = self.job(project, id)?;
        let dir = self.job_dir(project, id)?;
        let read = |name| -> Result<String> {
            let mut bytes = Vec::new();
            File::open(dir.join(name))
                .map_err(storage)?
                .take(LOG_LIMIT as u64)
                .read_to_end(&mut bytes)
                .map_err(storage)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        Ok(Logs {
            job,
            stdout: read("stdout")?,
            stderr: read("stderr")?,
        })
    }
    async fn cancel(&self, project: &str, id: &str) -> Result<Job> {
        let dir = self.job_dir(project, id)?;
        let worker = lock(&self.live)?.get(&dir).cloned();
        if let Some(worker) = worker {
            worker.cancel.cancel();
            tokio::time::timeout(Duration::from_secs(5), worker.done.cancelled())
                .await
                .map_err(|_| {
                    EngineError::new(
                        "compute_cancel_unconfirmed",
                        "Process termination is unconfirmed.",
                    )
                })?;
        }
        self.job(project, id)
    }
    fn reconnect(&self, project: &str, id: &str) -> Result<Job> {
        // One durable observation. Never infer completion or reuse a PID after restart.
        self.job(project, id)
    }

    fn download(&self, project: &str, id: &str, sha256: &str, quota: usize) -> Result<Download> {
        let job = self.job(project, id)?;
        let size = job.result_bytes.ok_or_else(invalid)?;
        if job.state != JobState::Completed || job.result_sha256.as_deref() != Some(sha256) {
            return Err(EngineError::new(
                "compute_integrity",
                "Job result does not match its SHA-256 pin.",
            ));
        }
        if size > quota || quota > MAX_PUBLICATION_BYTES {
            return Err(EngineError::new(
                "compute_download_limit",
                "Result exceeds the approved byte limit.",
            ));
        }
        let dir = self.job_dir(project, id)?;
        // Each IPC commits at most one chunk. Calls may overlap or resume after restart.
        let _guard = lock(&self.live)?;
        let checkpoint = dir.join("download.json");
        let mut cp: Checkpoint = if checkpoint.try_exists().map_err(storage)? {
            read_json(&checkpoint)?
        } else {
            let cp = Checkpoint {
                sha256: sha256.into(),
                quota,
                offset: 0,
                prefix_sha256: digest(&[]),
                publication_name: format!("compute-{}.csv", Uuid::new_v4()),
            };
            write_json(&checkpoint, &cp)?;
            cp
        };
        if cp.sha256 != sha256 || cp.offset > size || size > cp.quota {
            return Err(invalid());
        }
        let integrity = || {
            EngineError::new(
                "compute_integrity",
                "Result or staging bytes changed during transfer.",
            )
        };
        let mut source = File::open(dir.join("result.csv")).map_err(storage)?;
        let mut stage = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("download.part"))
            .map_err(storage)?;
        if source.metadata().map_err(storage)?.len() != size as u64 {
            return Err(integrity());
        }
        // Revalidate both prefixes. Ignore any tail written before a crash but never checkpointed.
        let prefix = |file: &mut File| -> Result<Sha256> {
            let mut hash = Sha256::new();
            if io::copy(&mut file.take(cp.offset as u64), &mut hash).map_err(storage)?
                != cp.offset as u64
                || format!("{:x}", hash.clone().finalize()) != cp.prefix_sha256
            {
                return Err(integrity());
            }
            Ok(hash)
        };
        prefix(&mut source)?;
        let mut hash = prefix(&mut stage)?;
        stage.set_len(cp.offset as u64).map_err(storage)?;
        let mut chunk = vec![0; CHUNK.min(size - cp.offset)];
        source.read_exact(&mut chunk).map_err(storage)?;
        stage
            .write_all(&chunk)
            .and_then(|()| stage.sync_data())
            .map_err(storage)?;
        hash.update(&chunk);
        cp.offset += chunk.len();
        cp.prefix_sha256 = format!("{:x}", hash.finalize());
        write_json(&checkpoint, &cp)?;
        let receipt = if cp.offset == size {
            stage.seek(SeekFrom::Start(0)).map_err(storage)?;
            let mut bytes = Vec::with_capacity(size);
            stage
                .take(size as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(storage)?;
            if cp.prefix_sha256 != sha256 || digest(&bytes) != sha256 {
                return Err(integrity());
            }
            require_selected_project(&self.host.store, project)?;
            // Recover a committed publication even if the previous IPC lost its reply.
            Some(
                match self
                    .host
                    .store
                    .publication(project, &cp.publication_name, 1)
                {
                    Ok((receipt, _)) if receipt.sha256 == sha256 => receipt,
                    Ok(_) => return Err(integrity()),
                    Err(e) if e.code == "publication_not_found" => self.host.store.publish(
                        project,
                        &cp.publication_name,
                        "text/csv",
                        None,
                        &bytes,
                    )?,
                    Err(e) => return Err(e),
                },
            )
        } else {
            None
        };
        Ok(Download {
            project_id: project.into(),
            job_id: id.into(),
            offset: cp.offset,
            receipt,
        })
    }
}

// The broker accepts canonical POSIX roots. Keep execution scratch independent of
// desktop data paths (which can contain spaces), and only publish verified output.
fn scratch(project: &str) -> Result<(TempDir, PathBuf)> {
    unix_runner()?;
    let scratch = tempfile::tempdir_in("/tmp").map_err(storage)?;
    let root = scratch.path().canonicalize().map_err(storage)?;
    directory(&root.join(project))?;
    Ok((scratch, root))
}

// A renderer selects bounded sampling parameters. The host owns the program,
// arguments, output location and publication type.
const SAMPLER: &str = r#"import csv, os, subprocess, sys, time
from pathlib import Path
out, samples, interval, gpu = sys.argv[1:]
samples = int(samples)
sys.stdout = open(Path(out) / 'stdout', 'a', buffering=1)
sys.stderr = open(Path(out) / 'stderr', 'a', buffering=1)
print('Sampling started', flush=True)
print('Clock: monotonic_ns', file=sys.stderr)
with open('result.csv', 'x', newline='') as f:
    writer = csv.writer(f)
    writer.writerow(['sample', 'elapsed_ns'] + (['gpu_utilization_percent'] if gpu == '1' else []))
    start = time.monotonic_ns()
    for i in range(samples):
        row = [i, time.monotonic_ns() - start]
        if gpu == '1':
            value = subprocess.check_output(['nvidia-smi', '--id=0', '--query-gpu=utilization.gpu', '--format=csv,noheader,nounits'], timeout=5)
            row.append(int(value.strip()))
        writer.writerow(row)
        if (i + 1) % max(1, samples // 10) == 0 or i + 1 == samples:
            print(f'{i + 1}/{samples}', flush=True)
        if int(interval) and i + 1 < samples:
            time.sleep(int(interval) / 1000)
"#;

async fn execute(
    dir: &Path,
    job: &Job,
    kind: TargetKind,
    request: &Submission,
    token: &CancellationToken,
) -> Result<Vec<u8>> {
    use athena_core::engineering::ExecutionStatus;
    use athena_tooling::compute::ComputeJobSpec;
    let (_scratch, root) = scratch(&job.project_id)?;
    let work = root.join(&job.project_id);
    fs::write(work.join("sample.py"), SAMPLER).map_err(storage)?;
    let argv = vec![
        "/usr/bin/python3".into(),
        "-I".into(),
        "sample.py".into(),
        dir.to_str().ok_or_else(invalid)?.into(),
        request.samples.to_string(),
        request.interval_ms.to_string(),
        u8::from(kind == TargetKind::LocalGpu).to_string(),
    ];
    let success = match job.origin {
        ExecutionOrigin::SimulatedFixture => {
            // Execute the actual rendered batch wrapper in one local simulated allocation.
            let spec = SlurmJobSpec {
                project_id: job.project_id.clone(),
                job_name: job.job_id.clone(),
                partition: "fixture".into(),
                cpus: 1,
                memory_mb: 128,
                gpus: 0,
                time_limit_secs: 180,
                work_dir: ".".into(),
                script_args: argv,
                checkpoint_dir: None,
            };
            let script = sbatch_script(&root, &spec, false)?;
            let args = ["/usr/bin/env", "SLURM_JOB_ID=1", "/bin/sh", "-s"].map(str::to_owned);
            LoopbackTransport::default()
                .attempt(&args, script.as_bytes(), token, &|_, _| {})
                .await?
                .exit_code
                == Some(0)
        }
        ExecutionOrigin::LocalDirect => {
            let target = ComputeTarget::new(
                &job.target_id,
                if kind == TargetKind::LocalGpu {
                    ComputeTargetKind::LocalGpu
                } else {
                    ComputeTargetKind::LocalCpu
                },
            )?;
            let broker = ComputeBroker::local(target, root)?;
            let spec = ComputeJobSpec {
                project_id: job.project_id.clone(),
                job_id: job.job_id.clone(),
                work_dir: ".".into(),
                argv,
            };
            match broker.run(&spec, token, &|_, _| {}).await?.job().state {
                ExecutionStatus::Completed => true,
                ExecutionStatus::Cancelled => {
                    return Err(EngineError::new("cancelled", "Job cancelled."))
                }
                _ => false,
            }
        }
        _ => return Err(pending()),
    };
    if !success {
        return Err(EngineError::new(
            "compute_process_failed",
            "Sampling process failed.",
        ));
    }
    let mut bytes = vec![];
    File::open(work.join("result.csv"))
        .map_err(storage)?
        .take(MAX_PUBLICATION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(storage)?;
    if bytes.len() > MAX_PUBLICATION_BYTES {
        return Err(invalid());
    }
    save(&dir.join("result.csv"), &bytes)?;
    Ok(bytes)
}

// The central command table is owned by Wave 8. Keep the allow scoped to its entry points.
#[allow(dead_code)]
mod ipc {
    use super::*;

    #[tauri::command]
    pub(crate) async fn native_compute_register_target(
        service: State<'_, ComputeService>,
        project_id: String,
        registration: Registration,
    ) -> Result<Target> {
        service.register(&project_id, registration)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_list_targets(
        service: State<'_, ComputeService>,
        project_id: String,
    ) -> Result<Vec<Target>> {
        service.list(&project_id)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_approve_host_key(
        service: State<'_, ComputeService>,
        project_id: String,
        target_id: String,
        known_hosts: String,
        fingerprint: String,
    ) -> Result<Target> {
        service.approve(&project_id, &target_id, &known_hosts, &fingerprint)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_discover_environment(
        service: State<'_, ComputeService>,
        project_id: String,
        target_id: String,
    ) -> Result<Discovery> {
        service.discover(&project_id, &target_id).await
    }
    #[tauri::command]
    pub(crate) async fn native_compute_submit_job(
        service: State<'_, ComputeService>,
        project_id: String,
        request: Submission,
    ) -> Result<Job> {
        service.submit(&project_id, request)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_job_status(
        service: State<'_, ComputeService>,
        project_id: String,
        job_id: String,
    ) -> Result<Job> {
        service.job(&project_id, &job_id)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_job_logs(
        service: State<'_, ComputeService>,
        project_id: String,
        job_id: String,
    ) -> Result<Logs> {
        service.logs(&project_id, &job_id)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_cancel_job(
        service: State<'_, ComputeService>,
        project_id: String,
        job_id: String,
    ) -> Result<Job> {
        service.cancel(&project_id, &job_id).await
    }
    #[tauri::command]
    pub(crate) async fn native_compute_reconnect(
        service: State<'_, ComputeService>,
        project_id: String,
        job_id: String,
    ) -> Result<Job> {
        service.reconnect(&project_id, &job_id)
    }
    #[tauri::command]
    pub(crate) async fn native_compute_download_result(
        service: State<'_, ComputeService>,
        project_id: String,
        job_id: String,
        sha256: String,
        approved_bytes: usize,
    ) -> Result<Download> {
        service.download(&project_id, &job_id, &sha256, approved_bytes)
    }
}
#[allow(unused_imports)]
pub(crate) use ipc::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_registration_requires_a_matching_endpoint_and_origin() {
        let mut target = Registration {
            target_id: "cluster".into(),
            kind: TargetKind::SlurmCluster,
            fixture: true,
            endpoint: None,
        };
        assert_eq!(target.origin().unwrap(), ExecutionOrigin::SimulatedFixture);
        target.fixture = false;
        assert!(target.origin().is_err());
        target.endpoint = Some(Endpoint {
            host: "lab.example".into(),
            user: "research".into(),
            port: 22,
            remote_root: "/lab/work".into(),
        });
        assert_eq!(target.origin().unwrap(), ExecutionOrigin::RealSlurmCluster);
        target.fixture = true;
        assert!(target.origin().is_err());
    }

    #[cfg(not(unix))]
    #[test]
    fn execution_requires_a_unix_adapter() {
        assert_eq!(unix_runner().unwrap_err().code, "compute_platform");
    }

    #[cfg(unix)]
    mod unix {
        use super::*;

        fn service() -> (TempDir, ComputeService) {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("private/workspace.sqlite");
            let host = NativeHost::with_launcher(&db, None, Err(invalid())).unwrap();
            host.store.create_project("study", "Study").unwrap();
            (dir, ComputeService::new(host, &db))
        }

        fn submission(samples: u32, interval_ms: u32) -> Submission {
            Submission {
                job_id: "sample".into(),
                target_id: "target".into(),
                samples,
                interval_ms,
            }
        }

        fn register(s: &ComputeService, kind: TargetKind) {
            s.register(
                "study",
                Registration {
                    target_id: "target".into(),
                    kind,
                    fixture: kind == TargetKind::SlurmCluster,
                    endpoint: None,
                },
            )
            .unwrap();
        }

        #[tokio::test]
        async fn approval_binds_the_reviewed_key_before_remote_execution_gate() {
            let (_dir, s) = service();
            let registration = Registration {
                target_id: "target".into(),
                kind: TargetKind::SlurmCluster,
                fixture: false,
                endpoint: Some(Endpoint {
                    host: "lab.example".into(),
                    user: "research".into(),
                    port: 2222,
                    remote_root: "/lab/work".into(),
                }),
            };
            let record = "[lab.example]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";
            let fingerprint = "SHA256:ZkAslGjFiUHdGf/WUL8rQvkib4PTvQatUV0OUQSncCA";
            assert_eq!(
                s.register("study", registration).unwrap().connection,
                "ApprovalRequired"
            );
            assert_eq!(
                s.submit("study", submission(1, 0)).unwrap_err().code,
                "compute_pin_required"
            );
            assert_eq!(
                s.discover("study", "target").await.unwrap_err().code,
                "compute_pin_required"
            );
            assert_eq!(
                s.approve("study", "target", record, "SHA256:wrong")
                    .unwrap_err()
                    .code,
                "compute_pin_mismatch"
            );
            assert!(s.list("study").unwrap()[0].fingerprint.is_none());
            let approved = s.approve("study", "target", record, fingerprint).unwrap();
            assert_eq!(approved.fingerprint.as_deref(), Some(fingerprint));
            assert_eq!(approved.connection, "Pinned");
            assert_eq!(
                s.submit("study", submission(1, 0)).unwrap_err().code,
                "compute_pending"
            );
        }

        #[tokio::test]
        async fn fixture_result_resumes_and_publishes_one_verified_csv() {
            let (dir, s) = service();
            register(&s, TargetKind::SlurmCluster);
            let job = s.submit("study", submission(20000, 0)).unwrap();
            assert_eq!(job.origin, ExecutionOrigin::SimulatedFixture);
            let job = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    let row = s.job("study", "sample").unwrap();
                    if row.state != JobState::Running {
                        break row;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            let logs = s.logs("study", "sample").unwrap();
            assert_eq!(job.state, JobState::Completed, "{}", logs.stderr);
            assert!(logs.stdout.contains("20000/20000"));
            assert!(logs.stderr.contains("monotonic_ns"));
            let pin = job.result_sha256.unwrap();
            let size = job.result_bytes.unwrap();
            assert!(size > CHUNK);
            let download =
                |service: &ComputeService| service.download("study", "sample", &pin, size);
            assert_eq!(
                s.download("study", "sample", &pin, size - 1)
                    .unwrap_err()
                    .code,
                "compute_download_limit"
            );
            assert_eq!(
                s.download("study", "sample", "wrong", size)
                    .unwrap_err()
                    .code,
                "compute_integrity"
            );
            let first = download(&s).unwrap();
            assert_eq!(first.offset, CHUNK);
            assert!(first.receipt.is_none());
            let stage = s.job_dir("study", "sample").unwrap().join("download.part");
            let prefix = fs::read(&stage).unwrap();
            fs::write(&stage, vec![0; CHUNK]).unwrap();
            assert_eq!(download(&s).unwrap_err().code, "compute_integrity");
            assert!(s
                .host
                .store
                .publications_page("study", None)
                .unwrap()
                .editions
                .is_empty());
            fs::write(stage, prefix).unwrap();
            let s =
                ComputeService::new(s.host.clone(), &dir.path().join("private/workspace.sqlite"));
            assert_eq!(
                s.reconnect("study", "sample").unwrap().state,
                JobState::Completed
            );
            let mut part = first;
            while part.offset < size {
                let next = download(&s).unwrap();
                assert_eq!(next.offset, (part.offset + CHUNK).min(size));
                part = next;
            }
            let receipt = part.receipt.unwrap();
            let (_, bytes) = s
                .host
                .store
                .publication("study", &receipt.name, receipt.version)
                .unwrap();
            assert_eq!(digest(&bytes), pin);
            assert_eq!(receipt.sha256, pin);
            assert_eq!(receipt.size, size);
            assert!(bytes.starts_with(b"sample,elapsed_ns"));
            let retry = download(&s).unwrap().receipt.unwrap();
            assert_eq!(
                (retry.name, retry.version),
                (receipt.name.clone(), receipt.version)
            );
            s.host.store.create_project("other", "Other").unwrap();
            assert_eq!(
                s.reconnect("study", "sample").unwrap_err().code,
                "project_mismatch"
            );
            assert!(s.list("other").unwrap().is_empty());
            assert!(s.job("other", "sample").is_err());
            assert!(s
                .host
                .store
                .publication("other", &receipt.name, receipt.version)
                .is_err());
        }

        #[tokio::test]
        async fn cancel_local_job_and_reconnect_without_resubmission() {
            let (_dir, s) = service();
            register(&s, TargetKind::LocalCpu);
            let job = s.submit("study", submission(100, 100)).unwrap();
            assert_eq!(job.state, JobState::Running);
            tokio::time::timeout(Duration::from_secs(5), async {
                while !s
                    .logs("study", "sample")
                    .unwrap()
                    .stdout
                    .contains("Sampling started")
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("sampling process started");
            assert_eq!(
                s.cancel("study", "sample").await.unwrap().state,
                JobState::Cancelled
            );
            assert_eq!(
                s.reconnect("study", "sample").unwrap().state,
                JobState::Cancelled
            );
            assert_eq!(
                s.submit("study", submission(1, 0)).unwrap_err().code,
                "compute_duplicate_job"
            );
        }
    }
}
