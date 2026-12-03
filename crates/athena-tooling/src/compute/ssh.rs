//! OpenSSH and local argv transports. No credentials or process output are logged.
#![forbid(unsafe_code)]

use super::{invalid, safe_component, validate_root, Result};
use crate::{cancelled, io_error, timeout};
use athena_core::EngineError;
use serde::{Serialize, Serializer};
use std::{
    fmt, fs,
    future::Future,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

pub const STREAM_LIMIT: usize = 1024 * 1024;

#[derive(Clone)]
pub enum AuthBrokerRef {
    SshAgent,
    KeyFileRef(PathBuf),
}

impl fmt::Display for AuthBrokerRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SshAgent => "SshAgent",
            Self::KeyFileRef(_) => "KeyFileRef([redacted])",
        })
    }
}
impl fmt::Debug for AuthBrokerRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl Serialize for AuthBrokerRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SshHostConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub known_hosts_path: PathBuf,
    pub auth: AuthBrokerRef,
    pub remote_root: PathBuf,
    pub strict_host_key_checking: String,
    pub connect_timeout_secs: u16,
}

fn safe_local_file(path: &Path) -> Result<&str> {
    let value = validate_root(path)?;
    if fs::canonicalize(path).ok().as_deref() != Some(path)
        || !fs::metadata(path).is_ok_and(|m| m.is_file())
    {
        return Err(invalid());
    }
    Ok(value)
}

impl SshHostConfig {
    fn pins(&self) -> Result<Vec<u8>> {
        if self.strict_host_key_checking != "yes"
            || self.port == 0
            || !(1..=120).contains(&self.connect_timeout_secs)
            || !safe_component(&self.user)
            || !(self.host.parse::<std::net::Ipv6Addr>().is_ok()
                || self
                    .host
                    .split('.')
                    .all(|label| safe_component(label) && !label.contains('_')))
        {
            return Err(invalid());
        }
        validate_root(&self.remote_root)?;
        if let AuthBrokerRef::KeyFileRef(path) = &self.auth {
            safe_local_file(path)?;
        }
        safe_local_file(&self.known_hosts_path)?;
        let mut pins = Vec::new();
        fs::File::open(&self.known_hosts_path)
            .map_err(io_error)?
            .take(65537)
            .read_to_end(&mut pins)
            .map_err(io_error)?;
        if pins.len() > 65536 {
            return Err(invalid());
        }
        let host = if self.port == 22 {
            self.host.clone()
        } else {
            format!("[{}]:{}", self.host, self.port)
        };
        let mut records = Vec::new();
        for line in std::str::from_utf8(&pins)
            .map_err(|_| invalid())?
            .lines()
            .map(str::trim)
        {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split_ascii_whitespace();
            let name = fields.next();
            let kind = fields.next().ok_or_else(invalid)?;
            let key = fields.next().ok_or_else(invalid)?;
            if name != Some(host.as_str())
                || !matches!(
                    kind,
                    "ssh-ed25519"
                        | "ssh-rsa"
                        | "ecdsa-sha2-nistp256"
                        | "ecdsa-sha2-nistp384"
                        | "ecdsa-sha2-nistp521"
                )
                || key.len() < 32
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
            {
                return Err(invalid());
            }
            writeln!(records, "{host} {kind} {key}").map_err(io_error)?;
        }
        if records.is_empty() {
            return Err(invalid());
        }
        Ok(records)
    }

    fn pinned_file(&self) -> Result<(Vec<u8>, tempfile::NamedTempFile)> {
        let records = self.pins()?;
        let mut file = tempfile::NamedTempFile::new().map_err(io_error)?;
        file.write_all(&records).map_err(io_error)?;
        let valid = std::process::Command::new("/usr/bin/ssh-keygen")
            .args(["-l", "-f"])
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(io_error)?;
        if !valid.success() {
            return Err(invalid());
        }
        Ok((records, file))
    }

    pub fn validate(&self) -> Result<()> {
        self.pinned_file().map(drop)
    }

    /// The final argument is one POSIX-shell word per original argv element.
    /// The returned argv can contain an identity path and must not be logged.
    pub fn ssh_argv(&self, argv: &[String]) -> Result<PinnedSshCommand> {
        let (_, pin_file) = self.pinned_file()?;
        Ok(PinnedSshCommand {
            argv: self.argv_with_pins(argv, pin_file.path())?,
            _pin_file: pin_file,
        })
    }

    fn argv_with_pins(&self, argv: &[String], pins: &Path) -> Result<Vec<String>> {
        let mut args = vec!["-F".into(), "/dev/null".into(), "-T".into()];
        for option in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "GlobalKnownHostsFile=/dev/null",
            "VerifyHostKeyDNS=no",
            "UpdateHostKeys=no",
            "IdentitiesOnly=yes",
            "ForwardAgent=no",
            "ConnectionAttempts=3",
            "ClearAllForwardings=yes",
            "PreferredAuthentications=publickey",
            "LogLevel=ERROR",
        ] {
            args.extend(["-o".into(), option.into()]);
        }
        args.extend([
            "-o".into(),
            format!("UserKnownHostsFile={}", validate_root(pins)?),
            "-o".into(),
            format!("ConnectTimeout={}", self.connect_timeout_secs),
            "-p".into(),
            self.port.to_string(),
        ]);
        if let AuthBrokerRef::KeyFileRef(path) = &self.auth {
            args.extend(["-i".into(), safe_local_file(path)?.into()]);
        }
        args.extend([
            "--".into(),
            format!("{}@{}", self.user, self.host),
            escaped_argv(argv)?,
        ]);
        Ok(args)
    }
}

/// Keep this guard alive until OpenSSH has exited.
pub struct PinnedSshCommand {
    argv: Vec<String>,
    _pin_file: tempfile::NamedTempFile,
}
impl PinnedSshCommand {
    pub fn argv(&self) -> &[String] {
        &self.argv
    }
}
impl fmt::Debug for PinnedSshCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinnedSshCommand([redacted])")
    }
}
impl fmt::Display for PinnedSshCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

pub(super) fn escaped_argv(argv: &[String]) -> Result<String> {
    if argv.is_empty() || argv[0].is_empty() || argv.iter().any(|s| s.contains('\0')) {
        return Err(invalid());
    }
    Ok(argv
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}
pub type OutputSink<'a> = &'a (dyn Fn(Stream, &[u8]) + Sync);

#[derive(Default)]
pub struct CommandOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
}

pub trait SshTransport: Sync {
    fn attempt(
        &self,
        argv: &[String],
        stdin: &[u8],
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> impl Future<Output = Result<CommandOutput>> + Send;
}

pub struct OpenSshCliTransport {
    config: SshHostConfig,
    records: Vec<u8>,
    pins: tempfile::NamedTempFile,
}

impl OpenSshCliTransport {
    pub fn new(config: SshHostConfig) -> Result<Self> {
        let (records, pins) = config.pinned_file()?;
        Ok(Self {
            config,
            records,
            pins,
        })
    }
}

impl SshTransport for OpenSshCliTransport {
    async fn attempt(
        &self,
        argv: &[String],
        stdin: &[u8],
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<CommandOutput> {
        // Freeze the verified host-specific records across SSH's later file open.
        if self.config.pins()? != self.records {
            return Err(invalid());
        }
        let mut command = Command::new("/usr/bin/ssh");
        command
            .args(self.config.argv_with_pins(argv, self.pins.path())?)
            .env("LC_ALL", "C");
        let output = capture(command, stdin, cancel, sink).await?;
        if output.exit_code == Some(255) {
            let diagnostic = String::from_utf8_lossy(&output.stderr);
            let connect = diagnostic.starts_with("ssh: connect to host ")
                && [
                    "Connection refused",
                    "Connection timed out",
                    "No route to host",
                ]
                .iter()
                .any(|suffix| diagnostic.trim_end().ends_with(suffix));
            if connect
                || diagnostic.contains("Connection reset by peer")
                || diagnostic.contains("Broken pipe")
                || diagnostic.starts_with("Connection to ") && diagnostic.contains("closed")
            {
                return Err(EngineError::new(
                    "compute_disconnect",
                    "The SSH connection was interrupted.",
                ));
            }
            return Err(EngineError::new(
                "compute_ssh",
                "SSH could not confirm command completion.",
            ));
        }
        Ok(output)
    }
}

/// Direct local processes for local targets and explicitly labelled fixtures.
#[derive(Default)]
pub struct LoopbackTransport {
    fixture_path: Option<std::ffi::OsString>,
}

impl LoopbackTransport {
    pub fn with_fixture_bin(dir: &Path) -> Result<Self> {
        let dir = dir.canonicalize().map_err(io_error)?;
        if !dir.is_dir() {
            return Err(invalid());
        }
        Ok(Self {
            fixture_path: Some(
                std::env::join_paths([dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                    .map_err(|_| invalid())?,
            ),
        })
    }
}
impl SshTransport for LoopbackTransport {
    async fn attempt(
        &self,
        argv: &[String],
        stdin: &[u8],
        cancel: &CancellationToken,
        sink: OutputSink<'_>,
    ) -> Result<CommandOutput> {
        let (program, args) = argv.split_first().ok_or_else(invalid)?;
        let mut command = Command::new(program);
        command.args(args).env_clear();
        for name in ["PATH", "LANG", "LC_ALL", "TMPDIR", "TEMP"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(path) = &self.fixture_path {
            command.env("PATH", path);
        }
        capture(command, stdin, cancel, sink).await
    }
}

async fn drain(
    mut pipe: impl AsyncRead + Unpin,
    stream: Stream,
    sink: OutputSink<'_>,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let count = pipe.read(&mut buf).await.map_err(io_error)?;
        if count == 0 {
            return Ok(bytes);
        }
        if bytes.len() + count > STREAM_LIMIT {
            return Err(EngineError::new(
                "compute_output_limit",
                "Process stream exceeded its limit.",
            ));
        }
        sink(stream, &buf[..count]);
        bytes.extend_from_slice(&buf[..count]);
    }
}

#[cfg(unix)]
struct Group(rustix::process::Pid);
#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
}

async fn capture(
    mut command: Command,
    input: &[u8],
    cancel: &CancellationToken,
    sink: OutputSink<'_>,
) -> Result<CommandOutput> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    if input.len() > STREAM_LIMIT {
        return Err(invalid());
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_error)?;
    #[cfg(unix)]
    let group = Group(
        rustix::process::Pid::from_raw(child.id().expect("spawned child") as i32)
            .expect("positive PID"),
    );
    let mut stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        _ = tokio::time::sleep(Duration::from_secs(86400)) => Err(timeout()),
        result = async {
            let write = async move {
                match stdin.write_all(input).await {
                    Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(io_error(e)),
                    _ => Ok(()),
                }
            };
            let ((), stdout,stderr) = tokio::try_join!(write,drain(stdout,Stream::Stdout,sink),drain(stderr,Stream::Stderr,sink))?;
            let status = child.wait().await.map_err(io_error)?;
            Ok(CommandOutput { exit_code: status.code(), stdout,stderr })
        } => result
    };
    #[cfg(unix)]
    drop(group);
    if result.is_err() {
        let _ = child.start_kill();
        child.wait().await.map_err(io_error)?;
    }
    result
}
