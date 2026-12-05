//! Single-allocation Slurm jobs on one configured scheduler endpoint.
#![forbid(unsafe_code)]

use super::{
    invalid, protocol, record_digest, safe_component, scoped_argv,
    ssh::{escaped_argv, SshTransport},
    transfer::{ChunkedTransferEngine, Direction, TransferReceipt, MAX_CHUNK},
    validate_argv, validate_relative, ComputeBroker, ComputeOrigin, ComputeTargetKind,
    ExecutionStatus, JobLifecycle, JobRef, Result, EXEC,
};
use serde::Serialize;
use std::{fs::File, path::Path};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize)]
pub struct SlurmJobSpec {
    pub project_id: String,
    pub job_name: String,
    pub partition: String,
    pub cpus: u32,
    pub memory_mb: u64,
    pub gpus: u32,
    pub time_limit_secs: u32,
    /// Existing project-relative directories on the shared cluster filesystem.
    pub work_dir: String,
    pub script_args: Vec<String>,
    pub checkpoint_dir: Option<String>,
}

impl SlurmJobSpec {
    pub fn validate(&self) -> Result<()> {
        if !safe_component(&self.project_id)
            || !safe_component(&self.job_name)
            || !safe_component(&self.partition)
            || self.cpus == 0
            || self.memory_mb == 0
            || self.time_limit_secs == 0
        {
            return Err(invalid());
        }
        validate_relative(&self.work_dir, true)?;
        if let Some(dir) = &self.checkpoint_dir {
            validate_relative(dir, false)?;
        }
        validate_argv(&self.script_args)
    }
}

const BATCH: &str = r#"
def action():
    root, project, checkpoint, resume, *argv = sys.argv[1:]
    job = os.environ['SLURM_JOB_ID']
    if not job.isascii() or not job.isdecimal():
        raise ValueError()
    work = os.open('.', DIR)
    if checkpoint:
        fd = directory(root[1:].split('/') + [project] + checkpoint.split('/'), os.open('/', DIR))
        os.close(fd)
        os.environ['ATHENA_CHECKPOINT_DIR'] = root + '/' + project + '/' + checkpoint
    else:
        os.environ.pop('ATHENA_CHECKPOINT_DIR', None)
    os.environ['ATHENA_RESUME'] = resume
    for stream, suffix in [(1, 'out'), (2, 'err')]:
        fd = regular(work, 'slurm-' + job + '.' + suffix, os.O_WRONLY | os.O_CREAT | os.O_APPEND)
        os.dup2(fd, stream)
        os.close(fd)
    os.execvp(argv[0], argv)
"#;

/// The login node and compute nodes must share the same absolute workspace root.
pub fn sbatch_script(root: &Path, spec: &SlurmJobSpec, resume: bool) -> Result<String> {
    spec.validate()?;
    if resume && spec.checkpoint_dir.is_none() {
        return Err(invalid());
    }
    let mut args = vec![
        super::validate_root(root)?.into(),
        spec.project_id.clone(),
        spec.checkpoint_dir.clone().unwrap_or_default(),
        if resume { "1".into() } else { "0".into() },
    ];
    args.extend_from_slice(&spec.script_args);
    let argv = scoped_argv(root, &spec.project_id, &spec.work_dir, BATCH, &args)?;
    let t = spec.time_limit_secs;
    let gpu = if spec.gpus == 0 {
        String::new()
    } else {
        format!("#SBATCH --gpus={}\n", spec.gpus)
    };
    Ok(format!("#!/bin/sh\n#SBATCH --job-name={}\n#SBATCH --partition={}\n#SBATCH --cpus-per-task={}\n#SBATCH --mem={}M\n#SBATCH --time={}-{:02}:{:02}:{:02}\n{gpu}#SBATCH --chdir=/\n#SBATCH --output=/dev/null\n#SBATCH --error=/dev/null\nexec {}\n",spec.job_name,spec.partition,spec.cpus,spec.memory_mb,t/86400,t/3600%24,t/60%60,t%60,escaped_argv(&argv)?))
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum ExecutionOrigin {
    Fixture,
    LiveScheduler,
}
pub struct Observation<T> {
    pub origin: ExecutionOrigin,
    pub value: T,
}
#[derive(Clone)]
pub struct SlurmJob {
    scope: String,
    id: String,
    cluster: Option<String>,
    spec: SlurmJobSpec,
    origin: ExecutionOrigin,
    script_digest: String,
}
impl SlurmJob {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn origin(&self) -> ExecutionOrigin {
        self.origin
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounting {
    pub state: ExecutionStatus,
    pub exit_code: u8,
    pub signal: u8,
}
pub struct JobLogs {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}
pub struct ArtifactDownload<'a> {
    /// Relative to this job's work directory.
    pub path: &'a str,
    pub sha256: &'a str,
    pub destination: &'a mut File,
}
pub struct SlurmClient<'a, T> {
    broker: &'a ComputeBroker<T>,
    project: &'a str,
    origin: ExecutionOrigin,
}

fn one_line(bytes: &[u8]) -> Result<&str> {
    let line = std::str::from_utf8(bytes).map_err(|_| protocol())?;
    let line = line.strip_suffix('\n').unwrap_or(line);
    if line.is_empty() || line.chars().any(char::is_control) {
        return Err(protocol());
    }
    Ok(line)
}
fn valid_id(id: &str) -> bool {
    !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok()
}
fn parse_submission(bytes: &[u8]) -> Result<(String, Option<String>)> {
    let line = one_line(bytes)?;
    let (id, cluster) = line
        .split_once(';')
        .map_or((line, None), |(id, cluster)| (id, Some(cluster)));
    if !valid_id(id) || cluster.is_some_and(|v| !safe_component(v)) {
        return Err(protocol());
    }
    Ok((id.into(), cluster.map(str::to_owned)))
}
fn state(s: &str) -> Result<ExecutionStatus> {
    use ExecutionStatus::*;
    Ok(match s {
        "PENDING" | "REQUEUED" | "REQUEUE_FED" | "REQUEUE_HOLD" | "RESV_DEL_HOLD" => Queued,
        "CONFIGURING" => Preparing,
        "RUNNING" | "COMPLETING" | "SUSPENDED" | "STOPPED" | "RESIZING" | "SIGNALING"
        | "STAGE_OUT" => Running,
        "COMPLETED" => Completed,
        "FAILED" | "BOOT_FAIL" | "DEADLINE" | "OUT_OF_MEMORY" => Failed,
        "NODE_FAIL" | "PREEMPTED" | "REVOKED" | "SPECIAL_EXIT" => Interrupted,
        "TIMEOUT" => TimedOut,
        "CANCELLED" => Cancelled,
        s if s
            .strip_prefix("CANCELLED by ")
            .is_some_and(|uid| !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit())) =>
        {
            Cancelled
        }
        _ => return Err(protocol()),
    })
}

fn parse_accounting(bytes: &[u8], expected: &str) -> Result<Accounting> {
    let fields: Vec<_> = one_line(bytes)?.split('|').collect();
    let [id, status, exit] = fields.as_slice() else {
        return Err(protocol());
    };
    if *id != expected {
        return Err(protocol());
    }
    let (code, signal) = exit.split_once(':').ok_or_else(protocol)?;
    let number = |s: &str| {
        if s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse::<u8>().map_err(|_| protocol())
        } else {
            Err(protocol())
        }
    };
    Ok(Accounting {
        state: state(status)?,
        exit_code: number(code)?,
        signal: number(signal)?,
    })
}

impl<'a, T: SshTransport> SlurmClient<'a, T> {
    pub fn new(broker: &'a ComputeBroker<T>, project: &'a str) -> Result<Self> {
        if broker.target.kind != ComputeTargetKind::SlurmCluster
            || !safe_component(project)
            || project.starts_with(".athena-")
        {
            return Err(invalid());
        }
        let origin = match broker.origin {
            ComputeOrigin::Fixture => ExecutionOrigin::Fixture,
            ComputeOrigin::LiveScheduler => ExecutionOrigin::LiveScheduler,
            _ => return Err(invalid()),
        };
        Ok(Self {
            broker,
            project,
            origin,
        })
    }
    pub fn origin(&self) -> ExecutionOrigin {
        self.origin
    }
    fn bind(&self, job: &SlurmJob) -> Result<()> {
        if job.scope != self.broker.scope || job.spec.project_id != self.project {
            return Err(invalid());
        }
        Ok(())
    }
    fn command(&self, job: &SlurmJob, program: &str, options: &[&str]) -> Result<Vec<String>> {
        self.bind(job)?;
        let mut args = vec![program.into()];
        if let Some(cluster) = &job.cluster {
            args.push(format!("--clusters={cluster}"));
        }
        args.extend(options.iter().map(|v| v.to_string()));
        args.push(if program == "scancel" {
            job.id.clone()
        } else {
            format!("--jobs={}", job.id)
        });
        scoped_argv(&self.broker.root, self.project, ".", EXEC, &args)
    }

    async fn dispatch(
        &self,
        spec: &SlurmJobSpec,
        resume: bool,
        cancel: &CancellationToken,
    ) -> Result<SlurmJob> {
        if spec.project_id != self.project {
            return Err(invalid());
        }
        let script = sbatch_script(&self.broker.root, spec, resume)?;
        // CLI options have precedence over SBATCH_* environment variables.
        let args = [
            "sbatch",
            "--parsable",
            "--chdir=/",
            "--output=/dev/null",
            "--error=/dev/null",
        ]
        .map(String::from);
        let argv = scoped_argv(&self.broker.root, self.project, &spec.work_dir, EXEC, &args)?;
        let out = self
            .broker
            .checked(&argv, script.as_bytes(), false, cancel)
            .await?;
        let (id, cluster) = parse_submission(&out)?;
        Ok(SlurmJob {
            scope: self.broker.scope.clone(),
            id,
            cluster,
            spec: spec.clone(),
            origin: self.origin,
            script_digest: crate::digest(script.as_bytes()),
        })
    }
    pub async fn submit(
        &self,
        spec: &SlurmJobSpec,
        cancel: &CancellationToken,
    ) -> Result<SlurmJob> {
        self.dispatch(spec, false, cancel).await
    }
    /// An empty queue result means the caller should consult accounting.
    pub async fn poll_status(
        &self,
        job: &SlurmJob,
        cancel: &CancellationToken,
    ) -> Result<Observation<Option<ExecutionStatus>>> {
        let argv = self.command(job, "squeue", &["--noheader", "--format=%i|%T"])?;
        let output = self
            .broker
            .invoke(&argv, &[], true, cancel, &|_, _| {})
            .await?;
        let value = if output.exit_code != Some(0) {
            if output.stderr.strip_suffix(b"\n")
                != Some(b"slurm_load_jobs error: Invalid job id specified")
            {
                return Err(protocol());
            }
            None
        } else if output.stdout.is_empty() {
            None
        } else {
            let (id, status) = one_line(&output.stdout)?
                .split_once('|')
                .ok_or_else(protocol)?;
            if id != job.id {
                return Err(protocol());
            }
            Some(state(status)?)
        };
        Ok(Observation {
            origin: self.origin,
            value,
        })
    }
    pub async fn accounting(
        &self,
        job: &SlurmJob,
        cancel: &CancellationToken,
    ) -> Result<Observation<Accounting>> {
        let argv = self.command(
            job,
            "sacct",
            &[
                "--noheader",
                "--parsable2",
                "--allocations",
                "--format=JobIDRaw,State%40,ExitCode",
            ],
        )?;
        let out = self.broker.checked(&argv, &[], true, cancel).await?;
        Ok(Observation {
            origin: self.origin,
            value: parse_accounting(&out, &job.id)?,
        })
    }
    pub async fn lifecycle(
        &self,
        job: &SlurmJob,
        cancel: &CancellationToken,
    ) -> Result<JobLifecycle> {
        let (state, exit_code) = if let Some(s) = self.poll_status(job, cancel).await?.value {
            (s, None)
        } else {
            let acct = self.accounting(job, cancel).await?.value;
            (
                acct.state,
                Some(if acct.signal == 0 {
                    i32::from(acct.exit_code)
                } else {
                    128 + i32::from(acct.signal)
                }),
            )
        };
        Ok(JobLifecycle {
            job: JobRef {
                job_id: format!("{}-{}", job.spec.job_name, job.id),
                project_id: self.project.into(),
                target_id: self.broker.target.target_id.clone(),
                remote_job_id: Some(job.id.clone()),
                state,
            },
            origin: self.broker.origin,
            input_digest: record_digest((&job.scope, &job.cluster, &job.script_digest)),
            output_digests: vec![],
            exit_code,
        })
    }
    pub async fn cancel(
        &self,
        job: &SlurmJob,
        cancel: &CancellationToken,
    ) -> Result<Observation<()>> {
        let argv = self.command(job, "scancel", &[])?;
        let out = self.broker.checked(&argv, &[], false, cancel).await?;
        if !out.is_empty() {
            return Err(protocol());
        }
        Ok(Observation {
            origin: self.origin,
            value: (),
        })
    }
    pub async fn fetch_logs(
        &self,
        job: &SlurmJob,
        cancel: &CancellationToken,
    ) -> Result<Observation<JobLogs>> {
        self.bind(job)?;
        const LOG: &str = r#"
def action():
    with os.fdopen(regular(os.open('.', DIR), sys.argv[1], os.O_RDONLY), 'rb') as f:
        sys.stdout.buffer.write(f.read(1048577))
"#;
        let read = |suffix: &str| {
            scoped_argv(
                &self.broker.root,
                self.project,
                &job.spec.work_dir,
                LOG,
                &[format!("slurm-{}.{suffix}", job.id)],
            )
        };
        let stdout = self
            .broker
            .checked(&read("out")?, &[], true, cancel)
            .await?;
        let stderr = self
            .broker
            .checked(&read("err")?, &[], true, cancel)
            .await?;
        Ok(Observation {
            origin: self.origin,
            value: JobLogs { stdout, stderr },
        })
    }
    /// Start a new allocation only for a terminal, recoverable job. The workload
    /// interprets ATHENA_RESUME and its application-specific checkpoint contents.
    pub async fn checkpoint_resume(
        &self,
        job: &SlurmJob,
        cancel: &CancellationToken,
    ) -> Result<SlurmJob> {
        self.bind(job)?;
        let dir = job.spec.checkpoint_dir.as_deref().ok_or_else(invalid)?;
        if !matches!(
            self.accounting(job, cancel).await?.value.state,
            ExecutionStatus::Interrupted
                | ExecutionStatus::TimedOut
                | ExecutionStatus::Cancelled
                | ExecutionStatus::Failed
        ) {
            return Err(invalid());
        }
        const CHECK: &str = r#"
def action():
    with os.scandir('.') as entries:
        if not any(e.is_file(follow_symlinks=False) and e.stat(follow_symlinks=False).st_nlink == 1 for e in entries):
            raise ValueError()
"#;
        let argv = scoped_argv(&self.broker.root, self.project, dir, CHECK, &[])?;
        self.broker.checked(&argv, &[], true, cancel).await?;
        self.dispatch(&job.spec, true, cancel).await
    }
    pub async fn retrieve_artifacts(
        &self,
        job: &SlurmJob,
        artifacts: &mut [ArtifactDownload<'_>],
        cancel: &CancellationToken,
    ) -> Result<Observation<Vec<TransferReceipt>>> {
        self.bind(job)?;
        let engine = ChunkedTransferEngine::new(self.broker, self.project, MAX_CHUNK)?;
        let mut receipts = Vec::new();
        for artifact in artifacts {
            validate_relative(artifact.path, false)?;
            let path = if job.spec.work_dir == "." {
                artifact.path.into()
            } else {
                format!("{}/{}", job.spec.work_dir, artifact.path)
            };
            let mut cp = engine.begin(Direction::Download, &path, artifact.sha256)?;
            receipts.push(
                engine
                    .download(artifact.destination, &mut cp, cancel, |_| {})
                    .await?,
            );
        }
        Ok(Observation {
            origin: self.origin,
            value: receipts,
        })
    }
}
