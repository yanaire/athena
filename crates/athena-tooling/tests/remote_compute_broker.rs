//! Ubuntu process and scheduler CLI fixtures. No research-cluster credentials required.
#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

use athena_core::{
    engineering::ExecutionStatus,
    v040::{ComputeTarget, ComputeTargetKind},
};
use athena_tooling::compute::{
    slurm::{sbatch_script, ArtifactDownload, ExecutionOrigin, SlurmClient, SlurmJobSpec},
    ssh::{
        AuthBrokerRef, CommandOutput, LoopbackTransport, OpenSshCliTransport, OutputSink,
        SshHostConfig, SshTransport, Stream, STREAM_LIMIT,
    },
    transfer::{ChunkedTransferEngine, Direction, TransferCheckpoint},
    ComputeBroker, ComputeJobSpec, ComputeOrigin, Result,
};
use serde_json::{from_slice, to_vec};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const PUBLIC: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";
fn config(root: &Path) -> SshHostConfig {
    let known_hosts_path = root.join("known_hosts");
    fs::write(&known_hosts_path, format!("[localhost]:2222 {PUBLIC}\n")).unwrap();
    SshHostConfig {
        host: "localhost".into(),
        port: 2222,
        user: "research".into(),
        known_hosts_path,
        auth: AuthBrokerRef::SshAgent,
        remote_root: root.into(),
        strict_host_key_checking: "yes".into(),
        connect_timeout_secs: 4,
    }
}
fn target(kind: ComputeTargetKind) -> ComputeTarget {
    ComputeTarget::new("target", kind).unwrap()
}
fn workspace() -> TempDir {
    let temp = tempfile::tempdir().unwrap();
    for path in ["p/work", "p/checkpoints", "q/work", "bin"] {
        fs::create_dir_all(temp.path().join(path)).unwrap();
    }
    temp
}
fn fixture(root: &Path, kind: ComputeTargetKind) -> ComputeBroker<LoopbackTransport> {
    ComputeBroker::fixture(
        target(kind),
        root.into(),
        LoopbackTransport::with_fixture_bin(&root.join("bin")).unwrap(),
    )
    .unwrap()
}
fn install(bin: &Path, body: &str) {
    fs::write(bin, body).unwrap();
    fs::set_permissions(bin, fs::Permissions::from_mode(0o700)).unwrap();
}
fn job(argv: &[&str]) -> ComputeJobSpec {
    ComputeJobSpec {
        job_id: "run1".into(),
        project_id: "p".into(),
        work_dir: "work".into(),
        argv: argv.iter().map(|v| v.to_string()).collect(),
    }
}
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn source(data: &[u8]) -> File {
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(data).unwrap();
    f.rewind().unwrap();
    f
}

#[test]
fn ssh_requires_an_exact_valid_host_pin_and_strict_verification() {
    let w = workspace();
    let mut cfg = config(w.path());
    cfg.validate().unwrap();
    cfg.strict_host_key_checking = "no".into();
    assert!(cfg.validate().is_err());
    cfg.strict_host_key_checking = "yes".into();
    for contents in [
        "".into(),
        "# no keys\n".into(),
        format!("other {PUBLIC}"),
        format!("* {PUBLIC}"),
        format!("localhost {PUBLIC}"),
        format!("@cert-authority * {PUBLIC}"),
        format!("[localhost]:2222 ssh-ed25519 {}", "A".repeat(48)),
    ] {
        fs::write(&cfg.known_hosts_path, contents).unwrap();
        assert!(cfg.validate().is_err());
    }
    fs::remove_file(&cfg.known_hosts_path).unwrap();
    assert!(cfg.ssh_argv(&["id".into()]).is_err());
    assert!(serde_json::from_value::<ComputeTarget>(
        serde_json::json!({"targetId":"x","kind":"ssh_host","hostKeyVerificationRequired":false})
    )
    .is_err());
}

#[test]
fn host_user_and_paths_reject_ssh_options_and_metas() {
    let w = workspace();
    let mut cfg = config(w.path());
    for bad in [
        "-oProxyCommand=foo",
        "-F",
        "a@b",
        "a;b",
        "x\ny",
        "$(hostname)",
        "host name",
        "host|id",
        "foo`id`",
    ] {
        let mut host = cfg.clone();
        host.host = bad.into();
        assert!(host.validate().is_err());
        let mut user = cfg.clone();
        user.user = bad.into();
        assert!(user.validate().is_err());
    }
    cfg.remote_root = "/work/../escape".into();
    assert!(cfg.validate().is_err());
    cfg.remote_root = w.path().into();
    let pin = w.path().join("pin%h");
    fs::rename(&cfg.known_hosts_path, &pin).unwrap();
    cfg.known_hosts_path = pin;
    assert!(cfg.validate().is_err());
}
#[test]
fn external_key_ref_is_redacted_from_debug_display_and_json() {
    let w = workspace();
    let mut cfg = config(w.path());
    let marker = "sensitive-identity-reference";
    let path = w.path().join(marker);
    fs::write(&path, []).unwrap();
    cfg.auth = AuthBrokerRef::KeyFileRef(path);
    let args = cfg.ssh_argv(&["hostname".into()]).unwrap();
    for rendered in [
        format!("{cfg:?}"),
        format!("{}", cfg.auth),
        serde_json::to_string(&cfg).unwrap(),
        format!("{args:?}"),
        format!("{args}"),
    ] {
        assert!(!rendered.contains(marker));
        assert!(rendered.contains("redacted"));
    }
}
fn frozen_pin(command: &athena_tooling::compute::ssh::PinnedSshCommand) -> &Path {
    Path::new(
        command
            .argv()
            .iter()
            .find_map(|arg| arg.strip_prefix("UserKnownHostsFile="))
            .unwrap(),
    )
}

#[test]
fn command_owns_its_reviewed_pin_until_drop() {
    let w = workspace();
    let cfg = config(w.path());
    let approved = fs::read(&cfg.known_hosts_path).unwrap();
    let command = cfg.ssh_argv(&["true".into()]).unwrap();
    let frozen = frozen_pin(&command).to_owned();
    assert_ne!(frozen, cfg.known_hosts_path);
    fs::write(&cfg.known_hosts_path, b"replacement").unwrap();
    assert_eq!(fs::read(&frozen).unwrap(), approved);
    fs::remove_file(&cfg.known_hosts_path).unwrap();
    assert_eq!(fs::read(&frozen).unwrap(), approved);
    drop(command);
    assert!(!frozen.exists());
}
#[test]
fn system_openssh_parses_the_pinned_options_and_remote_argv() {
    let w = workspace();
    let cfg = config(w.path());
    let arg = "a ' b; $(echo nope)";
    let args = cfg
        .ssh_argv(&["printf".into(), "%s".into(), arg.into(), "".into()])
        .unwrap();
    let values = args.argv();
    let boundary = values.iter().position(|s| s == "--").unwrap();
    assert_eq!(values[boundary + 1], "research@localhost");
    assert_eq!(
        &values[boundary + 2..],
        ["'printf' '%s' 'a '\\'' b; $(echo nope)' ''"]
    );
    let out = Command::new("/usr/bin/ssh")
        .arg("-G")
        .args(values)
        .output()
        .unwrap();
    assert!(out.status.success());
    let effective = String::from_utf8(out.stdout).unwrap();
    for setting in [
        "stricthostkeychecking true",
        "batchmode yes",
        "identitiesonly yes",
        "globalknownhostsfile /dev/null",
        "connecttimeout 4",
        "port 2222",
        "user research",
        &format!("userknownhostsfile {}", frozen_pin(&args).display()),
    ] {
        assert!(effective.lines().any(|line| line == setting), "{setting}");
    }
}
#[tokio::test]
async fn openssh_rejects_a_pin_removed_after_configuration_before_dialing() {
    let w = workspace();
    let cfg = config(w.path());
    let transport = OpenSshCliTransport::new(cfg.clone()).unwrap();
    fs::remove_file(&cfg.known_hosts_path).unwrap();
    assert!(transport
        .attempt(&["id".into()], &[], &CancellationToken::new(), &|_, _| {})
        .await
        .is_err());
}
#[tokio::test]
async fn local_job_receives_only_the_execution_environment() {
    // Give this test its own parent environment without racing the other tests.
    const CHILD: &str = "ATHENA_TEST_LOCAL_JOB_ENV";
    let placeholder = ["test", "-placeholder"].concat();
    if std::env::var_os(CHILD).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "local_job_receives_only_the_execution_environment",
            ])
            .env(CHILD, "1")
            .env("OPENAI_API_KEY", &placeholder)
            .env("SSH_AUTH_SOCK", "/test/agent.sock")
            .env("ANTHROPIC_API_KEY", &placeholder)
            .env("AWS_SECRET_ACCESS_KEY", &placeholder)
            .env("LC_ALL", "C")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    assert_eq!(std::env::var("OPENAI_API_KEY").unwrap(), placeholder);
    assert_eq!(std::env::var("SSH_AUTH_SOCK").unwrap(), "/test/agent.sock");
    let w = workspace();
    let broker =
        ComputeBroker::local(target(ComputeTargetKind::LocalCpu), w.path().into()).unwrap();
    let spec = job(&["/usr/bin/python3", "-I", "-c",
        "import os; assert os.environ['LC_ALL'] == 'C'; assert set(os.environ) <= {'PATH','LANG','LC_ALL','TMPDIR','TEMP'}"]);
    let result = broker
        .run(&spec, &CancellationToken::new(), &|_, _| {})
        .await
        .unwrap();
    assert_eq!(result.job().state, ExecutionStatus::Completed);
}

#[tokio::test]
async fn direct_jobs_stream_both_pipes_and_emit_deterministic_receipts() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let cancel = CancellationToken::new();
    let arg = "literal '; $(touch BAD); #";
    let spec = job(&[
        "/usr/bin/python3",
        "-I",
        "-c",
        "import sys; print(sys.argv[1]); print('diagnostic',file=sys.stderr)",
        arg,
    ]);
    let bytes = Mutex::new([Vec::new(), Vec::new()]);
    let lifecycle = broker
        .run(&spec, &cancel, &|stream, chunk| {
            bytes.lock().unwrap()[usize::from(stream == Stream::Stderr)].extend_from_slice(chunk);
        })
        .await
        .unwrap();
    let out = format!("{arg}\n");
    assert_eq!(
        &*bytes.lock().unwrap(),
        &[out.as_bytes().to_vec(), b"diagnostic\n".to_vec()]
    );
    assert!(!w.path().join("p/work/BAD").exists());
    let receipt = lifecycle
        .receipt("2026-12-01T00:00:00Z", "2026-12-01T00:00:01Z")
        .unwrap();
    assert_eq!(receipt.status, ExecutionStatus::Completed);
    assert_eq!(
        receipt.output_digests,
        [hash(out.as_bytes()), hash(b"diagnostic\n")]
    );
    assert_eq!(receipt.provenance.source_kind, "fixture");
    assert_eq!(
        receipt,
        lifecycle
            .receipt(&receipt.started_at, &receipt.finished_at)
            .unwrap()
    );
    receipt.validate().unwrap();
    assert_ne!(
        receipt.receipt_id,
        lifecycle
            .receipt("another-start", &receipt.finished_at)
            .unwrap()
            .receipt_id
    );
}
#[tokio::test]
async fn streamed_pid_is_killed_and_reaped_on_cancellation() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let cancel = CancellationToken::new();
    let pid = Mutex::new(Vec::new());
    let spec = job(&[
        "/usr/bin/python3",
        "-I",
        "-c",
        "import os,time; print(os.getpid(),flush=True); time.sleep(30)",
    ]);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        broker.run(&spec, &cancel, &|stream, bytes| {
            if stream == Stream::Stdout {
                let mut buf = pid.lock().unwrap();
                buf.extend_from_slice(bytes);
                if buf.contains(&b'\n') {
                    cancel.cancel();
                }
            }
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.job().state, ExecutionStatus::Cancelled);
    let pid = String::from_utf8(pid.into_inner().unwrap())
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    assert!(!PathBuf::from(format!("/proc/{pid}")).exists());
}
#[tokio::test]
async fn caps_each_output_stream() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let emitted = AtomicUsize::new(0);
    let spec = job(&[
        "/usr/bin/python3",
        "-I",
        "-c",
        "import sys; sys.stderr.buffer.write(b'x'*1200000)",
    ]);
    let err = broker
        .run(&spec, &CancellationToken::new(), &|_, bytes| {
            emitted.fetch_add(bytes.len(), Ordering::Relaxed);
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "compute_output_limit");
    assert!(emitted.load(Ordering::Relaxed) <= STREAM_LIMIT);
}

struct Unstable {
    attempts: AtomicUsize,
    drops: usize,
}
impl Unstable {
    fn new(drops: usize) -> Self {
        Self {
            attempts: AtomicUsize::new(0),
            drops,
        }
    }
}
impl SshTransport for &Unstable {
    async fn attempt(
        &self,
        argv: &[String],
        stdin: &[u8],
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<CommandOutput> {
        if self.attempts.fetch_add(1, Ordering::Relaxed) < self.drops {
            return Err(athena_core::EngineError::new(
                "compute_disconnect",
                "Fixture disconnected.",
            ));
        }
        LoopbackTransport::default()
            .attempt(argv, stdin, cancel, sink)
            .await
    }
}
#[tokio::test]
async fn discovery_reconnects_with_a_bound_and_jobs_are_never_replayed() {
    let w = workspace();
    let cancel = CancellationToken::new();
    for drops in [1, 4] {
        let transport = Unstable::new(drops);
        let broker = ComputeBroker::fixture(
            target(ComputeTargetKind::SshHost),
            w.path().into(),
            &transport,
        )
        .unwrap();
        let env = broker.discover("p", &cancel).await;
        if drops == 1 {
            let env = env.unwrap();
            assert_eq!(env.platform, "Linux");
            assert!(!env.architecture.is_empty());
            assert_eq!(env.origin, ComputeOrigin::Fixture);
            assert!(transport.attempts.load(Ordering::Relaxed) >= 2);
        } else {
            assert_eq!(env.unwrap_err().code, "compute_disconnect");
            assert_eq!(transport.attempts.load(Ordering::Relaxed), 3);
        }
    }
    let transport = Unstable::new(1);
    let broker = ComputeBroker::fixture(
        target(ComputeTargetKind::SshHost),
        w.path().into(),
        &transport,
    )
    .unwrap();
    assert_eq!(
        broker
            .run(&job(&["true"]), &cancel, &|_, _| {})
            .await
            .unwrap()
            .job()
            .state,
        ExecutionStatus::Interrupted
    );
    assert_eq!(transport.attempts.load(Ordering::Relaxed), 1);
}
#[tokio::test]
async fn all_target_kinds_route_and_gpu_jobs_require_a_successful_probe() {
    let w = workspace();
    let cancel = CancellationToken::new();
    let cfg = config(w.path());
    let cpu = ComputeBroker::local(target(ComputeTargetKind::LocalCpu), w.path().into()).unwrap();
    assert_eq!(
        cpu.run(&job(&["pwd"]), &cancel, &|_, _| {})
            .await
            .unwrap()
            .origin(),
        ComputeOrigin::Local
    );
    assert!(ComputeBroker::local(target(ComputeTargetKind::LocalGpu), w.path().into()).is_ok());
    assert!(ComputeBroker::local(target(ComputeTargetKind::SshHost), w.path().into()).is_err());
    for kind in [
        ComputeTargetKind::SshHost,
        ComputeTargetKind::RemoteGpuServer,
        ComputeTargetKind::SlurmCluster,
    ] {
        assert!(ComputeBroker::connect(target(kind), cfg.clone()).is_ok());
    }
    assert!(ComputeBroker::connect(target(ComputeTargetKind::LocalCpu), cfg).is_err());
    for kind in [
        ComputeTargetKind::LocalGpu,
        ComputeTargetKind::RemoteGpuServer,
    ] {
        let broker = fixture(w.path(), kind);
        let bin = w.path().join("bin/nvidia-smi");
        install(&bin, "#!/bin/sh\nexit 9\n");
        assert_eq!(
            broker
                .run(&job(&["true"]), &cancel, &|_, _| {})
                .await
                .unwrap_err()
                .code,
            "compute_gpu_unavailable"
        );
        install(&bin, "#!/bin/sh\nprintf '%s\\n' 'fixture GPU'\n");
        assert_eq!(
            broker.discover("p", &cancel).await.unwrap().gpu_devices,
            ["fixture GPU"]
        );
        assert_eq!(
            broker
                .run(&job(&["true"]), &cancel, &|_, _| {})
                .await
                .unwrap()
                .job()
                .state,
            ExecutionStatus::Completed
        );
    }
}

fn slurm_spec() -> SlurmJobSpec {
    SlurmJobSpec {
        project_id: "p".into(),
        job_name: "analysis".into(),
        partition: "lab".into(),
        cpus: 4,
        memory_mb: 2048,
        gpus: 2,
        time_limit_secs: 93784,
        work_dir: "work".into(),
        script_args: [
            "/usr/bin/python3", "-I", "-c",
            "import os,pathlib,sys; pathlib.Path('result').write_bytes(sys.argv[1].encode()); print(os.environ['ATHENA_CHECKPOINT_DIR']); print(os.environ['ATHENA_RESUME'],file=sys.stderr)",
            "it's literal: $(touch BAD)",
        ].map(String::from).into(),
        checkpoint_dir: Some("checkpoints".into()),
    }
}

// Each test owns a project and a PATH. The test drives queue transitions and
// runs the captured batch script when it grants the simulated allocation.
fn install_slurm(root: &Path) {
    let bin = root.join("bin");
    install(
        &bin.join("sbatch"),
        r#"#!/bin/sh
set -eu
[ "$*" = "--parsable --chdir=/ --output=/dev/null --error=/dev/null" ]
cat > submitted.sh
echo PENDING > ../queue
echo '417;lab'
"#,
    );
    install(
        &bin.join("squeue"),
        r#"#!/bin/sh
set -eu
[ "$*" = "--clusters=lab --noheader --format=%i|%T --jobs=417" ]
if [ -s queue ]; then printf '417|%s\n' "$(cat queue)"; fi
"#,
    );
    install(
        &bin.join("sacct"),
        r#"#!/bin/sh
set -eu
[ "$*" = "--clusters=lab --noheader --parsable2 --allocations --format=JobIDRaw,State%40,ExitCode --jobs=417" ]
cat accounting
"#,
    );
    install(
        &bin.join("scancel"),
        r#"#!/bin/sh
set -eu
[ "$*" = "--clusters=lab 417" ]
: > queue
echo '417|CANCELLED by 1000|0:15' > accounting
"#,
    );
}

#[test]
fn sbatch_script_validates_and_renders_resource_directives() {
    let w = workspace();
    let mut spec = slurm_spec();
    let script = sbatch_script(w.path(), &spec, false).unwrap();
    assert_eq!(
        script
            .lines()
            .take_while(|line| !line.starts_with("exec "))
            .collect::<Vec<_>>(),
        [
            "#!/bin/sh",
            "#SBATCH --job-name=analysis",
            "#SBATCH --partition=lab",
            "#SBATCH --cpus-per-task=4",
            "#SBATCH --mem=2048M",
            "#SBATCH --time=1-02:03:04",
            "#SBATCH --gpus=2",
            "#SBATCH --chdir=/",
            "#SBATCH --output=/dev/null",
            "#SBATCH --error=/dev/null",
        ]
    );
    spec.gpus = 0;
    spec.checkpoint_dir = None;
    assert!(!sbatch_script(w.path(), &spec, false)
        .unwrap()
        .contains("#SBATCH --gpus"));
    assert!(sbatch_script(w.path(), &spec, true).is_err());
    spec.partition = "lab\n#SBATCH --exclusive".into();
    assert!(sbatch_script(w.path(), &spec, false).is_err());
}

#[tokio::test]
async fn slurm_submission_runs_captured_script_and_retrieves_verified_artifact() {
    let w = workspace();
    install_slurm(w.path());
    let broker = fixture(w.path(), ComputeTargetKind::SlurmCluster);
    let client = SlurmClient::new(&broker, "p").unwrap();
    let cancel = CancellationToken::new();
    let spec = slurm_spec();
    let job = client.submit(&spec, &cancel).await.unwrap();
    assert_eq!(client.origin(), ExecutionOrigin::Fixture);
    assert_eq!(job.origin(), ExecutionOrigin::Fixture);
    assert_eq!(job.id(), "417");
    let project = w.path().join("p");
    let script = project.join("work/submitted.sh");
    assert_eq!(
        fs::read_to_string(&script).unwrap(),
        sbatch_script(w.path(), &spec, false).unwrap()
    );
    let pending = client.poll_status(&job, &cancel).await.unwrap();
    assert_eq!(pending.value, Some(ExecutionStatus::Queued));
    assert_eq!(pending.origin, ExecutionOrigin::Fixture);
    fs::write(project.join("queue"), "RUNNING\n").unwrap();
    assert_eq!(
        client.poll_status(&job, &cancel).await.unwrap().value,
        Some(ExecutionStatus::Running)
    );
    assert!(Command::new("/bin/sh")
        .arg(script)
        .current_dir("/")
        .env("SLURM_JOB_ID", job.id())
        .status()
        .unwrap()
        .success());
    fs::write(project.join("queue"), []).unwrap();
    fs::write(project.join("accounting"), "417|COMPLETED|0:0\n").unwrap();
    let lifecycle = client.lifecycle(&job, &cancel).await.unwrap();
    assert_eq!(lifecycle.job().remote_job_id.as_deref(), Some(job.id()));
    assert_eq!(lifecycle.job().state, ExecutionStatus::Completed);
    let receipt = lifecycle
        .receipt("2026-12-01T00:00:00Z", "2026-12-01T00:00:01Z")
        .unwrap();
    assert_eq!(receipt.provenance.source_kind, "fixture");
    assert_eq!(receipt.exit_code, Some(0));
    let logs = client.fetch_logs(&job, &cancel).await.unwrap();
    assert_eq!(logs.origin, ExecutionOrigin::Fixture);
    assert_eq!(
        logs.value.stdout,
        format!("{}/checkpoints\n", project.display()).as_bytes()
    );
    assert_eq!(logs.value.stderr, b"0\n");
    assert!(!project.join("work/BAD").exists());

    let expected = spec.script_args.last().unwrap().as_bytes();
    let digest = hash(expected);
    let mut destination = tempfile::tempfile().unwrap();
    let artifacts = client
        .retrieve_artifacts(
            &job,
            &mut [ArtifactDownload {
                path: "result",
                sha256: &digest,
                destination: &mut destination,
            }],
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(artifacts.origin, ExecutionOrigin::Fixture);
    let [transfer] = artifacts.value.as_slice() else {
        panic!("expected one artifact")
    };
    assert_eq!(transfer.origin, ComputeOrigin::Fixture);
    assert_eq!(transfer.artifact.artifact_id, "work/result");
    assert_eq!(transfer.artifact.sha256, digest);
    destination.rewind().unwrap();
    let mut bytes = Vec::new();
    destination.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, expected);
}

#[tokio::test]
async fn slurm_cancellation_is_project_scoped_and_confirmed_by_accounting() {
    let w = workspace();
    install_slurm(w.path());
    let broker = fixture(w.path(), ComputeTargetKind::SlurmCluster);
    let client = SlurmClient::new(&broker, "p").unwrap();
    let cancel = CancellationToken::new();
    let job = client.submit(&slurm_spec(), &cancel).await.unwrap();
    let other = SlurmClient::new(&broker, "q").unwrap();
    assert!(other.cancel(&job, &cancel).await.is_err());
    assert_eq!(
        client.poll_status(&job, &cancel).await.unwrap().value,
        Some(ExecutionStatus::Queued)
    );
    assert_eq!(
        client.cancel(&job, &cancel).await.unwrap().origin,
        ExecutionOrigin::Fixture
    );
    assert_eq!(client.poll_status(&job, &cancel).await.unwrap().value, None);
    let accounting = client.accounting(&job, &cancel).await.unwrap();
    assert_eq!(accounting.origin, ExecutionOrigin::Fixture);
    assert_eq!(accounting.value.state, ExecutionStatus::Cancelled);
    assert_eq!(accounting.value.signal, 15);
    let lifecycle = client.lifecycle(&job, &cancel).await.unwrap();
    assert_eq!(lifecycle.origin(), ComputeOrigin::Fixture);
    assert_eq!(lifecycle.job().state, ExecutionStatus::Cancelled);

    // Construct the SSH-backed adapter without opening a connection.
    let remote =
        ComputeBroker::connect(target(ComputeTargetKind::SlurmCluster), config(w.path())).unwrap();
    assert_eq!(
        SlurmClient::new(&remote, "p").unwrap().origin(),
        ExecutionOrigin::LiveScheduler
    );
}

#[tokio::test]
async fn ambiguous_slurm_submission_is_attempted_once() {
    let w = workspace();
    let transport = Unstable::new(1);
    let broker = ComputeBroker::fixture(
        target(ComputeTargetKind::SlurmCluster),
        w.path().into(),
        &transport,
    )
    .unwrap();
    let client = SlurmClient::new(&broker, "p").unwrap();
    let result = client
        .submit(&slurm_spec(), &CancellationToken::new())
        .await;
    assert!(matches!(result, Err(e) if e.code == "compute_disconnect"));
    assert_eq!(transport.attempts.load(Ordering::Relaxed), 1);
}

const PAYLOAD: &[u8] = b"\0\xffabCDef!";
const CHUNK: usize = 4;

#[tokio::test]
async fn partial_upload_resumes_from_serialized_checkpoint_before_publication() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    let path = "work/result";
    let published = w.path().join("p").join(path);
    fs::write(&published, b"old result").unwrap();
    let digest = hash(PAYLOAD);
    let mut cp = engine.begin(Direction::Upload, path, &digest).unwrap();
    let stop = CancellationToken::new();
    let err = engine
        .upload(&mut source(PAYLOAD), &mut cp, &stop, |_| stop.cancel())
        .await
        .unwrap_err();
    assert_eq!(err.code, "cancelled");
    assert_eq!(cp.offset(), CHUNK as u64);
    assert_eq!(cp.prefix_sha256(), hash(&PAYLOAD[..CHUNK]));
    assert_eq!(fs::read(&published).unwrap(), b"old result");

    let mut restored: TransferCheckpoint = from_slice(&to_vec(&cp).unwrap()).unwrap();
    let mut offsets = Vec::new();
    let receipt = engine
        .upload(
            &mut source(PAYLOAD),
            &mut restored,
            &CancellationToken::new(),
            |cp| offsets.push(cp.offset()),
        )
        .await
        .unwrap();
    assert_eq!(offsets, [8, 9]);
    assert_eq!(fs::read(published).unwrap(), PAYLOAD);
    assert_eq!(receipt.direction, Direction::Upload);
    assert_eq!(receipt.chunks, 3);
    assert_eq!(receipt.artifact.sha256, digest);
    assert_eq!(receipt.artifact.size_bytes, PAYLOAD.len() as u64);
}

#[tokio::test]
async fn download_enforces_the_approved_limit_before_touching_the_destination() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK)
        .unwrap()
        .with_download_limit(6);
    fs::write(w.path().join("p/work/result"), PAYLOAD).unwrap();
    let mut cp = engine
        .begin(Direction::Download, "work/result", &hash(PAYLOAD))
        .unwrap();
    let cancel = CancellationToken::new();
    let mut dest = tempfile::tempfile().unwrap();
    let mut offsets = Vec::new();
    let err = engine
        .download(&mut dest, &mut cp, &cancel, |cp| offsets.push(cp.offset()))
        .await
        .unwrap_err();
    assert_eq!(err.code, "compute_download_limit");
    assert_eq!(offsets, [4]);
    assert_eq!(cp.offset(), 4);
    dest.rewind().unwrap();
    let mut bytes = Vec::new();
    dest.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, PAYLOAD[..4]);

    // Reopening the checkpoint under the default ceiling preserves the original approval.
    let mut restored = from_slice(&to_vec(&cp).unwrap()).unwrap();
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    let err = engine
        .download(&mut dest, &mut restored, &cancel, |_| panic!("advanced"))
        .await
        .unwrap_err();
    assert_eq!(err.code, "compute_download_limit");
    assert_eq!(restored, cp);
    assert_eq!(dest.metadata().unwrap().len(), 4);

    // A stricter caller must reject the resumed offset before prefix reads or truncation.
    dest.write_all(b"tail").unwrap();
    let err = engine
        .with_download_limit(3)
        .download(&mut dest, &mut restored, &cancel, |_| panic!("advanced"))
        .await
        .unwrap_err();
    assert_eq!(err.code, "compute_download_limit");
    assert_eq!(dest.metadata().unwrap().len(), 8);
}

#[tokio::test]
async fn partial_download_checks_both_prefixes_before_resuming() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    let remote = w.path().join("p/work/result");
    fs::write(&remote, PAYLOAD).unwrap();
    let digest = hash(PAYLOAD);
    let mut cp = engine
        .begin(Direction::Download, "work/result", &digest)
        .unwrap();
    let stop = CancellationToken::new();
    let mut destination = tempfile::tempfile().unwrap();
    let err = engine
        .download(&mut destination, &mut cp, &stop, |_| stop.cancel())
        .await
        .unwrap_err();
    assert_eq!(err.code, "cancelled");
    assert_eq!(cp.offset(), CHUNK as u64);
    let mut restored: TransferCheckpoint = from_slice(&to_vec(&cp).unwrap()).unwrap();
    let cancel = CancellationToken::new();
    let mut wrong_prefix = source(b"oops");
    assert_eq!(
        engine
            .download(&mut wrong_prefix, &mut restored, &cancel, |_| {})
            .await
            .unwrap_err()
            .code,
        "compute_integrity"
    );
    fs::write(&remote, b"changed prefix").unwrap();
    assert_eq!(
        engine
            .download(&mut destination, &mut restored, &cancel, |_| {})
            .await
            .unwrap_err()
            .code,
        "compute_integrity"
    );
    assert_eq!(restored, cp);
    fs::write(&remote, PAYLOAD).unwrap();
    let mut offsets = Vec::new();
    let receipt = engine
        .download(&mut destination, &mut restored, &cancel, |cp| {
            offsets.push(cp.offset())
        })
        .await
        .unwrap();
    assert_eq!(offsets, [8, 9]);
    assert_eq!(receipt.direction, Direction::Download);
    assert_eq!(receipt.artifact.sha256, digest);
    destination.rewind().unwrap();
    let mut bytes = Vec::new();
    destination.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, PAYLOAD);
}

// Corrupt a real download frame in transit, preserving the sender's digest.
struct CorruptDownload;
impl SshTransport for CorruptDownload {
    async fn attempt(
        &self,
        argv: &[String],
        stdin: &[u8],
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<CommandOutput> {
        let mut out = LoopbackTransport::default()
            .attempt(argv, stdin, cancel, sink)
            .await?;
        if let Some(byte) = out.stdout.get_mut(64) {
            *byte ^= 1;
        }
        Ok(out)
    }
}

#[tokio::test]
async fn download_rejects_corrupted_chunk_before_writing_or_checkpointing_it() {
    let w = workspace();
    let broker = ComputeBroker::fixture(
        target(ComputeTargetKind::SshHost),
        w.path().into(),
        CorruptDownload,
    )
    .unwrap();
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    fs::write(w.path().join("p/work/result"), PAYLOAD).unwrap();
    let mut cp = engine
        .begin(Direction::Download, "work/result", &hash(PAYLOAD))
        .unwrap();
    let mut dest = tempfile::tempfile().unwrap();
    let err = engine
        .download(&mut dest, &mut cp, &CancellationToken::new(), |_| {
            panic!("corrupt chunk acknowledged")
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "compute_integrity");
    assert_eq!(dest.metadata().unwrap().len(), 0);
    assert_eq!(cp.offset(), 0);
}

#[tokio::test]
async fn valid_chunks_with_wrong_whole_file_pin_fail_in_both_directions() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    let cancel = CancellationToken::new();
    let remote = w.path().join("p/work/result");
    fs::write(&remote, PAYLOAD).unwrap();
    let pin = hash(b"different content");
    let mut cp = engine
        .begin(Direction::Download, "work/result", &pin)
        .unwrap();
    assert_eq!(
        engine
            .download(&mut tempfile::tempfile().unwrap(), &mut cp, &cancel, |_| {})
            .await
            .unwrap_err()
            .code,
        "compute_integrity"
    );
    let mut cp = engine
        .begin(Direction::Upload, "work/upload", &pin)
        .unwrap();
    assert_eq!(
        engine
            .upload(&mut source(PAYLOAD), &mut cp, &cancel, |_| {})
            .await
            .unwrap_err()
            .code,
        "compute_integrity"
    );
    assert!(!w.path().join("p/work/upload").exists());
}

#[tokio::test]
async fn transfers_reject_traversal_and_symlinks_to_another_project() {
    let w = workspace();
    let broker = fixture(w.path(), ComputeTargetKind::SshHost);
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    let outside = w.path().join("q/work/private");
    fs::write(&outside, b"private").unwrap();
    symlink(&outside, w.path().join("p/work/link")).unwrap();
    symlink(outside.parent().unwrap(), w.path().join("p/work/dir")).unwrap();
    let cancel = CancellationToken::new();
    for direction in [Direction::Upload, Direction::Download] {
        let digest = hash(if direction == Direction::Upload {
            PAYLOAD
        } else {
            b"private"
        });
        for path in [
            "../q/work/private",
            "work/../../q/work/private",
            "/q/work/private",
        ] {
            assert_eq!(
                engine.begin(direction, path, &digest).unwrap_err().code,
                "compute_invalid"
            );
        }
        for path in ["work/link", "work/dir/private"] {
            let mut cp = engine.begin(direction, path, &digest).unwrap();
            let err = match direction {
                Direction::Upload => engine
                    .upload(&mut source(PAYLOAD), &mut cp, &cancel, |_| {})
                    .await
                    .unwrap_err(),
                Direction::Download => {
                    let mut dest = tempfile::tempfile().unwrap();
                    let err = engine
                        .download(&mut dest, &mut cp, &cancel, |_| {})
                        .await
                        .unwrap_err();
                    assert_eq!(dest.metadata().unwrap().len(), 0);
                    err
                }
            };
            assert_eq!(err.code, "compute_protocol", "{path}");
            assert_eq!(cp.offset(), 0);
        }
    }
    assert_eq!(fs::read(outside).unwrap(), b"private");
    assert!(w.path().join("p/work/link").is_symlink());
}

// Change one byte on the way to the endpoint, keeping the original chunk digest.
struct CorruptUpload;
impl SshTransport for CorruptUpload {
    async fn attempt(
        &self,
        argv: &[String],
        stdin: &[u8],
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<CommandOutput> {
        let mut body = stdin.to_vec();
        if body == PAYLOAD[CHUNK..2 * CHUNK] {
            body[0] ^= 1;
        }
        LoopbackTransport::default()
            .attempt(argv, &body, cancel, sink)
            .await
    }
}

#[tokio::test]
async fn damaged_upload_chunk_preserves_the_last_checkpoint_and_published_file() {
    let w = workspace();
    let broker = ComputeBroker::fixture(
        target(ComputeTargetKind::SshHost),
        w.path().into(),
        CorruptUpload,
    )
    .unwrap();
    let engine = ChunkedTransferEngine::new(&broker, "p", CHUNK).unwrap();
    let path = "work/result";
    let published = w.path().join("p").join(path);
    fs::write(&published, b"previous").unwrap();
    let mut cp = engine
        .begin(Direction::Upload, path, &hash(PAYLOAD))
        .unwrap();
    let cancel = CancellationToken::new();
    let err = engine
        .upload(&mut source(PAYLOAD), &mut cp, &cancel, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.code, "compute_protocol");
    assert_eq!(cp.offset(), CHUNK as u64);
    assert_eq!(cp.prefix_sha256(), hash(&PAYLOAD[..CHUNK]));
    assert_eq!(fs::read(&published).unwrap(), b"previous");

    let healthy = fixture(w.path(), ComputeTargetKind::SshHost);
    let engine = ChunkedTransferEngine::new(&healthy, "p", CHUNK).unwrap();
    let receipt = engine
        .upload(&mut source(PAYLOAD), &mut cp, &cancel, |_| {})
        .await
        .unwrap();
    assert_eq!(receipt.artifact.sha256, hash(PAYLOAD));
    assert_eq!(fs::read(published).unwrap(), PAYLOAD);
}
