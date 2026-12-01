use super::*;
use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Instant,
};

const DEADLINE: Duration = Duration::from_secs(3);
const URI: &str = "test://fixture/resource";

enum Reply {
    Json(Value),
    Sse(Value),
    Accepted,
    Deleted,
    Pending,
    Oversized,
    Redirect(String),
}

type Step = (&'static str, Option<Value>, Reply);

fn json_step(method: &'static str, params: Value, value: Value) -> Step {
    (method, Some(params), Reply::Json(value))
}

fn session(actions: impl IntoIterator<Item = Step>) -> Vec<Step> {
    let initialized = json!({"protocolVersion":PROTOCOL,"capabilities":{"tools":{},"resources":{},"prompts":{}},
        "serverInfo":{"name":"Offline fixture","version":"1"}});
    let mut steps = vec![
        ("initialize", None, Reply::Json(initialized)),
        ("notifications/initialized", None, Reply::Accepted),
    ];
    steps.extend(actions);
    steps.push(("DELETE", None, Reply::Deleted));
    steps
}

fn start(steps: Vec<Step>) -> (HttpMcpConfig, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = HttpMcpConfig {
        endpoint: format!("http://{}/mcp", listener.local_addr().unwrap()),
        tool_names: Vec::new(),
        bearer_origin: None,
    };
    let complete = thread::spawn(move || {
        let mut pending = Vec::new();
        for (method, params, reply) in steps {
            let deadline = Instant::now() + DEADLINE * 2;
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("fixture did not receive {method}: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(DEADLINE)).unwrap();
            socket.set_write_timeout(Some(DEADLINE)).unwrap();
            let rpc = receive(&socket, method, params);
            if matches!(reply, Reply::Pending) {
                pending.push(socket);
            } else {
                send(&mut socket, method, &rpc["id"], reply);
            }
        }
    });
    (config, complete)
}

fn receive(socket: &TcpStream, method: &str, expected_params: Option<Value>) -> Value {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let verb = if method == "DELETE" { "DELETE" } else { "POST" };
    assert_eq!(line, format!("{verb} /mcp HTTP/1.1\r\n"));
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    assert_eq!(headers["mcp-protocol-version"], PROTOCOL);
    assert_eq!(headers["accept"], "application/json, text/event-stream");
    assert!(!headers.contains_key("authorization"));
    assert!(!headers.contains_key("origin"));
    assert_eq!(
        headers.get("mcp-session-id").map(String::as_str),
        (method != "initialize").then_some("offline-fixture")
    );
    if method == "DELETE" {
        return Value::Null;
    }
    let mut body = vec![0; headers["content-length"].parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    let rpc: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(rpc["jsonrpc"], "2.0");
    assert_eq!(rpc["method"], method);
    if let Some(params) = expected_params {
        assert_eq!(rpc["params"], params);
    }
    rpc
}

fn send(socket: &mut TcpStream, method: &str, id: &Value, reply: Reply) {
    let (status, headers, body) = match reply {
        Reply::Json(result) => {
            let headers = if method == "initialize" {
                "Content-Type: application/json\r\nMcp-Session-Id: offline-fixture\r\n"
            } else {
                "Content-Type: application/json\r\n"
            };
            (
                "200 OK",
                headers.to_owned(),
                json!({"jsonrpc":"2.0","id":id,"result":result}).to_string(),
            )
        }
        Reply::Sse(result) => {
            let fragments = [
                "\u{feff}id: priming\r\ndata:\r\n\r".to_owned(),
                "\n: keepalive\rdata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\r\rda".to_owned(),
                format!("ta: {{\"jsonrpc\":\"2.0\",\r\ndata: \"id\":{id},\"result\":{result}}}\r\n\r\n"),
            ];
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").unwrap();
            for part in fragments {
                write!(socket, "{:x}\r\n{part}\r\n", part.len()).unwrap();
            }
            let _ = socket.write_all(b"0\r\n\r\n");
            return;
        }
        Reply::Accepted => ("202 Accepted", String::new(), String::new()),
        Reply::Deleted => ("204 No Content", String::new(), String::new()),
        Reply::Redirect(location) => (
            "302 Found",
            format!("Location: {location}\r\n"),
            String::new(),
        ),
        Reply::Oversized => {
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", RESPONSE_LIMIT + 1).unwrap();
            return;
        }
        Reply::Pending => unreachable!(),
    };
    write!(
        socket,
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn assert_ok<T>(outcome: HttpMcpOutcome<T>) -> T {
    assert_eq!(outcome.termination, "terminated");
    outcome.result.unwrap()
}

#[tokio::test]
async fn lists_and_reads_resources_and_prompts_over_json_and_streamed_events() {
    let resource = json!({"uri":URI,"name":"fixture","mimeType":"text/plain"});
    let prompts =
        json!({"prompts":[{"name":"summarize","arguments":[{"name":"topic","required":true}]}]});
    let prompt = json!({"messages":[{"role":"user","content":{"type":"text","text":"Summarize fixture data."}}]});
    let content = json!({"contents":[{"uri":URI,"text":"fixture data"}]});
    let mut steps = session([]);
    steps.extend(session([
        json_step(
            "resources/list",
            json!({}),
            json!({"resources":[],"nextCursor":"second"}),
        ),
        json_step(
            "resources/list",
            json!({"cursor":"second"}),
            json!({"resources":[resource]}),
        ),
    ]));
    steps.extend(session([(
        "resources/read",
        Some(json!({"uri":URI})),
        Reply::Sse(content.clone()),
    )]));
    steps.extend(session([json_step(
        "prompts/list",
        json!({}),
        prompts.clone(),
    )]));
    let args = json!({"topic":"fixture data"});
    steps.extend(session([(
        "prompts/get",
        Some(json!({"name":"summarize","arguments":args})),
        Reply::Sse(prompt.clone()),
    )]));

    let (config, complete) = start(steps);
    let cancel = CancellationToken::new();
    let pin = assert_ok(discover(config, None, DEADLINE, &cancel).await);
    assert_eq!(
        assert_ok(list_resources(&pin, None, DEADLINE, &cancel).await),
        json!({"resources":[resource]})
    );
    assert_eq!(
        assert_ok(read_resource(&pin, URI, None, DEADLINE, &cancel).await),
        content
    );
    assert_eq!(
        assert_ok(list_prompts(&pin, None, DEADLINE, &cancel).await),
        prompts
    );
    assert_eq!(
        assert_ok(get_prompt(&pin, "summarize", &args, None, DEADLINE, &cancel).await),
        prompt
    );
    complete.join().unwrap();
}

#[tokio::test]
async fn rejects_list_cycles_uri_substitution_control_and_response_limits_and_cleans_up_timeout() {
    let mut steps = session([]);
    let page = json!({"resources":[],"nextCursor":"repeated"});
    steps.extend(session([
        json_step("resources/list", json!({}), page.clone()),
        json_step("resources/list", json!({"cursor":"repeated"}), page),
    ]));
    steps.extend(session([json_step(
        "resources/read",
        json!({"uri":URI}),
        json!({"contents":[{"uri":"test://other/resource","text":"unexpected"}]}),
    )]));
    steps.extend(session([(
        "prompts/list",
        Some(json!({})),
        Reply::Oversized,
    )]));
    steps.extend(session([
        ("resources/read", Some(json!({"uri":URI})), Reply::Pending),
        ("notifications/cancelled", None, Reply::Accepted),
    ]));
    let (config, complete) = start(steps);
    let cancel = CancellationToken::new();
    let pin = assert_ok(discover(config, None, DEADLINE, &cancel).await);
    for uri in [
        "test://fixture/\nuri".to_owned(),
        "test://fixture/%00uri".to_owned(),
        "test://fixture/".to_owned() + &"a".repeat(2048),
    ] {
        let outcome = read_resource(&pin, &uri, None, DEADLINE, &cancel).await;
        assert_eq!(outcome.result.unwrap_err().code, "mcp_invalid_input");
    }
    for (outcome, code) in [
        (
            list_resources(&pin, None, DEADLINE, &cancel).await,
            "mcp_protocol",
        ),
        (
            read_resource(&pin, URI, None, DEADLINE, &cancel).await,
            "mcp_protocol",
        ),
        (
            list_prompts(&pin, None, DEADLINE, &cancel).await,
            "mcp_response_limit",
        ),
        (
            read_resource(&pin, URI, None, Duration::from_millis(300), &cancel).await,
            "mcp_timeout",
        ),
    ] {
        assert_eq!(outcome.result.unwrap_err().code, code);
        assert_eq!(outcome.termination, "terminated");
    }
    complete.join().unwrap();
}

#[tokio::test]
async fn changed_endpoint_identity_is_rejected_before_content_dispatch() {
    let mut steps = session([]);
    steps.extend([
        (
            "initialize",
            None,
            Reply::Json(
                json!({"protocolVersion":PROTOCOL,"capabilities":{"resources":{}},
            "serverInfo":{"name":"Replacement fixture","version":"1"}}),
            ),
        ),
        ("DELETE", None, Reply::Deleted),
    ]);
    let (config, complete) = start(steps);
    let cancel = CancellationToken::new();
    let pin = assert_ok(discover(config, None, DEADLINE, &cancel).await);
    let outcome = list_resources(&pin, None, DEADLINE, &cancel).await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_schema_changed");
    assert_eq!(outcome.termination, "terminated");
    complete.join().unwrap();
}

#[tokio::test]
async fn rejects_origin_mismatch_and_never_follows_cross_origin_redirects() {
    let insecure_target = TcpListener::bind("127.0.0.1:0").unwrap();
    insecure_target.set_nonblocking(true).unwrap();
    let (mut config, complete) = start(vec![(
        "initialize",
        None,
        Reply::Redirect(format!(
            "http://{}/redirected",
            insecure_target.local_addr().unwrap()
        )),
    )]);
    let cancel = CancellationToken::new();
    config.bearer_origin = Some("https://fixture.invalid".into());
    let token = "synthetic-credential-only";
    let outcome = discover(config.clone(), Some(token), DEADLINE, &cancel).await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_credential_origin");
    assert_eq!(outcome.termination, "not_started");

    for host in ["localhost.", "[::ffff:127.0.0.1]"] {
        let origin = format!("https://{host}");
        let loopback = HttpMcpConfig {
            endpoint: format!("{origin}/mcp"),
            bearer_origin: Some(origin),
            tool_names: Vec::new(),
        };
        assert_eq!(
            Session::new(loopback, Some(token)).err().unwrap().code,
            "mcp_credential_origin"
        );
    }

    let authenticated = HttpMcpConfig {
        endpoint: "https://fixture.invalid:8443/mcp".into(),
        ..config.clone()
    };
    assert_eq!(
        Session::new(authenticated.clone(), Some(token))
            .err()
            .unwrap()
            .code,
        "mcp_credential_origin"
    );
    let authenticated = HttpMcpConfig {
        bearer_origin: Some("https://fixture.invalid:8443".into()),
        ..authenticated
    };
    let session = Session::new(authenticated, Some(token)).unwrap();
    let header = session.headers().unwrap()[AUTHORIZATION].clone();
    assert!(header.is_sensitive());
    assert_eq!(header, format!("Bearer {token}"));

    config.bearer_origin = None;
    let outcome = discover(config, None, DEADLINE, &cancel).await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_http_error");
    assert_eq!(
        insecure_target.accept().unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    complete.join().unwrap();
}

#[tokio::test]
async fn output_schema_and_digest_drift_block_dispatch_and_invalid_structured_content_fails() {
    let output = json!({"type":"object","required":["count"],"additionalProperties":false,"properties":{"count":{"type":"integer"}}});
    let listing =
        json!({"tools":[{"name":"count","inputSchema":{"type":"object"},"outputSchema":output}]});
    let mut drifted = listing.clone();
    drifted["tools"][0]["outputSchema"]["properties"]["count"]["minimum"] = json!(1);
    let mut input_drift = listing.clone();
    input_drift["tools"][0]["inputSchema"]["additionalProperties"] = json!(false);
    let mut steps = session([json_step("tools/list", json!({}), listing.clone())]);
    steps.extend(session([json_step("tools/list", json!({}), input_drift)]));
    steps.extend(session([json_step("tools/list", json!({}), drifted)]));
    steps.extend(session([
        json_step("tools/list", json!({}), listing),
        json_step(
            "tools/call",
            json!({"name":"count","arguments":{}}),
            json!({"content":[],"structuredContent":{"count":"1"}}),
        ),
    ]));
    let (mut config, complete) = start(steps);
    config.tool_names.push("count".into());
    let cancel = CancellationToken::new();
    let pin = assert_ok(discover(config, None, DEADLINE, &cancel).await);
    let args = json!({});
    let mut tampered = pin.clone();
    tampered.tools.get_mut("count").unwrap().schema_sha256 = "0".repeat(64);
    let outcome = invoke(&tampered, "count", &args, None, DEADLINE, &cancel, || {
        panic!("tampered digest dispatched")
    })
    .await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_schema_changed");
    let outcome = call_tool(&pin, "count", &args, None, DEADLINE, &cancel, || {
        panic!("drifted input schema dispatched")
    })
    .await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_schema_changed");
    assert_eq!(outcome.termination, "terminated");
    let outcome = invoke(&pin, "count", &args, None, DEADLINE, &cancel, || {
        panic!("drifted output schema dispatched")
    })
    .await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_schema_changed");
    assert_eq!(outcome.termination, "terminated");
    let outcome = invoke(&pin, "count", &args, None, DEADLINE, &cancel, || Ok(())).await;
    assert_eq!(outcome.result.unwrap_err().code, "mcp_invalid_result");
    assert_eq!(outcome.termination, "terminated");
    assert_eq!(
        tool_result(&json!({"content":[]}), Some(&output))
            .unwrap_err()
            .code,
        "mcp_invalid_result"
    );
    complete.join().unwrap();
}
