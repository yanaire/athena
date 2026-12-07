#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashMap,
    env,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc, Arc, LazyLock, Mutex},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter as _, EventTarget, Manager as _, Webview};
use uuid::Uuid;

const BRIDGE: &str = include_str!("../../../scripts/pty-terminal-bridge.py");
const OUTPUT: &str = "athena:pty-output";
const EXIT: &str = "athena:pty-exit";
const START_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SESSIONS: usize = 16;
const MAX_INPUT_BYTES: usize = 64 * 1024;

static SESSIONS: LazyLock<Arc<PtySessionRegistry>> =
    LazyLock::new(|| Arc::new(PtySessionRegistry::default()));

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtySpawnInfo {
    session_id: String,
    cwd: String,
    shell: String,
}

#[derive(Debug)]
enum PtyEvent {
    Output(String),
    Exit(i32),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Request {
    Write { data: String },
    Resize { cols: u16, rows: u16 },
    Close,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Response {
    Ready { cwd: String, shell: String },
    Output { data: String },
    Error { message: String },
    Exit { code: i32 },
}

#[derive(Default)]
struct PtySessionRegistry {
    // A closing session retains its slot until the bridge has been reaped.
    ports: Mutex<HashMap<String, Option<mpsc::SyncSender<Request>>>>,
}

impl PtySessionRegistry {
    fn spawn(
        self: &Arc<Self>,
        command: Command,
        emit: impl Fn(&str, PtyEvent) + Send + 'static,
    ) -> Result<PtySpawnInfo, String> {
        let session_id = Uuid::new_v4().to_string();
        let (send, input) = mpsc::sync_channel(32);
        let (started, startup) = mpsc::sync_channel(1);
        {
            let mut ports = self.ports.lock().unwrap();
            if ports.len() >= MAX_SESSIONS {
                return Err("Too many open terminal sessions.".into());
            }
            ports.insert(session_id.clone(), Some(send));
        }

        let sessions = Arc::clone(self);
        let id = session_id.clone();
        if let Err(error) = thread::Builder::new()
            .name("athena-pty".into())
            .spawn(move || {
                let mut ready = false;
                let result = run_bridge(command, input, |response| match response {
                    Response::Ready { cwd, shell } if !ready => {
                        ready = started
                            .send(Ok(PtySpawnInfo {
                                session_id: id.clone(),
                                cwd,
                                shell,
                            }))
                            .is_ok();
                    }
                    Response::Output { data } if ready => emit(&id, PtyEvent::Output(data)),
                    Response::Error { message } if ready => {
                        emit(&id, PtyEvent::Output(format!("\r\n{message}\r\n")));
                    }
                    Response::Error { message } => {
                        let _ = started.try_send(Err(message));
                    }
                    _ => {}
                });

                sessions.ports.lock().unwrap().remove(&id);
                if ready {
                    emit(&id, PtyEvent::Exit(result.unwrap_or(1)));
                } else {
                    let error = result
                        .err()
                        .unwrap_or_else(|| "The terminal shell could not start.".into());
                    let _ = started.try_send(Err(error));
                }
            })
        {
            self.ports.lock().unwrap().remove(&session_id);
            return Err(format!("Could not start the terminal worker: {error}"));
        }

        startup.recv_timeout(START_TIMEOUT).unwrap_or_else(|_| {
            self.close(&session_id);
            Err("Timed out starting the terminal shell.".into())
        })
    }

    fn send(&self, session_id: &str, request: Request) -> Result<(), String> {
        let ports = self.ports.lock().unwrap();
        ports
            .get(session_id)
            .and_then(Option::as_ref)
            .ok_or("Terminal session is closed.")?
            .try_send(request)
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => "Terminal input queue is full.".into(),
                mpsc::TrySendError::Disconnected(_) => "Terminal session is closed.".into(),
            })
    }

    fn close(&self, session_id: &str) {
        if let Some(port) = self
            .ports
            .lock()
            .unwrap()
            .get_mut(session_id)
            .and_then(Option::take)
        {
            // Dropping the last sender closes the bridge pipe even if the queue is full.
            let _ = port.try_send(Request::Close);
        }
    }
}

fn run_bridge(
    mut command: Command,
    input: mpsc::Receiver<Request>,
    mut receive: impl FnMut(Response),
) -> Result<i32, String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not run the terminal bridge with Python 3: {error}"))?;
    let mut stdin = child.stdin.take().expect("piped terminal input");
    let stdout = child.stdout.take().expect("piped terminal output");
    let writer = thread::Builder::new()
        .name("athena-pty-input".into())
        .spawn(move || -> io::Result<()> {
            for request in input {
                serde_json::to_writer(&mut stdin, &request)?;
                stdin.write_all(b"\n")?;
                if matches!(request, Request::Close) {
                    break;
                }
            }
            Ok(())
        });

    let mut code = None;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Ok(response) = serde_json::from_str(&line) else {
            continue;
        };
        if let Response::Exit { code: status } = response {
            code = Some(status);
        } else {
            receive(response);
        }
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    writer.map_err(|error| format!("Could not start terminal input: {error}"))?;
    Ok(code.or_else(|| status.code()).unwrap_or(1))
}

fn bridge_command(cwd: &Path, cols: u16, rows: u16) -> Result<Command, String> {
    if !cfg!(unix) {
        return Err("The terminal requires macOS or Linux and Python 3.".into());
    }
    validate_size(cols, rows)?;
    let search_path = env::var_os("PATH").unwrap_or_default();
    let fallback = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];
    let python = env::split_paths(&search_path)
        .chain(fallback.map(PathBuf::from))
        .filter(|path| path.is_absolute())
        .map(|path| path.join("python3"))
        .find(|path| path.is_file())
        .ok_or("Install Python 3 to open a terminal.")?;

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/pty-terminal-bridge.py");
    let mut command = Command::new(python);
    command.arg("-I").arg("-u");
    if cfg!(debug_assertions) && script.is_file() {
        command.arg(script);
    } else {
        command.arg("-c").arg(BRIDGE);
    }
    command
        .arg("--cwd")
        .arg(cwd)
        .args(["--cols", &cols.to_string(), "--rows", &rows.to_string()])
        .env_clear();
    for (name, value) in env::vars_os() {
        if name.to_str().is_some_and(|name| {
            matches!(
                name,
                "PATH" | "HOME" | "USER" | "LOGNAME" | "SHELL" | "TMPDIR" | "LANG"
            ) || name.starts_with("LC_")
                || name.starts_with("XDG_")
        }) {
            command.env(name, value);
        }
    }
    Ok(command)
}

fn validate_size(cols: u16, rows: u16) -> Result<(), String> {
    if cols == 0 || rows == 0 {
        return Err("Terminal dimensions must be positive.".into());
    }
    Ok(())
}

fn terminal_cwd(app: &AppHandle, cwd: Option<String>) -> Result<PathBuf, String> {
    let path = if let Some(cwd) = cwd {
        if cwd.is_empty() {
            return Err("Choose a valid terminal directory.".into());
        }
        PathBuf::from(cwd)
    } else {
        let host = super::host(app).map_err(|error| error.to_string())?;
        let selection = host.store.selection().map_err(|error| error.to_string())?;
        if let Some(project) = selection.selected_project_id {
            host.store
                .v040_project_dir(&project, "terminal")
                .map_err(|error| error.to_string())?
        } else if let Ok(home) = app.path().home_dir() {
            home
        } else {
            env::current_dir().map_err(|error| error.to_string())?
        }
    };
    let path = path
        .canonicalize()
        .map_err(|error| format!("Could not open the terminal directory: {error}"))?;
    if !path.is_dir() {
        return Err("The terminal start path must be a directory.".into());
    }
    Ok(path)
}

fn require_workspace(webview: &Webview) -> Result<(), String> {
    if webview.label() == super::WINDOW
        && webview
            .url()
            .is_ok_and(|url| crate::is_local_app_asset(&url) && url.path() == "/native.html")
    {
        return Ok(());
    }
    Err("Terminal commands require the local Athena workspace.".into())
}

pub(crate) fn shutdown() {
    for port in SESSIONS.ports.lock().unwrap().values_mut() {
        port.take();
    }
}

#[tauri::command]
pub(crate) async fn pty_spawn(
    app: AppHandle,
    webview: Webview,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<PtySpawnInfo, String> {
    require_workspace(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = terminal_cwd(&app, cwd)?;
        let command = bridge_command(&cwd, cols, rows)?;
        SESSIONS.spawn(command, move |session_id, event| {
            let target = EventTarget::webview_window(super::WINDOW);
            match event {
                PtyEvent::Output(data) => {
                    let _ = app.emit_to(
                        target,
                        OUTPUT,
                        json!({ "sessionId": session_id, "data": data }),
                    );
                }
                PtyEvent::Exit(code) => {
                    let _ = app.emit_to(
                        target,
                        EXIT,
                        json!({ "sessionId": session_id, "code": code }),
                    );
                }
            }
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn pty_write(webview: Webview, session_id: String, data: String) -> Result<(), String> {
    require_workspace(&webview)?;
    if data.len() > MAX_INPUT_BYTES {
        return Err("Terminal input exceeds 64 KiB.".into());
    }
    SESSIONS.send(&session_id, Request::Write { data })
}

#[tauri::command]
pub(crate) fn pty_resize(
    webview: Webview,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    require_workspace(&webview)?;
    validate_size(cols, rows)?;
    SESSIONS.send(&session_id, Request::Resize { cols, rows })
}

#[tauri::command]
pub(crate) fn pty_kill(webview: Webview, session_id: String) -> Result<(), String> {
    require_workspace(&webview)?;
    SESSIONS.close(&session_id);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    struct Terminal {
        sessions: Arc<PtySessionRegistry>,
        info: PtySpawnInfo,
        output: mpsc::Receiver<PtyEvent>,
    }

    impl Terminal {
        fn start() -> Self {
            let cwd = env::temp_dir().canonicalize().unwrap();
            let mut command = bridge_command(&cwd, 80, 24).unwrap();
            command.env("SHELL", "/bin/sh");
            let sessions = Arc::new(PtySessionRegistry::default());
            let (send, output) = mpsc::channel();
            let info = sessions
                .spawn(command, move |_, event| {
                    let _ = send.send(event);
                })
                .unwrap();
            assert_eq!(Path::new(&info.cwd), cwd);
            assert_eq!(info.shell, "/bin/sh");
            Self {
                sessions,
                info,
                output,
            }
        }

        fn send(&self, request: Request) {
            self.sessions.send(&self.info.session_id, request).unwrap();
        }

        fn expect_output(&self, expected: &str) {
            let deadline = Instant::now() + START_TIMEOUT;
            let mut output = String::new();
            while !output.contains(expected) {
                match self
                    .output
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                {
                    Ok(PtyEvent::Output(data)) => output.push_str(&data),
                    other => panic!("Expected {expected:?} in {output:?}, next event {other:?}"),
                }
            }
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            self.sessions.close(&self.info.session_id);
        }
    }

    #[test]
    fn writes_to_the_real_shell_and_reads_its_output() {
        let terminal = Terminal::start();
        terminal.send(Request::Write {
            data: "test -t 0 && test -t 1 && printf 'HELLO_%s\\n' PTY\n".into(),
        });
        terminal.expect_output("HELLO_PTY");
    }

    #[test]
    fn resizes_the_real_pty() {
        let terminal = Terminal::start();
        terminal.send(Request::Resize {
            cols: 114,
            rows: 37,
        });
        terminal.send(Request::Write {
            data: "stty size\n".into(),
        });
        terminal.expect_output("37 114");
    }

    #[test]
    fn closing_reaps_the_bridge_and_releases_the_session() {
        let terminal = Terminal::start();
        terminal.sessions.close(&terminal.info.session_id);
        let deadline = Instant::now() + START_TIMEOUT;
        while !matches!(
            terminal
                .output
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap(),
            PtyEvent::Exit(code) if (0..=255).contains(&code)
        ) {}
        assert!(terminal.sessions.ports.lock().unwrap().is_empty());
    }
}
