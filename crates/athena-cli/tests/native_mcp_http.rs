use athena_storage::DesktopStore;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[derive(Default)]
struct ServerState {
    observed: Mutex<Vec<String>>,
    changed_schema: AtomicBool,
    stall: AtomicBool,
    redirect: AtomicBool,
    oversized: AtomicBool,
}

struct Fixture {
    origin: String,
    state: Arc<ServerState>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn spawn() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(ServerState::default());
        let stop = Arc::new(AtomicBool::new(false));
        let worker = thread::spawn({
            let state = Arc::clone(&state);
            let stop = Arc::clone(&stop);
            move || {
                let mut stalled_call = None;
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((socket, _)) => exchange(socket, &state, &mut stalled_call),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(error) => panic!("{error}"),
                    }
                }
            }
        });
        Self {
            origin,
            state,
            stop,
            worker: Some(worker),
        }
    }

    fn endpoint(&self) -> String {
        format!("{}/mcp", self.origin)
    }

    fn observed(&self) -> Vec<String> {
        self.state.observed.lock().unwrap().clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let worker = self.worker.take().unwrap().join();
        assert!(worker.is_ok() || thread::panicking(), "MCP fixture failed");
    }
}

fn exchange(
    mut socket: TcpStream,
    server: &ServerState,
    stalled_call: &mut Option<(Value, TcpStream)>,
) {
    // Accepted sockets can inherit the listener's nonblocking mode on BSD.
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut read = BufReader::new(&socket);
    let mut first = String::new();
    read.read_line(&mut first).unwrap();
    if first.is_empty() {
        return;
    }
    let mut headers = std::collections::BTreeMap::new();
    loop {
        let mut line = String::new();
        read.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut bytes = vec![0; length];
    read.read_exact(&mut bytes).unwrap();
    assert!(!headers.contains_key("authorization"));
    assert!(!headers.contains_key("origin"));
    assert_eq!(headers["mcp-protocol-version"], "2025-06-18");
    if first.starts_with("DELETE /mcp ") {
        assert_eq!(headers["mcp-session-id"], "fixture-session");
        server.observed.lock().unwrap().push("DELETE".into());
        return respond(&mut socket, "204 No Content", "", "");
    }
    assert!(
        first.starts_with("POST /mcp "),
        "unexpected redirect followed"
    );
    assert_eq!(headers["accept"], "application/json, text/event-stream");
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["jsonrpc"], "2.0");
    let id = body["id"].clone();
    let method = body["method"].as_str().unwrap();
    server.observed.lock().unwrap().push(method.into());
    if method != "initialize" {
        assert_eq!(headers["mcp-session-id"], "fixture-session");
    }
    let result = match method {
        "initialize" => {
            assert_eq!(body["params"]["protocolVersion"], "2025-06-18");
            assert_eq!(body["params"]["capabilities"], json!({}));
            assert!(!headers.contains_key("mcp-session-id"));
            if server.redirect.load(Ordering::Acquire) {
                return respond(&mut socket, "302 Found", "Location: /redirected\r\n", "");
            }
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"Fixture","version":"1"}})
        }
        "notifications/initialized" | "notifications/cancelled" => {
            assert!(id.is_null());
            if method == "notifications/cancelled" {
                let (request_id, _socket) = stalled_call.take().expect("no stalled tool call");
                assert_eq!(request_id, 4);
                assert_eq!(body["params"]["requestId"], request_id);
            }
            return respond(&mut socket, "202 Accepted", "", "");
        }
        "tools/list" => {
            if body["params"]["cursor"].is_null() {
                json!({"tools":[{"name":"unapproved","inputSchema":{"type":"object"}}],"nextCursor":"next"})
            } else {
                assert_eq!(body["params"]["cursor"], "next");
                let minimum = if server.changed_schema.load(Ordering::Acquire) {
                    1
                } else {
                    0
                };
                json!({"tools":[{"name":"double","inputSchema":{"type":"object","required":["value"],"additionalProperties":false,
                    "properties":{"value":{"type":"number","minimum":minimum}}},
                    "outputSchema":{"type":"object","required":["doubled"],"properties":{"doubled":{"type":"number"}}}}]})
            }
        }
        "tools/call" => {
            assert_eq!(body["params"]["name"], "double");
            assert_eq!(body["params"]["arguments"], json!({"value":7}));
            if server.stall.load(Ordering::Acquire) {
                // Keep the call pending while the listener receives cancellation and DELETE.
                assert!(stalled_call.replace((id, socket)).is_none());
                return;
            }
            if server.oversized.load(Ordering::Acquire) {
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 524289\r\nConnection: close\r\n\r\n").unwrap();
                return;
            }
            let rpc = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"14"}],"structuredContent":{"doubled":14}}});
            let event = format!(": fixture keepalive\r\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\r\n\r\ndata: {rpc}\r\n\r\n");
            return respond(
                &mut socket,
                "200 OK",
                "Content-Type: text/event-stream\r\n",
                &event,
            );
        }
        _ => panic!("unknown fixture method: {method}"),
    };
    let message = json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
    let extra = if method == "initialize" {
        "Content-Type: application/json\r\nMcp-Session-Id: fixture-session\r\n"
    } else {
        "Content-Type: application/json\r\n"
    };
    respond(&mut socket, "200 OK", extra, &message);
}

fn respond(socket: &mut TcpStream, status: &str, headers: &str, body: &str) {
    write!(
        socket,
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn cli(db: &Path, project: &str, command: &str, flags: &[&str], stdin: &str) -> Output {
    let mut process = Command::new(env!("CARGO_BIN_EXE_athena-native"))
        .args(["tool", "mcp", command, "--db"])
        .arg(db)
        .args(["--project", project])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    process.wait_with_output().unwrap()
}

fn output(value: Output) -> Value {
    assert!(
        value.status.success(),
        "{}",
        String::from_utf8_lossy(&value.stderr)
    );
    serde_json::from_slice(&value.stdout).unwrap()
}

fn failed(value: Output, code: &str) -> Value {
    assert!(!value.status.success(), "{:?}", value.stdout);
    let error: Value = serde_json::from_slice(&value.stderr).unwrap();
    assert_eq!(error["code"], code);
    error
}

#[test]
fn mcp_cli_pins_tools_and_audits_real_sessions() {
    let fixture = Fixture::spawn();
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/mcp.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("study", "Study").unwrap();
    store.create_project("other", "Other").unwrap();
    let endpoint = fixture.endpoint();
    let registry = ["--id", "fixture", "--url", &endpoint, "--tool", "double"];
    failed(
        cli(&db, "study", "register", &registry, ""),
        "mcp_approval_required",
    );
    assert!(fixture.observed().is_empty());

    let register = |extra: &[&str]| {
        let flags = [registry.as_slice(), &["--approve"], extra].concat();
        cli(&db, "study", "register", &flags, "")
    };
    failed(
        register(&[
            "--token-origin",
            &fixture.origin,
            "--token-env",
            "MISSING_MCP_TOKEN",
        ]),
        "mcp_credential_origin",
    );
    fixture.state.redirect.store(true, Ordering::Release);
    failed(register(&[]), "mcp_http_error");
    fixture.state.redirect.store(false, Ordering::Release);
    assert_eq!(fixture.observed(), ["initialize"]);
    let registered = output(register(&[]));
    assert_eq!(registered["sessionTermination"], "terminated");
    let pin = registered["registration"]["sha256"].as_str().unwrap();
    assert_eq!(pin.len(), 64);
    assert_eq!(
        registered["registration"]["pin"]["transport"],
        "streamable-http"
    );
    assert_eq!(
        registered["registration"]["pin"]["tools"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        registered["registration"]["pin"]["tools"]["double"]["schemaSha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(
        output(cli(&db, "other", "list", &[], ""))["registrations"],
        json!([])
    );
    assert_eq!(
        output(cli(&db, "study", "list", &[], ""))["registrations"][0],
        registered["registration"]
    );

    let invoke = |project, name, digest, args, extra: &[&str]| {
        let flags = [
            &[
                "--id",
                "fixture",
                "--pin",
                digest,
                "--tool",
                name,
                "--approve",
            ][..],
            extra,
        ]
        .concat();
        cli(&db, project, "call", &flags, args)
    };
    failed(
        invoke("other", "double", pin, r#"{"value":7}"#, &[]),
        "mcp_registration_not_found",
    );
    failed(
        invoke("study", "unapproved", pin, "{}", &[]),
        "mcp_tool_selection",
    );
    failed(
        invoke("study", "double", pin, r#"{"value":-7}"#, &[]),
        "mcp_invalid_arguments",
    );
    assert!(!fixture.observed().contains(&"tools/call".into()));

    failed(
        cli(
            &db,
            "study",
            "call",
            &["--id", "fixture", "--pin", pin, "--tool", "double"],
            r#"{"value":7}"#,
        ),
        "mcp_approval_required",
    );
    let completed = output(invoke("study", "double", pin, r#"{"value":7}"#, &[]));
    assert_eq!(completed["outcome"]["sessionTermination"], "terminated");
    assert_eq!(
        completed["outcome"]["result"]["structuredContent"]["doubled"],
        14
    );
    assert_eq!(completed["audit"]["status"], "completed");
    assert_eq!(
        completed["audit"]["argumentsSha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    let call = completed["audit"]["id"].as_str().unwrap();
    let audit = output(cli(&db, "study", "audit", &["--call", call], ""));
    assert_eq!(audit["outcome"], completed["outcome"]);
    assert_eq!(audit["audit"]["receipt"], completed["receipt"]);
    failed(
        cli(&db, "other", "audit", &["--call", call], ""),
        "mcp_audit_not_found",
    );

    fixture.state.changed_schema.store(true, Ordering::Release);
    failed(
        invoke("study", "double", pin, r#"{"value":7}"#, &[]),
        "mcp_pin_changed",
    );
    failed(register(&[]), "mcp_registration_changed");
    let replacement = output(register(&["--replace-pin", pin]));
    let new_pin = replacement["registration"]["sha256"].as_str().unwrap();
    assert_ne!(new_pin, pin);
    failed(
        invoke("study", "double", pin, r#"{"value":7}"#, &[]),
        "mcp_registration_changed",
    );
    assert_eq!(
        fixture
            .observed()
            .iter()
            .filter(|method| *method == "tools/call")
            .count(),
        1
    );

    fixture.state.oversized.store(true, Ordering::Release);
    failed(
        invoke("study", "double", new_pin, r#"{"value":7}"#, &[]),
        "mcp_response_limit",
    );
    assert_eq!(
        store
            .publications_page("study", None)
            .unwrap()
            .editions
            .len(),
        2
    );
}

#[test]
fn mcp_cli_notifies_and_audits_a_timed_out_tool_call() {
    let fixture = Fixture::spawn();
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/mcp.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("study", "Study").unwrap();
    let registered = output(cli(
        &db,
        "study",
        "register",
        &[
            "--id",
            "fixture",
            "--url",
            &fixture.endpoint(),
            "--tool",
            "double",
            "--approve",
        ],
        "",
    ));
    let pin = registered["registration"]["sha256"].as_str().unwrap();

    let before_call = fixture.observed().len();
    fixture.state.stall.store(true, Ordering::Release);
    let result = cli(
        &db,
        "study",
        "call",
        &[
            "--id",
            "fixture",
            "--pin",
            pin,
            "--tool",
            "double",
            "--approve",
            "--timeout-ms",
            "3000",
        ],
        r#"{"value":7}"#,
    );
    assert_eq!(
        fixture.observed()[before_call..],
        [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/list",
            "tools/call",
            "notifications/cancelled",
            "DELETE",
        ],
        "timeout command stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let timed_out = failed(result, "mcp_timeout");
    let call = timed_out["message"]
        .as_str()
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap()
        .trim_end_matches('.');
    let audit = output(cli(&db, "study", "audit", &["--call", call], ""));
    assert_eq!(audit["audit"]["status"], "outcome_unknown");
    assert_eq!(audit["outcome"]["errorCode"], "mcp_timeout");
    assert_eq!(audit["outcome"]["sessionTermination"], "terminated");
    assert_eq!(
        store
            .publications_page("study", None)
            .unwrap()
            .editions
            .len(),
        1
    );
}

#[test]
fn nonloopback_cleartext_credentials_and_url_parameters_are_rejected_offline() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/mcp.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("study", "Study").unwrap();
    for endpoint in [
        "http://example.invalid/mcp",
        "https://example.invalid/mcp?q=1",
        "https://user@example.invalid/mcp",
        "https://example.invalid/mcp#fragment",
    ] {
        failed(
            cli(
                &db,
                "study",
                "register",
                &[
                    "--id",
                    "fixture",
                    "--url",
                    endpoint,
                    "--tool",
                    "double",
                    "--approve",
                ],
                "",
            ),
            "mcp_invalid_endpoint",
        );
    }
}
