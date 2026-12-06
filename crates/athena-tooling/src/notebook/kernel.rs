//! Blocking transport for a trusted POSIX Python interpreter. Run off the UI thread.
use super::model::*;
use athena_core::{
    v040::{KernelRef, KernelRuntimeKind},
    EngineError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};
use tokio_util::sync::CancellationToken;

#[cfg(unix)]
const WORKER: &str = include_str!("python_worker.py");
pub const MEMORY_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;
pub const OUTPUT_LIMIT_BYTES: usize = 2 * 1024 * 1024;
const SOURCE_LIMIT: usize = 256 * 1024;
const START_TIMEOUT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);

fn transport() -> EngineError {
    EngineError::new(
        "kernel_transport",
        "Local Python kernel disconnected or sent an invalid response.",
    )
}
fn limit() -> EngineError {
    EngineError::new(
        "tool_output_limit",
        "Cell exceeded the 2 MiB output budget.",
    )
}
type Result<T> = std::result::Result<T, EngineError>;

#[derive(Debug, Clone)]
pub struct PythonEnvironment {
    pub kernel: KernelRef,
    pub environment: Environment,
}

/// Probe the system installation, first executable python3 on PATH, and known Mac installs.
pub fn discover_python_environments() -> Vec<PythonEnvironment> {
    discover_python_environments_with_cancel(&CancellationToken::new())
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(target_os = "macos")]
fn macos_package_pythons() -> impl Iterator<Item = PathBuf> {
    [
        "/opt/homebrew/bin/python3",
        "/opt/homebrew/bin/python3.12",
        "/usr/local/bin/python3",
        "/usr/local/bin/python3.12",
        "/Library/Frameworks/Python.framework/Versions/Current/bin/python3",
    ]
    .into_iter()
    .filter_map(|path| {
        let path = Path::new(path).canonicalize().ok()?;
        [
            "/opt/homebrew/bin",
            "/opt/homebrew/Cellar",
            "/usr/local/bin",
            "/usr/local/Cellar",
            "/Library/Frameworks/Python.framework",
        ]
        .iter()
        .any(|root| path.starts_with(root))
        .then_some(path)
    })
}

#[cfg(target_os = "macos")]
fn macos_uv_pythons(home: &Path) -> Vec<PathBuf> {
    if !home.is_absolute() {
        return Vec::new();
    }
    let Ok(home) = home.canonicalize() else {
        return Vec::new();
    };
    let root = home.join(".local/share/uv/python");
    // Keep the default data tree local to the account even if a directory was redirected.
    if root.canonicalize().ok().as_ref() != Some(&root) {
        return Vec::new();
    }
    let Ok(entries) = root.read_dir() else {
        return Vec::new();
    };
    let suffix = format!("-macos-{}-none", env::consts::ARCH);
    let mut installs = entries
        .take(64)
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let filename = entry.file_name();
            let name = filename.to_str()?;
            let version = name.strip_prefix("cpython-3.")?.strip_suffix(&suffix)?;
            let (minor, patch) = version.split_once('.')?;
            let minor: u16 = minor.parse().ok()?;
            let patch: u16 = patch.parse().ok()?;
            if name != format!("cpython-3.{minor}.{patch}{suffix}")
                || minor < 11
                || !entry.file_type().ok()?.is_dir()
            {
                return None;
            }
            let install = entry.path();
            let python = install
                .join(format!("bin/python3.{minor}"))
                .canonicalize()
                .ok()?;
            (python.starts_with(&install) && executable(&python))
                .then_some(((minor, patch), python))
        })
        .collect::<Vec<_>>();
    installs.sort_unstable_by_key(|(version, _)| std::cmp::Reverse(*version));
    installs.into_iter().take(8).map(|(_, path)| path).collect()
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_uv_discovery_accepts_only_contained_native_installs() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let root = home.join(".local/share/uv/python");
    let arch = env::consts::ARCH;
    let other_arch = if arch == "aarch64" {
        "x86_64"
    } else {
        "aarch64"
    };
    let create_install = |name: &str, minor: u16| {
        let bin = root.join(name).join("bin");
        fs::create_dir_all(&bin).unwrap();
        let path = bin.join(format!("python3.{minor}"));
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    let older = create_install(&format!("cpython-3.12.8-macos-{arch}-none"), 12);
    let newer = create_install(&format!("cpython-3.12.14-macos-{arch}-none"), 12);
    create_install(&format!("cpython-3.13.1-macos-{other_arch}-none"), 13);
    create_install(&format!("cpython-3.10.1-macos-{arch}-none"), 10);
    let escaped = create_install(&format!("cpython-3.15.1-macos-{arch}-none"), 15);
    fs::remove_file(&escaped).unwrap();
    symlink("/usr/bin/python3", &escaped).unwrap();
    symlink(
        older.parent().unwrap().parent().unwrap(),
        root.join(format!("cpython-3.16.1-macos-{arch}-none")),
    )
    .unwrap();
    assert_eq!(macos_uv_pythons(&home), [newer, older]);

    let redirected = home.join("redirected");
    fs::rename(&root, &redirected).unwrap();
    symlink(&redirected, &root).unwrap();
    assert!(macos_uv_pythons(&home).is_empty());
}

fn discover_python_environments_with_cancel(cancel: &CancellationToken) -> Vec<PythonEnvironment> {
    let deadline = Instant::now() + START_TIMEOUT * 2;
    let mut paths = vec![PathBuf::from("/usr/bin/python3")];
    if let Some(path) = env::var_os("PATH") {
        if let Some(p) = env::split_paths(&path)
            .map(|p| p.join("python3"))
            .find(|p| executable(p))
        {
            paths.push(p);
        }
    }
    #[cfg(target_os = "macos")]
    {
        paths.extend(macos_package_pythons());
        if let Some(home) = env::home_dir() {
            paths.extend(macos_uv_pythons(&home));
        }
    }
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .take_while(|_| !cancel.is_cancelled() && Instant::now() < deadline)
        .filter_map(|p| {
            // Keep virtual-environment symlinks; their parent determines sys.prefix.
            let p = p.parent()?.canonicalize().ok()?.join(p.file_name()?);
            if !seen.insert(p.clone()) || !executable(&p) {
                return None;
            }
            let workspace = tempfile::tempdir().ok()?;
            let mut worker = Process::spawn(&p, workspace.path(), "probe").ok()?;
            let env = worker
                .ready(deadline.min(Instant::now() + START_TIMEOUT), cancel)
                .ok()?;
            let path = p.to_str()?.to_owned();
            Some(PythonEnvironment {
                kernel: KernelRef {
                    kernel_id: format!("local-python:{path}"),
                    language: "python".into(),
                    runtime_kind: KernelRuntimeKind::LocalPython,
                    executable_path: Some(path),
                    version: Some(env.python_version.clone()),
                },
                environment: env,
            })
        })
        .collect()
}

pub fn discover_python_kernels() -> Vec<KernelRef> {
    discover_python_kernels_with_cancel(&CancellationToken::new())
}

pub fn discover_python_kernels_with_cancel(cancel: &CancellationToken) -> Vec<KernelRef> {
    discover_python_environments_with_cancel(cancel)
        .into_iter()
        .map(|e| e.kernel)
        .collect()
}

struct Process {
    child: Child,
    input: SyncSender<Vec<u8>>,
    frames: Receiver<Result<Vec<u8>>>,
    _cache: tempfile::TempDir,
}

impl Process {
    #[cfg(unix)]
    fn spawn(path: &Path, project: &Path, seed: &str) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        let cache = tempfile::Builder::new()
            .prefix("athena-kernel-")
            .tempdir()
            .map_err(crate::io_error)?;
        let mut child = Command::new(path)
            .args([
                "-s",
                "-P",
                "-B",
                "-u",
                "-c",
                WORKER,
                &MEMORY_LIMIT_BYTES.to_string(),
                seed,
            ])
            .current_dir(project)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C.UTF-8")
            .env("HOME", cache.path())
            .env("MPLCONFIGDIR", cache.path())
            .env("MPLBACKEND", "Agg")
            .env("OPENBLAS_NUM_THREADS", "1")
            .env("OMP_NUM_THREADS", "1")
            .env("PYTHONHASHSEED", if seed == "probe" { "0" } else { seed })
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| EngineError::new("kernel_start", e.to_string()))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (input, requests) = mpsc::sync_channel::<Vec<u8>>(1);
        thread::spawn(move || {
            for line in requests {
                if stdin.write_all(&line).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (tx, frames) = mpsc::sync_channel(1);
        thread::spawn(move || loop {
            let mut line = Vec::new();
            let read = (&mut stdout)
                .take(OUTPUT_LIMIT_BYTES as u64 + 1)
                .read_until(b'\n', &mut line);
            let frame = match read {
                Ok(n) if n > OUTPUT_LIMIT_BYTES => Err(limit()),
                Ok(n) if n > 0 && line.last() == Some(&b'\n') => Ok(line),
                _ => Err(transport()),
            };
            let failed = frame.is_err();
            if tx.send(frame).is_err() || failed {
                break;
            }
        });
        Ok(Self {
            child,
            input,
            frames,
            _cache: cache,
        })
    }

    #[cfg(not(unix))]
    fn spawn(_: &Path, _: &Path, _: &str) -> Result<Self> {
        Err(EngineError::new(
            "unsupported_kernel",
            "Local kernel requires POSIX address-space and process-group controls.",
        ))
    }

    fn next(
        &self,
        deadline: Instant,
        cancel: &CancellationToken,
        budget: &mut usize,
    ) -> Result<Value> {
        loop {
            if cancel.is_cancelled() {
                return Err(crate::cancelled());
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(crate::timeout)?;
            match self.frames.recv_timeout(left.min(POLL)) {
                Ok(frame) => {
                    let line = frame?;
                    *budget = budget.checked_sub(line.len()).ok_or_else(limit)?;
                    return serde_json::from_slice(&line).map_err(|_| transport());
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(transport()),
            }
        }
    }
    fn ready(&mut self, deadline: Instant, cancel: &CancellationToken) -> Result<Environment> {
        let mut budget = 16 * 1024;
        let frame = self.next(deadline, cancel, &mut budget)?;
        if frame["event"] != "ready" {
            return Err(transport());
        }
        decode(frame)
    }
    fn request(&self, msg: Value) -> Result<()> {
        let mut line = msg.to_string().into_bytes();
        line.push(b'\n');
        self.input.try_send(line).map_err(|_| transport())
    }

    #[cfg(unix)]
    fn signal(&self, signal: rustix::process::Signal) {
        if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
            let _ = rustix::process::kill_process_group(pid, signal);
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.signal(rustix::process::Signal::KILL);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub type_name: String,
    pub shape: Option<Vec<usize>>,
    pub summary: String,
}

#[derive(Default, Clone)]
pub struct KernelInterrupt(Arc<Mutex<Option<CancellationToken>>>);
impl KernelInterrupt {
    pub fn interrupt(&self) {
        if let Some(token) = self.0.lock().unwrap().as_ref() {
            token.cancel();
        }
    }
}

pub struct PythonKernelSession {
    executable: PathBuf,
    directory: PathBuf,
    project_id: String,
    seed: u32,
    process: Option<Process>,
    environment: Environment,
    active: KernelInterrupt,
    closed: bool,
}
impl PythonKernelSession {
    pub fn start(
        kernel: &KernelRef,
        project_id: &str,
        directory: &Path,
        seed: u32,
    ) -> Result<Self> {
        Self::start_with_cancel(
            kernel,
            project_id,
            directory,
            seed,
            &CancellationToken::new(),
        )
    }

    pub fn start_with_cancel(
        kernel: &KernelRef,
        project_id: &str,
        directory: &Path,
        seed: u32,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        if cancel.is_cancelled() {
            return Err(crate::cancelled());
        }
        kernel.validate()?;
        if kernel.runtime_kind != KernelRuntimeKind::LocalPython
            || kernel.language != "python"
            || project_id.trim().is_empty()
        {
            return Err(invalid(
                "Expected a trusted LocalPython kernel and project.",
            ));
        }
        let executable = kernel
            .executable_path
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| invalid("Expected absolute interpreter path."))?;
        let directory = fs::canonicalize(directory).map_err(crate::io_error)?;
        let mut process = Process::spawn(&executable, &directory, &seed.to_string())?;
        let environment = process.ready(Instant::now() + START_TIMEOUT, cancel)?;
        if kernel
            .version
            .as_ref()
            .is_some_and(|v| v != &environment.python_version)
        {
            return Err(invalid(
                "Local interpreter version changed after discovery.",
            ));
        }
        Ok(Self {
            executable,
            directory,
            project_id: project_id.into(),
            seed,
            process: Some(process),
            environment,
            active: Default::default(),
            closed: false,
        })
    }
    pub fn environment(&self) -> &Environment {
        &self.environment
    }
    pub fn process_id(&self) -> Option<u32> {
        self.process.as_ref().map(|p| p.child.id())
    }
    pub fn interrupt_handle(&self) -> KernelInterrupt {
        self.active.clone()
    }
    pub fn interrupt(&self) {
        self.active.interrupt();
    }
    pub fn shutdown(&mut self) {
        self.process.take();
        self.closed = true;
    }
    pub fn restart(&mut self) -> Result<()> {
        self.restart_with_cancel(&CancellationToken::new())
    }
    pub fn restart_with_cancel(&mut self, cancel: &CancellationToken) -> Result<()> {
        self.process.take();
        self.ensure_process(Instant::now() + START_TIMEOUT, cancel)
    }
    fn ensure_process(&mut self, deadline: Instant, cancel: &CancellationToken) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(crate::cancelled());
        }
        if self.closed {
            return Err(EngineError::new(
                "kernel_closed",
                "Kernel session has shut down.",
            ));
        }
        if self.process.is_none() {
            let mut process =
                Process::spawn(&self.executable, &self.directory, &self.seed.to_string())?;
            self.environment = process.ready(deadline, cancel)?;
            self.process = Some(process);
        }
        Ok(())
    }

    pub fn inspect_variables(&mut self) -> Result<Vec<Variable>> {
        self.inspect_variables_with_cancel(&CancellationToken::new())
    }
    pub fn inspect_variables_with_cancel(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<Variable>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        self.ensure_process(deadline, cancel)?;
        let p = self.process.as_ref().unwrap();
        let result = (|| {
            p.request(json!({"op":"inspect"}))?;
            let mut budget = OUTPUT_LIMIT_BYTES;
            let mut frame = p.next(deadline, cancel, &mut budget)?;
            if frame["event"] != "variables" {
                return Err(transport());
            }
            decode(frame["variables"].take())
        })();
        if result.is_err() {
            self.process.take();
        }
        result
    }

    pub fn execute_cell(
        &mut self,
        code: &str,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<CellExecution> {
        self.execute_streaming(code, timeout, cancel, |_, _| {})
    }

    pub fn execute_document_cell(
        &mut self,
        doc: &mut NotebookDocument,
        id: &str,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<()> {
        self.execute_document_cell_streaming(doc, id, timeout, cancel, |_, _| {})
    }

    pub fn execute_document_cell_streaming(
        &mut self,
        doc: &mut NotebookDocument,
        id: &str,
        timeout: Duration,
        cancel: CancellationToken,
        on_text: impl FnMut(Stream, &str),
    ) -> Result<()> {
        doc.validate()?;
        if self.project_id != doc.project_id {
            return Err(invalid("Notebook belongs to another project."));
        }
        let cell = doc
            .current
            .cells
            .iter()
            .find(|c| c.cell_id == id && c.kind == CellKind::Code)
            .ok_or_else(|| invalid("Expected code cell."))?;
        let run = self.execute_streaming(&cell.source, timeout, cancel, on_text)?;
        doc.record_execution(id, run)
    }

    pub fn execute_streaming(
        &mut self,
        code: &str,
        timeout: Duration,
        cancel: CancellationToken,
        mut on_text: impl FnMut(Stream, &str),
    ) -> Result<CellExecution> {
        if timeout.is_zero() || timeout > Duration::from_secs(3600) || code.len() > SOURCE_LIMIT {
            return Err(invalid("Invalid cell deadline or source size."));
        }
        if cancel.is_cancelled() {
            return Err(crate::cancelled());
        }
        let deadline = Instant::now() + timeout;
        let token = cancel.child_token();
        *self.active.0.lock().unwrap() = Some(token.clone());
        let result = (|| {
            self.ensure_process(deadline, &token)?;
            let p = self.process.as_ref().unwrap();
            p.request(json!({"op":"execute","source":code}))?;
            let mut budget = OUTPUT_LIMIT_BYTES;
            let mut outputs = Vec::new();
            loop {
                let mut f = p.next(deadline, &token, &mut budget)?;
                let sha256 = String::new();
                let output = match f["event"].as_str() {
                    Some("stream") => {
                        let stream = decode(f["stream"].take())?;
                        let text: String = decode(f["text"].take())?;
                        on_text(stream, &text);
                        if let Some(CellOutput::Text {
                            stream: prev,
                            text: buf,
                            ..
                        }) = outputs.last_mut()
                        {
                            if *prev == stream {
                                buf.push_str(&text);
                                continue;
                            }
                        }
                        CellOutput::Text {
                            stream,
                            text,
                            sha256,
                        }
                    }
                    Some("table") => CellOutput::TableJson {
                        table: decode(f["table"].take())?,
                        sha256,
                    },
                    Some("png") => CellOutput::ImagePngBase64 {
                        data: decode(f["data"].take())?,
                        sha256,
                    },
                    Some("error") => CellOutput::Error {
                        name: decode(f["name"].take())?,
                        message: decode(f["message"].take())?,
                        traceback: decode(f["traceback"].take())?,
                        sha256,
                    },
                    Some("done") => {
                        return Ok(CellExecution {
                            execution_count: decode(f["execution_count"].take())?,
                            environment: self.environment.clone(),
                            seed: self.seed,
                            outputs: outputs
                                .into_iter()
                                .map(CellOutput::seal)
                                .collect::<Result<_>>()?,
                        })
                    }
                    _ => return Err(transport()),
                };
                outputs.push(output);
            }
        })();
        self.active.0.lock().unwrap().take();
        if result.is_err() {
            #[cfg(unix)]
            if let Some(p) = &self.process {
                p.signal(rustix::process::Signal::INT);
                thread::sleep(Duration::from_millis(30));
            }
            self.process.take(); // Kill the group and synchronously reap, even if SIGINT was ignored.
        }
        result
    }
}
