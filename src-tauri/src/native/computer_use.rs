#![forbid(unsafe_code)]

use athena_core::engineering::RuntimeKind;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Mutex, MutexGuard},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

const WORKER: &str = include_str!("../../../scripts/computer-use-agent.mjs");
const APPROVED_APPS: &[&str] = &[
    "MATLAB",
    "FreeCAD",
    "KiCad",
    "LTspice",
    "COMSOL",
    "SolidWorks",
    "ANSYS",
];
const ACTIONS: &[&str] = &["focus_app", "click", "type", "hotkey", "wait", "capture"];
const RESUME_CONTROLS: &str = "resume_controls";
const MAX_REQUEST: usize = 16 * 1024;
const MAX_OUTPUT: u64 = 24 * 1024 * 1024;
// A first macOS input can include a cold Swift SDK module build.
const WORKER_TIMEOUT: Duration = Duration::from_secs(75);
const PROCESS_POLL: Duration = Duration::from_millis(10);
const STOP_REQUESTED: &str = "Emergency stop requested.";
const STOPPED: &str = "Emergency stop cancelled the pending computer-use step.";
const INTERRUPTED: &str =
    "Emergency stop interrupted the active worker. The app may already have received input.";
const UNAVAILABLE: &str = "The computer-use worker is unavailable.";

#[cfg(target_os = "macos")]
const NODE_PATHS: &[&str] = &[
    "/opt/homebrew/bin/node",
    "/usr/local/bin/node",
    "/usr/bin/node",
];
#[cfg(target_os = "linux")]
const NODE_PATHS: &[&str] = &["/usr/bin/node", "/usr/local/bin/node"];
#[cfg(windows)]
// shortcut: the standard MSI destinations, extend with trusted discovery for other installs.
const NODE_PATHS: &[&str] = &[
    r"C:\Program Files\nodejs\node.exe",
    r"C:\Program Files (x86)\nodejs\node.exe",
];
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
const NODE_PATHS: &[&str] = &[];

#[derive(Serialize)]
pub(crate) struct ComputerUseStatus {
    enabled_for_approved_apps: bool,
    os: &'static str,
    backends: Vec<String>,
    default_approved_apps: &'static [&'static str],
    requires_user_approval: bool,
    screen_recording_ready: bool,
    accessibility_ready: bool,
    emergency_stopped: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerStatus {
    ok: bool,
    available: bool,
    backends: Vec<String>,
    screen_recording_ready: bool,
    accessibility_ready: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum RouteMode {
    Plugin,
    ComputerUse,
}

#[derive(Serialize)]
pub(crate) struct ComputerUseRoute {
    mode: RouteMode,
    runtime_kind: RuntimeKind,
    target_app: Option<String>,
    reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bundle_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    process_names: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerRoute {
    ok: bool,
    mode: String,
    runtime_kind: String,
    target_app: Option<String>,
    reason: String,
    plugin_id: Option<String>,
    bundle_id: Option<String>,
    process_names: Option<Vec<String>>,
}

impl TryFrom<WorkerRoute> for ComputerUseRoute {
    type Error = String;

    fn try_from(route: WorkerRoute) -> Result<Self, Self::Error> {
        if !route.ok {
            return Err(route.reason);
        }
        let (mode, runtime_kind) = match (route.mode.as_str(), route.runtime_kind.as_str()) {
            ("plugin", "local_process") => (RouteMode::Plugin, RuntimeKind::LocalProcess),
            ("computer_use", "computer_use") => (RouteMode::ComputerUse, RuntimeKind::ComputerUse),
            _ => return Err("The worker returned an unsupported computer-use route.".into()),
        };
        Ok(Self {
            mode,
            runtime_kind,
            target_app: route.target_app,
            reason: route.reason,
            plugin_id: route.plugin_id,
            bundle_id: route.bundle_id,
            process_names: route.process_names,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ComputerUseStepRequest {
    user_approved: bool,
    app_name: String,
    emergency_stop: bool,
    action: String,
    params: Map<String, Value>,
    expected_window: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ComputerUseStepResult {
    ok: bool,
    action: String,
    app_name: String,
    screenshot_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_token: Option<String>,
    receipt_sha256: String,
    message: String,
    receipt: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerStep {
    ok: bool,
    screenshot_base64: Option<String>,
    window_token: Option<String>,
    receipt_sha256: String,
    message: String,
    receipt: Value,
}

impl WorkerStep {
    fn into_result(self, app: &str, action: &str) -> ComputerUseStepResult {
        let capture = self.ok && action == "capture";
        ComputerUseStepResult {
            ok: self.ok,
            action: action.into(),
            app_name: app.into(),
            screenshot_base64: self.screenshot_base64.filter(|_| capture),
            window_token: self
                .window_token
                .filter(|token| capture && valid_window_token(token)),
            receipt_sha256: self.receipt_sha256,
            message: self.message,
            receipt: self.receipt,
        }
    }
}

#[derive(Serialize)]
#[serde(
    tag = "command",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum WorkerRequest<'a> {
    CheckPermissions,
    ResolveFallback {
        tool_name: &'a str,
        installed_plugins: &'a [String],
    },
    ExecuteStep {
        approved: bool,
        app_name: &'a str,
        emergency_stop: bool,
        action: &'a str,
        params: &'a Map<String, Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_window: Option<&'a str>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Controls {
    Ready,
    Running,
    Stopping,
    Stopped,
}

static CONTROLS: Mutex<Controls> = Mutex::new(Controls::Ready);

struct ActiveStep;

impl ActiveStep {
    fn state() -> MutexGuard<'static, Controls> {
        CONTROLS.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn reserve() -> Result<Self, &'static str> {
        let mut state = Self::state();
        match *state {
            Controls::Ready => {
                *state = Controls::Running;
                Ok(Self)
            }
            Controls::Running => Err("Another computer-use step is active."),
            Controls::Stopping | Controls::Stopped => {
                Err("Emergency stop is active. Resume controls before approving a new step.")
            }
        }
    }

    fn stop() {
        let mut state = Self::state();
        *state = match *state {
            Controls::Running | Controls::Stopping => Controls::Stopping,
            Controls::Ready | Controls::Stopped => Controls::Stopped,
        };
    }

    fn resume() -> Result<(), &'static str> {
        let mut state = Self::state();
        if matches!(*state, Controls::Running | Controls::Stopping) {
            return Err("The current computer-use step is still ending.");
        }
        *state = Controls::Ready;
        Ok(())
    }

    fn start(&self, command: &mut Command) -> Result<Child, String> {
        let state = Self::state();
        if *state == Controls::Stopping {
            return Err(STOPPED.into());
        }
        command.spawn().map_err(|_| UNAVAILABLE.into())
    }

    fn stopped() -> bool {
        matches!(*Self::state(), Controls::Stopping | Controls::Stopped)
    }
}

impl Drop for ActiveStep {
    fn drop(&mut self) {
        let mut state = Self::state();
        *state = if *state == Controls::Stopping {
            Controls::Stopped
        } else {
            Controls::Ready
        };
    }
}

fn canonical_app(name: &str) -> Option<&'static str> {
    APPROVED_APPS
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(name.trim()))
}

fn worker_action(name: &str) -> Option<&'static str> {
    ACTIONS.iter().copied().find(|action| *action == name)
}

fn valid_window_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_step(
    request: &ComputerUseStepRequest,
) -> Result<(&'static str, &'static str), &'static str> {
    if !request.user_approved {
        return Err("Computer use requires explicit user approval for this step.");
    }
    let app =
        canonical_app(&request.app_name).ok_or("The application is outside the allowlist.")?;
    let action = worker_action(&request.action).ok_or("Unsupported computer-use action.")?;
    if request
        .expected_window
        .as_deref()
        .is_some_and(|token| !valid_window_token(token))
    {
        return Err("The expected window token must be 64 lowercase hexadecimal characters.");
    }
    Ok((app, action))
}

fn local_step(
    request: &ComputerUseStepRequest,
    status: &str,
    message: &str,
) -> ComputerUseStepResult {
    let action = worker_action(&request.action)
        .or_else(|| (request.action == RESUME_CONTROLS).then_some(RESUME_CONTROLS));
    let app = canonical_app(&request.app_name);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut receipt = json!({
        "attemptId": uuid::Uuid::new_v4().to_string(),
        "timestampUnixMs": timestamp.as_millis(),
        "action": action,
        "appName": app,
        "approved": request.user_approved,
        "emergencyStop": request.emergency_stop,
        "status": status,
        "message": message,
    });
    receipt.sort_all_objects();
    let receipt_sha256 = format!("{:x}", Sha256::digest(receipt.to_string().as_bytes()));
    ComputerUseStepResult {
        ok: status == "succeeded",
        action: action.unwrap_or_default().into(),
        app_name: app.unwrap_or_default().into(),
        screenshot_base64: None,
        window_token: None,
        receipt_sha256,
        message: message.into(),
        receipt,
    }
}

struct RequestLine(Vec<u8>);

impl Write for RequestLine {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() >= MAX_REQUEST {
            return Err(io::Error::other(
                "Computer-use request exceeds its size limit.",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn request_line(request: WorkerRequest<'_>) -> Result<Vec<u8>, String> {
    let mut line = RequestLine(Vec::new());
    serde_json::to_writer(&mut line, &request).map_err(|error| error.to_string())?;
    line.0.push(b'\n');
    Ok(line.0)
}

fn worker_command(node: &Path, directory: &Path) -> Command {
    let mut command = Command::new(node);
    command
        .current_dir(directory)
        .env_clear()
        .stderr(Stdio::null());
    for name in [
        "HOME",
        "USERPROFILE",
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    #[cfg(unix)]
    command
        .process_group(0)
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", directory);
    #[cfg(windows)]
    command
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .env("PATH", r"C:\Windows\System32;C:\Windows")
        .env("SystemRoot", r"C:\Windows")
        .env("WINDIR", r"C:\Windows")
        .env("TEMP", directory)
        .env("TMP", directory);
    command
}

fn terminate(child: &mut Child) {
    #[cfg(unix)]
    let _ = Command::new("/bin/kill")
        .env_clear()
        .args(["-KILL", "--", &format!("-{}", child.id())])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(windows)]
    if let Ok(mut killer) = Command::new(r"C:\Windows\System32\taskkill.exe")
        .env_clear()
        .creation_flags(0x08000000)
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        let deadline = Instant::now() + Duration::from_secs(2);
        while matches!(killer.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(PROCESS_POLL);
        }
        let _ = killer.kill();
        let _ = killer.wait();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_for_worker(
    child: &mut Child,
    output: &File,
    step: Option<&ActiveStep>,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let result = loop {
        if step.is_some() && ActiveStep::stopped() {
            break Err(INTERRUPTED.into());
        }
        if Instant::now() >= deadline {
            break Err("The computer-use worker timed out.".into());
        }
        match output.metadata() {
            Ok(metadata) if metadata.len() > MAX_OUTPUT => {
                break Err("The computer-use worker exceeded its output limit.".into())
            }
            Err(_) => break Err(UNAVAILABLE.into()),
            Ok(_) => {}
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("The computer-use worker exited unsuccessfully.".into()),
            Ok(None) => thread::sleep(PROCESS_POLL),
            Err(_) => break Err(UNAVAILABLE.into()),
        }
    };
    terminate(child);
    result
}

fn response_line<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    let malformed = || "The computer-use worker returned an invalid response.".to_string();
    let line = bytes.strip_suffix(b"\n").ok_or_else(malformed)?;
    if line.contains(&b'\n') {
        return Err(malformed());
    }
    serde_json::from_slice(line).map_err(|_| malformed())
}

fn worker_temp_dir() -> io::Result<tempfile::TempDir> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
    }
    #[cfg(not(unix))]
    tempfile::tempdir()
}

fn run_worker<T: DeserializeOwned>(line: &[u8], step: Option<&ActiveStep>) -> Result<T, String> {
    let node = NODE_PATHS
        .iter()
        .map(Path::new)
        .find(|node| node.is_file())
        .ok_or("Computer use requires Node.js in a supported system installation.")?;
    let temp = worker_temp_dir().map_err(|_| UNAVAILABLE)?;
    let script = temp.path().join("computer-use-agent.mjs");
    fs::write(&script, WORKER).map_err(|_| UNAVAILABLE)?;
    let mut input = tempfile::tempfile_in(temp.path()).map_err(|_| UNAVAILABLE)?;
    input.write_all(line).map_err(|_| UNAVAILABLE)?;
    input.seek(SeekFrom::Start(0)).map_err(|_| UNAVAILABLE)?;
    let mut output = tempfile::tempfile_in(temp.path()).map_err(|_| UNAVAILABLE)?;
    let mut command = worker_command(node, temp.path());
    command
        .arg(script)
        .stdin(input)
        .stdout(output.try_clone().map_err(|_| UNAVAILABLE)?);
    let mut child = match step {
        Some(step) => step.start(&mut command)?,
        None => command.spawn().map_err(|_| UNAVAILABLE)?,
    };
    wait_for_worker(&mut child, &output, step, WORKER_TIMEOUT)?;
    output.seek(SeekFrom::Start(0)).map_err(|_| UNAVAILABLE)?;
    let mut bytes = Vec::new();
    output
        .take(MAX_OUTPUT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    if bytes.len() as u64 > MAX_OUTPUT {
        return Err("The computer-use worker exceeded its output limit.".into());
    }
    response_line(&bytes)
}

#[tauri::command]
pub(crate) async fn computer_use_status() -> ComputerUseStatus {
    let probe = tauri::async_runtime::spawn_blocking(|| {
        let line = request_line(WorkerRequest::CheckPermissions)?;
        run_worker::<WorkerStatus>(&line, None)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .filter(|probe| probe.ok);

    ComputerUseStatus {
        enabled_for_approved_apps: probe.as_ref().is_some_and(|probe| probe.available),
        os: match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        },
        requires_user_approval: true,
        emergency_stopped: ActiveStep::stopped(),
        default_approved_apps: APPROVED_APPS,
        screen_recording_ready: probe
            .as_ref()
            .is_some_and(|probe| probe.screen_recording_ready),
        accessibility_ready: probe
            .as_ref()
            .is_some_and(|probe| probe.accessibility_ready),
        backends: probe.map_or_else(Vec::new, |probe| probe.backends),
    }
}

#[tauri::command]
pub(crate) async fn computer_use_resolve_route(
    tool_name: String,
    installed_plugins: Vec<String>,
) -> Result<ComputerUseRoute, String> {
    let line = request_line(WorkerRequest::ResolveFallback {
        tool_name: &tool_name,
        installed_plugins: &installed_plugins,
    })?;
    let route =
        tauri::async_runtime::spawn_blocking(move || run_worker::<WorkerRoute>(&line, None))
            .await
            .map_err(|_| UNAVAILABLE)??;
    route.try_into()
}

#[tauri::command]
pub(crate) async fn computer_use_execute_step(
    request: ComputerUseStepRequest,
) -> ComputerUseStepResult {
    if request.emergency_stop {
        ActiveStep::stop();
        return local_step(&request, "denied", STOP_REQUESTED);
    }
    if request.action == RESUME_CONTROLS {
        if !request.user_approved
            || canonical_app(&request.app_name).is_none()
            || !request.params.is_empty()
        {
            return local_step(
                &request,
                "denied",
                "Resuming requires explicit approval and an allowed application.",
            );
        }
        return match ActiveStep::resume() {
            Ok(()) => local_step(&request, "succeeded", "Computer-use controls resumed."),
            Err(reason) => local_step(&request, "denied", reason),
        };
    }
    let (app, action) = match validate_step(&request) {
        Ok(valid) => valid,
        Err(reason) => return local_step(&request, "denied", reason),
    };
    let line = match request_line(WorkerRequest::ExecuteStep {
        approved: true,
        app_name: app,
        emergency_stop: false,
        action,
        params: &request.params,
        expected_window: request.expected_window.as_deref(),
    }) {
        Ok(line) => line,
        Err(reason) => return local_step(&request, "denied", &reason),
    };
    let step = match ActiveStep::reserve() {
        Ok(step) => step,
        Err(reason) => return local_step(&request, "denied", reason),
    };
    let response =
        tauri::async_runtime::spawn_blocking(move || run_worker::<WorkerStep>(&line, Some(&step)))
            .await;
    match response {
        Ok(Ok(reply)) => reply.into_result(app, action),
        Ok(Err(reason)) if reason == STOPPED => local_step(&request, "denied", &reason),
        Ok(Err(reason)) => local_step(&request, "failed", &reason),
        Err(_) => local_step(&request, "failed", UNAVAILABLE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(approved: bool, app: &str, action: &str) -> ComputerUseStepRequest {
        ComputerUseStepRequest {
            user_approved: approved,
            app_name: app.into(),
            emergency_stop: false,
            action: action.into(),
            params: Map::new(),
            expected_window: None,
        }
    }

    #[test]
    fn approval_allowlist_and_action_are_required() {
        assert!(validate_step(&request(false, "FreeCAD", "wait")).is_err());
        assert!(validate_step(&request(true, "Finder", "wait")).is_err());
        assert!(validate_step(&request(true, "FreeCAD", "shell")).is_err());
        assert_eq!(
            validate_step(&request(true, "  freecad  ", "wait")),
            Ok(("FreeCAD", "wait"))
        );
    }

    #[test]
    fn worker_protocol_bounds_request_and_requires_a_single_reply() {
        let serialised = request_line(WorkerRequest::ResolveFallback {
            tool_name: "matlab",
            installed_plugins: &[],
        })
        .unwrap();
        let row: Value = response_line(&serialised).unwrap();
        assert_eq!(
            row,
            json!({"command":"resolve_fallback","toolName":"matlab","installedPlugins":[]})
        );
        assert!(response_line::<Value>(b"{}\n{}\n").is_err());
        assert!(response_line::<Value>(b"{}").is_err());
        assert!(request_line(WorkerRequest::ResolveFallback {
            tool_name: &"x".repeat(MAX_REQUEST),
            installed_plugins: &[],
        })
        .is_err());
    }

    #[test]
    fn window_token_is_optional_and_forwarded_only_in_worker_format() {
        let bare: ComputerUseStepRequest = serde_json::from_value(json!({
            "user_approved": true,
            "app_name": "FreeCAD",
            "emergency_stop": false,
            "action": "capture",
            "params": {}
        }))
        .unwrap();
        let encode = |request: &ComputerUseStepRequest| {
            let (app, action) = validate_step(request)?;
            request_line(WorkerRequest::ExecuteStep {
                approved: true,
                app_name: app,
                emergency_stop: false,
                action,
                params: &request.params,
                expected_window: request.expected_window.as_deref(),
            })
        };
        let row: Value = response_line(&encode(&bare).unwrap()).unwrap();
        assert!(row.get("expectedWindow").is_none());
        let mut bound = bare;
        let token = "a0".repeat(32);
        bound.expected_window = Some(token.clone());
        let row: Value = response_line(&encode(&bound).unwrap()).unwrap();
        assert_eq!(row["expectedWindow"], token);
        for invalid in [
            "A".repeat(64),
            "a".repeat(63),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            bound.expected_window = Some(invalid);
            assert!(encode(&bound).is_err());
        }

        let reply = json!({
            "ok": true, "windowToken": token, "receiptSha256": "digest",
            "message": "Captured", "receipt": {}
        });
        let encode_reply = |row, action| {
            let worker: WorkerStep = serde_json::from_value(row).unwrap();
            serde_json::to_value(worker.into_result("FreeCAD", action)).unwrap()
        };
        assert_eq!(
            encode_reply(reply.clone(), "capture")["window_token"],
            token
        );
        assert!(encode_reply(reply.clone(), "wait")
            .get("window_token")
            .is_none());
        let mut failed_reply = reply;
        failed_reply["ok"] = json!(false);
        assert!(encode_reply(failed_reply, "capture")
            .get("window_token")
            .is_none());
    }

    #[test]
    fn resolved_route_preserves_optional_worker_identifiers() {
        let route: WorkerRoute = serde_json::from_value(json!({
            "ok": true, "mode": "computer_use", "runtimeKind": "computer_use",
            "targetApp": "FreeCAD", "reason": "Scoped fallback",
            "bundleId": "org.freecadweb.FreeCAD", "processNames": ["FreeCAD.exe"]
        }))
        .unwrap();
        let reply = serde_json::to_value(ComputerUseRoute::try_from(route).unwrap()).unwrap();
        assert_eq!(reply["bundle_id"], "org.freecadweb.FreeCAD");
        assert_eq!(reply["process_names"], json!(["FreeCAD.exe"]));
        assert!(reply.get("plugin_id").is_none());

        let route: WorkerRoute = serde_json::from_value(json!({
            "ok": true, "mode": "plugin", "runtimeKind": "local_process",
            "targetApp": null, "reason": "Installed", "pluginId": "scientific-python"
        }))
        .unwrap();
        let reply = serde_json::to_value(ComputerUseRoute::try_from(route).unwrap()).unwrap();
        assert_eq!(reply["plugin_id"], "scientific-python");
        assert!(reply.get("bundle_id").is_none());
        assert!(reply.get("process_names").is_none());
    }

    #[test]
    fn local_denial_has_a_receipt_and_no_screenshot() {
        let mut stopped = request(false, "MATLAB", "capture");
        stopped.emergency_stop = true;
        let result = local_step(&stopped, "denied", STOPPED);
        assert!(!result.ok);
        assert!(result.screenshot_base64.is_none());
        assert!(result.window_token.is_none());
        assert_eq!(result.receipt["status"], "denied");
        assert_eq!(result.receipt["approved"], false);
        assert_eq!(result.receipt["emergencyStop"], true);
        assert_eq!(
            result.receipt_sha256,
            format!(
                "{:x}",
                Sha256::digest(result.receipt.to_string().as_bytes())
            )
        );
    }

    #[test]
    fn emergency_stop_blocks_pending_and_late_steps_until_resumed() {
        ActiveStep::stop();
        assert!(ActiveStep::stopped());
        assert!(ActiveStep::reserve().is_err());
        assert!(ActiveStep::resume().is_ok());
        let reservation = ActiveStep::reserve().unwrap();
        assert!(ActiveStep::reserve().is_err());
        ActiveStep::stop();
        assert!(ActiveStep::resume().is_err());
        let mut command = Command::new("must-not-spawn");
        assert_eq!(reservation.start(&mut command).unwrap_err(), STOPPED);
        drop(reservation);
        assert!(ActiveStep::reserve().is_err());
        assert!(ActiveStep::resume().is_ok());
        assert!(!ActiveStep::stopped());
        assert!(ActiveStep::reserve().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn worker_temp_directory_is_private_at_creation() {
        use std::os::unix::fs::PermissionsExt;

        let directory = worker_temp_dir().unwrap();
        let permissions = fs::metadata(directory.path()).unwrap().permissions();
        assert_eq!(permissions.mode() & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn worker_timeout_stops_its_subprocesses() {
        let mut output = tempfile::tempfile().unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", "(sleep 1; echo late-action) & printf ready; wait"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .process_group(0)
            .stdout(output.try_clone().unwrap())
            .spawn()
            .unwrap();
        let ready_deadline = Instant::now() + Duration::from_secs(2);
        while output.metadata().unwrap().len() == 0 && Instant::now() < ready_deadline {
            thread::sleep(PROCESS_POLL);
        }
        let ready = output.metadata().unwrap().len() > 0;
        let result = wait_for_worker(&mut child, &output, None, Duration::ZERO);
        assert!(ready);
        assert!(result.unwrap_err().contains("timed out"));
        thread::sleep(Duration::from_millis(1100));
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut received = String::new();
        output.read_to_string(&mut received).unwrap();
        assert_eq!(received, "ready");
    }
}
