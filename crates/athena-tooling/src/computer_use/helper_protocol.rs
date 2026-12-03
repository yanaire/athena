//! Private stdio connection to exactly one retained window. Only the controller can
//! supply an approved input. A failed exchange permanently retires the connection.
#![forbid(unsafe_code)]

pub use super::probe::{Capture, Discovery, Id, ProbeNode};
use super::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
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

#[derive(Default)]
struct BoundedFrameWriter(Vec<u8>);

impl Write for BoundedFrameWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let len = self.0.len();
        if bytes.len() > MAX_FRAME_BYTES - 1 - len {
            return Err(io::Error::other("helper frame exceeds limit"));
        }
        // Include the LF in every capacity decision. Unrestricted Vec growth can
        // otherwise double the allocation past the limit even for a valid frame.
        let required = len + bytes.len() + 1;
        if required > self.0.capacity() {
            let capacity = required.next_power_of_two().max(128);
            self.0.reserve_exact(capacity - len);
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let mut writer = BoundedFrameWriter::default();
    serde_json::to_writer(&mut writer, value).map_err(|_| Error::HelperProtocol)?;
    writer.0.push(b'\n');
    Ok(writer.0)
}

/// Reject inputs that cannot fit even without JSON escaping, before copying
/// the action for review or resolution. The writer checks the exact wire size.
pub(super) fn check_action_size<C>(action: &InputAction<C>) -> Result<(), Error> {
    let mut remaining = MAX_FRAME_BYTES - 1;
    let mut charge_string = |value: &str| {
        remaining = remaining
            .checked_sub(value.len())
            .and_then(|n| n.checked_sub(2)) // JSON string quotes
            .ok_or(Error::HelperProtocol)?;
        Ok(())
    };
    match action {
        InputAction::TypeText(text) => charge_string(text),
        InputAction::KeyChord(keys) => keys.iter().try_for_each(|key| charge_string(key)),
        _ => Ok(()),
    }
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

/// Stop and session teardown may race. Only the owner that takes the child
/// kills and waits, and both callers wait for reaping to finish.
pub(super) struct HelperChild(Mutex<Option<Child>>);

impl HelperChild {
    fn id(&self) -> Option<u32> {
        self.0
            .lock()
            .expect("helper child poisoned")
            .as_ref()
            .map(Child::id)
    }

    pub(super) fn reap(&self) {
        let mut slot = self.0.lock().expect("helper child poisoned");
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) struct Session {
    pub(super) child: Arc<HelperChild>,
    commands: Option<Sender<Vec<u8>>>,
    replies: Receiver<Result<Vec<u8>, Error>>,
    worker: Option<JoinHandle<()>>,
    last_id: u32,
}

impl Session {
    pub(super) fn spawn(mut command: Command) -> Result<Self, Error> {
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
            child: Arc::new(HelperChild(Mutex::new(Some(child)))),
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
                            // Take bounds read_until even if the peer never sends LF.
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
            if self.child.id().is_none() {
                return Err(Error::EmergencyStopped);
            }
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
                    checkpoint()?;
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
        self.child.reap();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct ExchangeFailure {
    reason: Error,
    sent_to_worker: bool,
}

#[derive(Clone, Copy)]
enum Transport {
    Platform(NativeMode),
    #[cfg(target_os = "linux")]
    SimulatedAdapter,
}

pub struct HelperProcessBackend {
    session: RefCell<Option<Session>>,
    // Keep this window's shared stop registration alive even before binding.
    _window_control: EmergencyStop,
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
        let stop = dispatch::window_control(&pid.to_string(), &window.to_string());
        let session = stop.spawn_helper(command)?;
        Ok(Self {
            session: RefCell::new(Some(session)),
            _window_control: stop,
            platform,
            pid,
            window,
            transport,
            timeout,
        })
    }

    pub fn process_id(&self) -> Option<u32> {
        self.session.borrow().as_ref().and_then(|s| s.child.id())
    }

    fn request(
        &self,
        request: Request,
        context: Option<&ActionContext>,
        deadline: Instant,
    ) -> Result<(u32, Response), ExchangeFailure> {
        let mut slot = self.session.borrow_mut();
        let session = slot.as_mut().ok_or(ExchangeFailure {
            reason: Error::WindowUnavailable,
            sent_to_worker: false,
        })?;
        let previous_id = session.last_id;
        match session.exchange(request, context, deadline) {
            Ok(reply) => Ok(reply),
            Err(reason) => {
                let sent_to_worker = session.last_id != previous_id;
                slot.take();
                Err(ExchangeFailure {
                    reason,
                    sent_to_worker,
                })
            }
        }
    }

    fn read(
        &self,
        request: Request,
        ctx: Option<&ActionContext>,
        deadline: Instant,
    ) -> Result<(u32, Response), Error> {
        match self
            .request(request, ctx, deadline)
            .map_err(|failure| failure.reason)?
        {
            (_, Response::Error { code }) => Err(code.into()),
            reply => Ok(reply),
        }
    }

    fn scope(&self, data: &Discovery) -> Result<AppWindowScope, Error> {
        if (self.pid, self.window) != (data.pid, data.window) {
            self.session.take();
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
        check_action_size(action)?;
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
        let target = self
            .snapshot_from_capture(capture, scope, Instant::now())?
            .live_target(index, risk, unobscured)?;
        Ok((id, target))
    }

    fn snapshot_from_capture(
        &self,
        capture: Capture,
        scope: &AppWindowScope,
        acquired: Instant,
    ) -> Result<NativeSnapshot, Error> {
        capture
            .snapshot(self.platform, scope.clone(), acquired)
            .inspect_err(|_| {
                self.session.take();
            })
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
        self.snapshot_from_capture(capture, scope, acquired)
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
                Err(failure) if !failure.sent_to_worker => {
                    Err(DispatchError::Rejected(failure.reason))
                }
                // Once queued to the worker, a lost acknowledgement can race delivery.
                _ => Err(DispatchError::Uncertain),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{ser::SerializeSeq, Serializer};
    use std::cell::Cell;

    #[test]
    fn serializer_stops_visiting_items_at_the_first_over_limit_write() {
        struct Chunks<'a> {
            chunk: &'a str,
            visits: Cell<usize>,
        }
        impl Serialize for Chunks<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut seq = serializer.serialize_seq(None)?;
                for _ in 0..64 {
                    self.visits.set(self.visits.get() + 1);
                    seq.serialize_element(self.chunk)?;
                }
                seq.end()
            }
        }
        let chunk = "x".repeat(MAX_FRAME_BYTES / 4);
        let input = Chunks {
            chunk: &chunk,
            visits: Cell::new(0),
        };
        assert_eq!(encode(&input), Err(Error::HelperProtocol));
        assert_eq!(input.visits.get(), 4);
    }
}
