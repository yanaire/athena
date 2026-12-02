//! Read-only native SDK helper transport. Helpers retain one root for the whole binding,
//! accept only discovery and capture, and return a digest and bounded tree.
use super::*;
use serde::Deserialize;
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const MAX_REPLY: u64 = 1 << 20;
const DEADLINE: Duration = Duration::from_secs(5);

pub(super) fn bind(
    platform: Platform,
    mode: NativeMode,
    ladder: &ExecutionLadder,
    pid: u32,
    window: u64,
    helper: &'static str,
) -> Result<(ComputerUseRuntime<impl WindowAdapter>, OperatorControl), ComputerUseError> {
    platform.bind_backend(
        mode,
        ladder,
        &pid.to_string(),
        &window.to_string(),
        move || {
            if pid == 0 || window == 0 {
                return Err(ComputerUseError::WindowUnavailable);
            }
            let path = std::env::current_exe()
                .map_err(|_| ComputerUseError::AdapterFailure)?
                .with_file_name(helper);
            let child = Command::new(path)
                .arg(pid.to_string())
                .arg(window.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| ComputerUseError::AdapterFailure)?;
            Ok(Probe {
                session: RefCell::new(Some(Session::new(child))),
                platform,
                app_id: pid.to_string(),
                window_id: window.to_string(),
            })
        },
    )
}

struct Session {
    child: Child,
    input: ChildStdin,
    replies: Receiver<Vec<u8>>,
}

impl Session {
    fn new(mut child: Child) -> Self {
        let input = child.stdin.take().expect("piped stdin");
        let mut reader = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (tx, replies) = mpsc::sync_channel(1);
        thread::spawn(move || loop {
            let mut line = Vec::new();
            if reader
                .by_ref()
                .take(MAX_REPLY + 1)
                .read_until(b'\n', &mut line)
                .is_err()
                || line.len() as u64 > MAX_REPLY
                || !line.ends_with(b"\n")
                || tx.send(line).is_err()
            {
                break;
            }
        });
        Self {
            child,
            input,
            replies,
        }
    }

    fn request(
        &mut self,
        command: &[u8],
        context: Option<&ActionContext>,
    ) -> Result<Vec<u8>, ComputerUseError> {
        let start = Instant::now();
        self.input
            .write_all(command)
            .map_err(|_| ComputerUseError::WindowUnavailable)?;
        loop {
            if let Some(context) = context {
                context.checkpoint()?;
            }
            if start.elapsed() >= DEADLINE {
                return Err(ComputerUseError::AdapterFailure);
            }
            match self.replies.recv_timeout(Duration::from_millis(20)) {
                Ok(bytes) => return Ok(bytes),
                Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(ComputerUseError::WindowUnavailable)
                }
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Probe {
    session: RefCell<Option<Session>>,
    platform: Platform,
    app_id: String,
    window_id: String,
}

#[derive(Deserialize)]
struct Discovery {
    title: String,
    pid: u32,
    window: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Id {
    Ax(u64),
    Uia(Vec<i32>),
}

#[derive(Deserialize)]
struct ProbeNode {
    parent: Option<usize>,
    id: Id,
    role: String,
    label: String,
    bounds: [u32; 4],
}

#[derive(Deserialize)]
struct Capture {
    #[serde(flatten)]
    scope: Discovery,
    width: u32,
    height: u32,
    origin: (f64, f64),
    scale: f64,
    sha256: String,
    nodes: Vec<ProbeNode>,
    truncated: bool,
}

impl Probe {
    fn request<T: serde::de::DeserializeOwned>(
        &self,
        command: &[u8],
        context: Option<&ActionContext>,
    ) -> Result<T, ComputerUseError> {
        let mut slot = self.session.borrow_mut();
        let session = slot.as_mut().ok_or(ComputerUseError::WindowUnavailable)?;
        let result = session.request(command, context).and_then(|line| {
            serde_json::from_slice(&line).map_err(|_| ComputerUseError::InvalidCapture)
        });
        if result.is_err() {
            slot.take();
        } // Never reuse a stream with an outstanding reply.
        result
    }

    fn scope(&self, d: Discovery) -> Result<AppWindowScope, ComputerUseError> {
        if d.pid.to_string() != self.app_id || d.window.to_string() != self.window_id {
            return Err(ComputerUseError::ScopeMismatch);
        }
        Ok(AppWindowScope {
            app_id: self.app_id.clone(),
            window_id: self.window_id.clone(),
            title: d.title,
            sensitive_window_guard: SensitiveWindowGuard::Unclassified,
        })
    }
}

impl NativeWindowHost for Probe {
    fn discover(&self) -> Result<AppWindowScope, ComputerUseError> {
        self.scope(self.request(b"discover\n", None)?)
    }

    fn snapshot(
        &self,
        scope: &AppWindowScope,
        context: &ActionContext,
    ) -> Result<NativeSnapshot, ComputerUseError> {
        let acquired = Instant::now();
        let data: Capture = self.request(b"capture\n", Some(context))?;
        if &self.scope(data.scope)? != scope {
            return Err(ComputerUseError::ScopeMismatch);
        }
        let screenshot =
            ScreenshotRef::from_native_digest(scope.clone(), data.width, data.height, data.sha256)?;
        let geometry = WindowGeometry::new(
            self.platform,
            data.width,
            data.height,
            data.origin,
            data.scale,
        )?;
        let mut tree: Option<AccessibilityTree> = None;
        let mut ids = Vec::new();
        for record in data.nodes {
            let [x, y, width, height] = record.bounds;
            let node = AccessibilityNode {
                role: record.role,
                label: record.label,
                bounds: Bounds {
                    x,
                    y,
                    width,
                    height,
                },
                actionable: false,
            };
            match (&mut tree, record.parent) {
                (None, None) => tree = Some(AccessibilityTree::new(node)),
                (Some(t), Some(parent)) => {
                    t.push_child(parent, node)
                        .ok_or(ComputerUseError::InvalidCapture)?;
                }
                _ => return Err(ComputerUseError::InvalidCapture),
            }
            ids.push(match record.id {
                Id::Ax(id) => ElementIdentity::Ax(id),
                Id::Uia(id) => ElementIdentity::Uia(id),
            });
        }
        let mut accessibility = tree.ok_or(ComputerUseError::InvalidCapture)?;
        if data.truncated {
            accessibility.mark_truncated();
        }
        NativeSnapshot::new(
            WindowObservation {
                screenshot,
                accessibility,
            },
            ids,
            geometry,
            acquired,
        )
    }

    fn classify_target(
        &self,
        _: &AppWindowScope,
        _: &InputAction,
        _: &ActionContext,
    ) -> Result<LiveTarget, ComputerUseError> {
        Err(ComputerUseError::BackendDisabled)
    }

    fn dispatch(&mut self, _: ApprovedNativeInput<'_>) -> Result<(), DispatchError> {
        Err(DispatchError::Rejected(ComputerUseError::BackendDisabled))
    }
}
