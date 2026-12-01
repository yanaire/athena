use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use athena_core::{EngineError, Message, ModelDelta, ModelRequest, Provider, Role};
use athena_providers::{BoundBearer, OpenAiCompatible};

const DONE: &str = "data: [DONE]\r\n\r\n";
const TEXT: &str = concat!(
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"안녕\",",
    "\"reasoning_content\":\"private\"},\"finish_reason\":null}]}\r\n\r\n"
);
const STOP: &str =
    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";

fn fixture(
    server: impl FnOnce(TcpStream) + Send + 'static,
) -> (OpenAiCompatible, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/gateway/v1", listener.local_addr().unwrap());
    let provider = OpenAiCompatible::new(&base, None).unwrap();
    let thread = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).unwrap();
        assert_eq!(
            request_line,
            "POST /gateway/v1/chat/completions HTTP/1.1\r\n"
        );
        let mut length = 0;
        loop {
            let mut header = String::new();
            assert_ne!(reader.read_line(&mut header).unwrap(), 0);
            if header == "\r\n" {
                break;
            }
            let header = header.to_ascii_lowercase();
            assert!(!header.starts_with("authorization:"));
            if let Some(value) = header.strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        server(socket);
    });
    (provider, thread)
}

fn request() -> ModelRequest {
    ModelRequest {
        model: "namespace/chat:fixture".into(),
        messages: vec![Message::text(Role::User, "hello")],
        tools: vec![],
    }
}

fn sse(socket: &mut TcpStream) {
    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n").unwrap();
}

#[test]
fn endpoint_scope_and_credentials_are_explicit() {
    for endpoint in [
        "file:///tmp/private",
        "http://example.org/v1",
        "http://localhost.example/v1",
        "https://user:token@example.net/v1",
        "https://example.net/v1?token=value",
        "https://example.net/v1#key",
    ] {
        assert!(OpenAiCompatible::new(endpoint, None).is_err(), "{endpoint}");
    }
    assert!(OpenAiCompatible::new("http://localhost:1234/v1", None).is_ok());
    assert!(OpenAiCompatible::new("http://[::1]:1234/v1/", None).is_ok());
    let bind = |origin, token| Some(BoundBearer { origin, token });
    assert!(OpenAiCompatible::new(
        "https://fixture.invalid/v1",
        bind("https://fixture.invalid", "synthetic")
    )
    .is_ok());
    for origin in [
        "https://other.invalid",
        "https://fixture.invalid:8443",
        "https://fixture.invalid/scope",
        "https://name@fixture.invalid/",
    ] {
        let error = OpenAiCompatible::new("https://fixture.invalid/v1", bind(origin, "synthetic"))
            .err()
            .unwrap();
        assert_eq!(error.code, "credential_origin_mismatch");
        assert!(!error.message.contains("synthetic"));
    }
    for (url, token) in [
        ("http://localhost:1234/v1", "synthetic"),
        ("https://fixture.invalid/v1", "synthetic\r\nHeader: syntax"),
    ] {
        let error = OpenAiCompatible::new(url, bind("https://fixture.invalid", token))
            .err()
            .unwrap();
        assert_eq!(error.code, "invalid_credentials");
        assert!(!error.message.contains("synthetic"));
    }
}

#[tokio::test]
async fn emits_before_terminal_and_ends_without_waiting_for_connection_close() {
    let (observed_tx, observed_rx) = mpsc::channel();
    let (closed_tx, closed_rx) = mpsc::channel();
    let (provider, server) = fixture(move |mut socket| {
        sse(&mut socket);
        for byte in TEXT.bytes() {
            socket.write_all(&[byte]).unwrap();
        }
        observed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        write!(socket, "{STOP}{DONE}").unwrap();
        closed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        provider.stream(&request(), &mut |ModelDelta::Text(text)| {
            assert_eq!(text, "안녕");
            observed_tx.send(()).unwrap();
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    closed_tx.send(()).unwrap();
    assert_eq!(result.usage, Default::default());
    server.join().unwrap();
}

#[tokio::test]
async fn invalid_wire_results_never_authorize_tool_calls_and_errors_hide_payloads() {
    let malformed_call = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[",
        "{\"index\":0,\"id\":\"call\",\"function\":{\"name\":\"f\",\"arguments\":\"[\"}}",
        "]},\"finish_reason\":\"tool_calls\"}]}\n\n"
    );
    for (body, code) in [
        (STOP.to_owned(), "provider_protocol"),
        (DONE.to_owned(), "provider_protocol"),
        (format!("{malformed_call}{DONE}"), "provider_protocol"),
        (
            "data: {\"error\":{\"message\":\"private\"}}\n\n".into(),
            "provider_stream_error",
        ),
    ] {
        let (provider, server) = fixture(move |mut socket| {
            sse(&mut socket);
            socket.write_all(body.as_bytes()).unwrap();
        });
        let error = provider
            .stream(&request(), &mut |_| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
        assert!(!error.message.contains("private"));
        server.join().unwrap();
    }
}

#[tokio::test]
async fn callback_cancellation_and_deadline_drop_the_http_response() {
    for consumer_cancels in [true, false] {
        let (provider, server) = fixture(move |mut socket| {
            sse(&mut socket);
            socket.write_all(TEXT.as_bytes()).unwrap();
            match socket.read(&mut [0; 1]) {
                Ok(0) => {}
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
                result => panic!("expected client closure, received {result:?}"),
            }
        });
        let mut seen = false;
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            provider.stream(&request(), &mut |_| {
                seen = true;
                if consumer_cancels {
                    return Err(EngineError::new("cancelled", "Cancelled"));
                }
                Ok(())
            }),
        )
        .await;
        assert!(seen);
        if consumer_cancels {
            assert_eq!(result.unwrap().unwrap_err().code, "cancelled");
        } else {
            assert!(result.is_err());
        }
        tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn rejects_redirects_and_unexpected_success_formats() {
    for (headers, code) in [
        (
            "302 Found\r\nLocation: http://127.0.0.1:1/v1",
            "provider_rejected",
        ),
        (
            "200 OK\r\nContent-Type: application/json",
            "provider_protocol",
        ),
        ("429 Too Many Requests", "provider_rate_limit"),
    ] {
        let (provider, server) = fixture(move |mut socket| {
            write!(
                socket,
                "HTTP/1.1 {headers}\r\nContent-Length: 7\r\nConnection: close\r\n\r\nprivate"
            )
            .unwrap();
        });
        let error = provider
            .stream(&request(), &mut |_| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
        assert!(!error.message.contains("private"));
        server.join().unwrap();
    }
}
