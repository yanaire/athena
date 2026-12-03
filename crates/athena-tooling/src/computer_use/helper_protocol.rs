//! Private stdio connection to exactly one retained window. Only the controller can
//! supply an approved input. A failed exchange permanently retires the connection.
#![forbid(unsafe_code)]

pub use super::probe::{Capture, Discovery, Id, ProbeNode};
use super::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const PROTOCOL_VERSION: u32 = 1;
/// Includes the terminating LF. CRLF and control characters within the frame are invalid.
pub const MAX_FRAME_BYTES: usize = 1 << 20;
const DEADLINE: Duration = Duration::from_secs(5);
use ComputerUseError as Error;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Discover {},
    Observe {},
    Resolve {
        action: InputAction,
    },
    /// The immediately preceding resolve ID pins the recipient, risk and exact action.
    Dispatch {
        target: u32,
        action: InputAction,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HelperRequest {
    pub version: u32,
    pub id: u32,
    pub request: Request,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Discover {
        scope: Discovery,
    },
    Observe {
        capture: Capture,
    },
    Resolve {
        capture: Capture,
        index: usize,
        risk: ActionRisk,
        unobscured: bool,
    },
    Dispatch {},
    Error {
        code: HelperError,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum HelperError {
    BackendDisabled,
    UnverifiedOnHost,
    ElementChanged,
    StaleObservation,
    WindowUnavailable,
}

impl From<HelperError> for Error {
    fn from(code: HelperError) -> Self {
        match code {
            HelperError::BackendDisabled => Self::BackendDisabled,
            HelperError::UnverifiedOnHost => Self::UnverifiedOnHost,
            HelperError::ElementChanged => Self::ElementChanged,
            HelperError::StaleObservation => Self::StaleObservation,
            HelperError::WindowUnavailable => Self::WindowUnavailable,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HelperResponse {
    pub version: u32,
    pub id: u32,
    pub response: Response,
}

// Serde also accepts positional arrays for structs and tagged objects for unit
// variants. The helpers require named fields and bare strings, respectively.
fn has_wire_shape(value: &serde_json::Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    fields.iter().all(|(name, value)| match name.as_str() {
        "request" | "response" | "scope" | "capture" | "Click" | "Scroll" => has_wire_shape(value),
        "nodes" => value
            .as_array()
            .is_some_and(|nodes| nodes.iter().all(has_wire_shape)),
        "action" => value.as_str() == Some("Focus") || has_wire_shape(value),
        "Focus" => false,
        "code" | "risk" | "op" => value.is_string(),
        _ => true,
    })
}

fn decode<T: DeserializeOwned>(frame: &[u8]) -> Result<T, Error> {
    let body = frame.strip_suffix(b"\n").ok_or(Error::HelperProtocol)?;
    if frame.len() > MAX_FRAME_BYTES || body.iter().any(u8::is_ascii_control) {
        return Err(Error::HelperProtocol);
    }
    if !has_wire_shape(&serde_json::from_slice(body).map_err(|_| Error::HelperProtocol)?) {
        return Err(Error::HelperProtocol);
    }
    // Decode the original bytes so duplicate fields remain visible to Serde.
    serde_json::from_slice(body).map_err(|_| Error::HelperProtocol)
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let mut frame = serde_json::to_vec(value).map_err(|_| Error::HelperProtocol)?;
    frame.push(b'\n');
    if frame.len() > MAX_FRAME_BYTES {
        return Err(Error::HelperProtocol);
    }
    Ok(frame)
}

impl HelperRequest {
    fn validate(&self) -> Result<(), Error> {
        if self.version != PROTOCOL_VERSION || self.id == 0 {
            return Err(Error::HelperProtocol);
        }
        let action = match &self.request {
            Request::Discover {} | Request::Observe {} => return Ok(()),
            Request::Resolve { action } => action,
            Request::Dispatch { target, action }
                if target.checked_add(1) == Some(self.id) && *target != 0 =>
            {
                action
            }
            Request::Dispatch { .. } => return Err(Error::HelperProtocol),
        };
        let clean = |s: &str| !s.is_empty() && !s.chars().any(char::is_control);
        match action {
            InputAction::TypeText(text) if !clean(text) => Err(Error::InvalidInput),
            InputAction::KeyChord(keys) if keys.is_empty() || !keys.iter().all(|k| clean(k)) => {
                Err(Error::InvalidInput)
            }
            _ => Ok(()),
        }
    }

    pub fn from_frame(frame: &[u8]) -> Result<Self, Error> {
        let request: Self = decode(frame)?;
        request.validate()?;
        Ok(request)
    }

    pub fn to_frame(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        encode(self)
    }
}

impl HelperResponse {
    fn validate(&self, request: &HelperRequest) -> Result<(), Error> {
        let matches = match (&request.request, &self.response) {
            (_, Response::Error { .. }) | (Request::Dispatch { .. }, Response::Dispatch {}) => true,
            (Request::Discover {}, Response::Discover { scope }) => scope.valid(),
            (Request::Observe {}, Response::Observe { capture }) => capture.valid(),
            (Request::Resolve { .. }, Response::Resolve { capture, index, .. }) => {
                capture.valid() && *index < capture.nodes.len()
            }
            _ => false,
        };
        if self.version == PROTOCOL_VERSION && self.id == request.id && matches {
            Ok(())
        } else {
            Err(Error::HelperProtocol)
        }
    }

    pub fn from_frame(frame: &[u8], request: &HelperRequest) -> Result<Self, Error> {
        let response: Self = decode(frame)?;
        response.validate(request)?;
        Ok(response)
    }

    pub fn to_frame(&self, request: &HelperRequest) -> Result<Vec<u8>, Error> {
        self.validate(request)?;
        encode(self)
    }
}

struct Session {
    child: Child,
    commands: Option<Sender<Vec<u8>>>,
    replies: Receiver<Result<Vec<u8>, Error>>,
    worker: Option<JoinHandle<()>>,
    last_id: u32,
}

impl Session {
    fn spawn(mut command: Command) -> Result<Self, Error> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::WindowUnavailable)?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (tx, commands) = mpsc::channel::<Vec<u8>>();
        let (replies, rx) = mpsc::channel();
        let mut session = Self {
            child,
            commands: Some(tx),
            replies: rx,
            worker: None,
            last_id: 0,
        };
        // The owner can kill the child even while the worker is blocked writing a full pipe.
        session.worker = Some(
            thread::Builder::new()
                .name("native-helper-stdio".into())
                .spawn(move || {
                    for request in commands {
                        let result = (|| {
                            stdin
                                .write_all(&request)
                                .map_err(|_| Error::WindowUnavailable)?;
                            let mut frame = Vec::new();
                            stdout
                                .by_ref()
                                .take(MAX_FRAME_BYTES as u64)
                                .read_until(b'\n', &mut frame)
                                .map_err(|_| Error::WindowUnavailable)?;
                            if !frame.ends_with(b"\n") {
                                return Err(Error::HelperProtocol);
                            }
                            Ok(frame)
                        })();
                        let failed = result.is_err();
                        if replies.send(result).is_err() || failed {
                            break;
                        }
                    }
                })
                .map_err(|_| Error::AdapterFailure)?,
        );
        Ok(session)
    }

    fn exchange(
        &mut self,
        request: Request,
        context: Option<&ActionContext>,
        deadline: Instant,
    ) -> Result<(u32, Response), Error> {
        let id = self.last_id.checked_add(1).ok_or(Error::HelperProtocol)?;
        let request = HelperRequest {
            version: PROTOCOL_VERSION,
            id,
            request,
        };
        let frame = request.to_frame()?;
        let checkpoint = || {
            if let Some(ctx) = context {
                ctx.checkpoint()?;
            }
            deadline
                .checked_duration_since(Instant::now())
                .ok_or(Error::HelperTimeout)
        };
        checkpoint()?;
        self.commands
            .as_ref()
            .expect("live worker")
            .send(frame)
            .map_err(|_| Error::WindowUnavailable)?;
        self.last_id = id;
        loop {
            let remaining = checkpoint()?;
            match self
                .replies
                .recv_timeout(remaining.min(Duration::from_millis(10)))
            {
                Ok(frame) => {
                    let reply = HelperResponse::from_frame(&frame?, &request)?;
                    checkpoint()?;
                    return Ok((id, reply.response));
                }
                Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => return Err(Error::WindowUnavailable),
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.commands.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Clone, Copy)]
enum Transport {
    Platform(NativeMode),
    #[cfg(target_os = "linux")]
    SimulatedAdapter,
}

pub struct HelperProcessBackend {
    session: RefCell<Option<Session>>,
    platform: Platform,
    pid: u32,
    window: u64,
    transport: Transport,
    timeout: Duration,
}

impl HelperProcessBackend {
    /// Open a physical dispatch session only after the reviewed host gate allows it.
    pub fn open(
        platform: Platform,
        mode: NativeMode,
        pid: u32,
        window: u64,
    ) -> Result<Self, Error> {
        Self::check_physical_dispatch(platform, mode)?;
        Self::spawn_platform(platform, mode, pid, window, true)
    }

    fn check_physical_dispatch(platform: Platform, mode: NativeMode) -> Result<(), Error> {
        match platform.descriptor().verification {
            HostVerification::UnverifiedOnLinuxHost => Err(Error::UnverifiedOnLinuxHost),
            _ if mode != NativeMode::HostAcceptance => Err(Error::BackendDisabled),
            HostVerification::UnverifiedOnHost => Err(Error::UnverifiedOnHost),
            HostVerification::VerifiedOnHost => platform.check_activation(mode),
        }
    }

    pub(super) fn open_probe(
        platform: Platform,
        mode: NativeMode,
        pid: u32,
        window: u64,
    ) -> Result<Self, Error> {
        platform.check_activation(mode)?;
        Self::spawn_platform(platform, mode, pid, window, false)
    }

    fn spawn_platform(
        platform: Platform,
        mode: NativeMode,
        pid: u32,
        window: u64,
        dispatch: bool,
    ) -> Result<Self, Error> {
        let name = match platform {
            Platform::MacOs => "athena-ax-probe",
            Platform::Windows => "athena-uia-probe.exe",
        };
        let path = std::env::current_exe()
            .map_err(|_| Error::AdapterFailure)?
            .with_file_name(name);
        let mut command = Command::new(path);
        command.arg(pid.to_string()).arg(window.to_string());
        if dispatch {
            command.arg("--host-acceptance-dispatch");
        }
        Self::spawn(
            command,
            platform,
            pid,
            window,
            Transport::Platform(mode),
            DEADLINE,
        )
    }

    /// Fixed in-memory Safe Test App on Ubuntu. No caller-supplied executable, script,
    /// shell, environment overrides or native input methods.
    #[cfg(target_os = "linux")]
    pub fn simulated_adapter(pid: u32, window: u64, timeout: Duration) -> Result<Self, Error> {
        let mut command = Command::new("/usr/bin/python3");
        command
            .env_clear()
            .args(["-ISuc", include_str!("simulated_helper.py")])
            .arg(pid.to_string())
            .arg(window.to_string());
        Self::spawn(
            command,
            Platform::MacOs,
            pid,
            window,
            Transport::SimulatedAdapter,
            timeout,
        )
    }

    fn spawn(
        command: Command,
        platform: Platform,
        pid: u32,
        window: u64,
        transport: Transport,
        timeout: Duration,
    ) -> Result<Self, Error> {
        if pid == 0 || window == 0 || timeout.is_zero() || timeout > DEADLINE {
            return Err(Error::InvalidInput);
        }
        Ok(Self {
            session: RefCell::new(Some(Session::spawn(command)?)),
            platform,
            pid,
            window,
            transport,
            timeout,
        })
    }

    pub fn process_id(&self) -> Option<u32> {
        self.session.borrow().as_ref().map(|s| s.child.id())
    }

    fn request(
        &self,
        request: Request,
        context: Option<&ActionContext>,
        deadline: Instant,
    ) -> Result<(u32, Response), Error> {
        let mut slot = self.session.borrow_mut();
        let result = slot
            .as_mut()
            .ok_or(Error::WindowUnavailable)?
            .exchange(request, context, deadline);
        if result.is_err() {
            slot.take();
        }
        result
    }

    fn read(
        &self,
        request: Request,
        ctx: Option<&ActionContext>,
        deadline: Instant,
    ) -> Result<(u32, Response), Error> {
        match self.request(request, ctx, deadline)? {
            (_, Response::Error { code }) => Err(code.into()),
            reply => Ok(reply),
        }
    }

    fn scope(&self, data: &Discovery) -> Result<AppWindowScope, Error> {
        if (self.pid, self.window) != (data.pid, data.window) {
            return Err(Error::ScopeMismatch);
        }
        let guard = match self.transport {
            Transport::Platform(_) => SensitiveWindowGuard::Unclassified,
            #[cfg(target_os = "linux")]
            Transport::SimulatedAdapter => SensitiveWindowGuard::Ordinary,
        };
        Ok(AppWindowScope {
            app_id: data.pid.to_string(),
            window_id: data.window.to_string(),
            title: data.title.clone(),
            sensitive_window_guard: guard,
        })
    }

    fn discovery(&self, ctx: Option<&ActionContext>) -> Result<AppWindowScope, Error> {
        let (_, Response::Discover { scope }) =
            self.read(Request::Discover {}, ctx, Instant::now() + self.timeout)?
        else {
            return Err(Error::HelperProtocol);
        };
        self.scope(&scope)
    }

    fn resolve(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        ctx: &ActionContext,
        deadline: Instant,
    ) -> Result<(u32, LiveTarget), Error> {
        let (
            id,
            Response::Resolve {
                capture,
                index,
                risk,
                unobscured,
            },
        ) = self.read(
            Request::Resolve {
                action: action.clone(),
            },
            Some(ctx),
            deadline,
        )?
        else {
            return Err(Error::HelperProtocol);
        };
        if self.scope(&capture.scope)? != *scope {
            return Err(Error::ScopeMismatch);
        }
        let target = capture.target(self.platform, scope.clone(), index, risk, unobscured)?;
        Ok((id, target))
    }
}

impl NativeBackend for HelperProcessBackend {
    fn discover(&self) -> Result<AppWindowScope, Error> {
        self.discovery(None)
    }
    fn discover_with_context(&self, ctx: &ActionContext) -> Result<AppWindowScope, Error> {
        self.discovery(Some(ctx))
    }

    fn snapshot(
        &self,
        scope: &AppWindowScope,
        ctx: &ActionContext,
    ) -> Result<NativeSnapshot, Error> {
        let acquired = Instant::now();
        let (_, Response::Observe { capture }) =
            self.read(Request::Observe {}, Some(ctx), acquired + self.timeout)?
        else {
            return Err(Error::HelperProtocol);
        };
        if self.scope(&capture.scope)? != *scope {
            return Err(Error::ScopeMismatch);
        }
        capture.snapshot(self.platform, scope.clone(), acquired)
    }

    fn classify_target(
        &self,
        scope: &AppWindowScope,
        action: &InputAction,
        ctx: &ActionContext,
    ) -> Result<LiveTarget, Error> {
        self.resolve(scope, action, ctx, Instant::now() + self.timeout)
            .map(|(_, live)| live)
    }

    fn dispatch(&mut self, permit: ApprovedNativeInput<'_>) -> Result<(), DispatchError> {
        match self.transport {
            Transport::Platform(mode) => Self::check_physical_dispatch(self.platform, mode)
                .map_err(DispatchError::Rejected)?,
            #[cfg(target_os = "linux")]
            Transport::SimulatedAdapter => (),
        }
        let ctx = permit.context;
        let deadline = (Instant::now() + self.timeout)
            .min(permit.expires_at)
            .min(permit.snapshot.valid_until());
        let (target, live) = self
            .resolve(&permit.classified.scope, permit.action(), ctx, deadline)
            .map_err(DispatchError::Rejected)?;
        permit.commit(&live, |action, _| {
            match self.request(
                Request::Dispatch {
                    target,
                    action: action.clone(),
                },
                Some(ctx),
                deadline,
            ) {
                Ok((_, Response::Dispatch {})) => Ok(()),
                Ok((_, Response::Error { code })) => Err(DispatchError::Rejected(code.into())),
                // A write, lost acknowledgement or cancellation can race delivery.
                _ => Err(DispatchError::Uncertain),
            }
        })
    }
}
