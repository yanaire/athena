use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};

use athena_core::{Message, ModelRequest, Provider, Role, ToolCall, ToolDefinition};
use athena_providers::Ollama;
use serde_json::{json, Value};

/// Stand-in for HTTP transport checks only. The parser tests separately split multi-byte tokens.
fn fixture(
    responses: Vec<(&'static str, &'static str, &'static str)>,
) -> (Ollama, JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, headers, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut size = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = value.trim().parse().unwrap();
                }
            }
            let mut request_body = vec![0; size];
            reader.read_exact(&mut request_body).unwrap();
            let data = if size == 0 {
                Value::Null
            } else {
                serde_json::from_slice(&request_body).unwrap()
            };
            requests.push((request_line.trim().to_owned(), data));
            write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len()).unwrap();
        }
        requests
    });
    (Ollama::new(&endpoint).unwrap(), server)
}

#[test]
fn rejects_external_endpoints_and_embedded_credentials() {
    for base in [
        "http://198.51.100.1",
        "https://localhost",
        "http://name:secret@localhost",
        "http://localhost/proxy",
        "http://localhost/?key=secret",
        "http://example.org",
        "http://localhost.example.org",
    ] {
        assert!(Ollama::new(base).is_err());
    }
    for base in [
        "http://localhost:11434",
        "http://127.0.0.1:42/",
        "http://[::1]:11434",
    ] {
        assert!(Ollama::new(base).is_ok());
    }
}

#[tokio::test]
async fn maps_local_catalog_and_advertised_capabilities() {
    let (provider, server) = fixture(vec![
        (
            "200 OK",
            "",
            r#"{"models":[{"name":"local:latest"},{"name":"elsewhere:cloud"}]}"#,
        ),
        (
            "200 OK",
            "",
            r#"{"capabilities":["completion","tools","vision"],"model_info":{"general.architecture":"llama","llama.context_length":4096}}"#,
        ),
        ("200 OK", "", r#"{"capabilities":["completion"]}"#),
        (
            "200 OK",
            "",
            r#"{"capabilities":["completion","tools"],"remote_host":"https://example.org"}"#,
        ),
    ]);
    assert_eq!(provider.models().await.unwrap(), ["local:latest"]);
    let caps = provider.capabilities("local").await.unwrap();
    assert!(caps.streaming && caps.tools);
    assert_eq!(caps.model_context_window, Some(4096));
    assert!(caps.image_input);
    let plain = provider.capabilities("plain").await.unwrap();
    assert!(!plain.tools && !plain.image_input);
    assert_eq!(
        provider
            .capabilities("remote-alias")
            .await
            .unwrap_err()
            .code,
        "unsupported_model"
    );
    let requests = server.join().unwrap();
    assert_eq!(requests[0].0, "GET /api/tags HTTP/1.1");
    assert_eq!(requests[1].0, "POST /api/show HTTP/1.1");
    assert_eq!(requests[1].1, json!({"model":"local"}));
}

#[tokio::test]
async fn returns_tool_results_using_ollama_wire_format() {
    let (provider, server) = fixture(vec![
        ("200 OK", "", r#"{"capabilities":["completion","tools"]}"#),
        (
            "200 OK",
            "",
            r#"{"done":true,"message":{"role":"assistant","content":"four"}}"#,
        ),
    ]);
    let mut assistant = Message::text(Role::Assistant, "");
    assistant.tool_calls.push(ToolCall {
        id: "t1".into(),
        name: "double".into(),
        arguments: json!({"x":2}),
    });
    let mut tool = Message::text(Role::Tool, "4");
    tool.tool_name = Some("double".into());
    tool.tool_call_id = Some("t1".into());
    let request = ModelRequest {
        model: "local".into(),
        messages: vec![
            Message::text(Role::System, "Guide"),
            Message::text(Role::User, "Twice two?"),
            assistant,
            tool,
        ],
        tools: vec![ToolDefinition {
            name: "double".into(),
            description: "Double a number".into(),
            parameters: json!({"type":"object"}),
        }],
    };
    provider.stream(&request, &mut |_| Ok(())).await.unwrap();
    let requests = server.join().unwrap();
    let (line, body) = &requests[1];
    assert_eq!(line, "POST /api/chat HTTP/1.1");
    assert_eq!(body["stream"], true);
    assert_eq!(body["shift"], false);
    assert_eq!(body["truncate"], false);
    assert_eq!(body["tools"][0]["function"]["name"], "double");
    assert_eq!(
        body["messages"][2]["tool_calls"][0]["function"]["arguments"]["x"],
        2
    );
    assert_eq!(
        body["messages"][3],
        json!({"role":"tool","content":"4","tool_name":"double","tool_call_id":"t1"})
    );
}

#[tokio::test]
async fn blocks_tools_for_plain_models_before_sending_the_prompt() {
    let (provider, server) = fixture(vec![("200 OK", "", r#"{"capabilities":["completion"]}"#)]);
    let request = ModelRequest {
        model: "plain".into(),
        messages: vec![Message::text(Role::User, "hello")],
        tools: vec![ToolDefinition {
            name: "f".into(),
            description: "".into(),
            parameters: json!({}),
        }],
    };
    assert_eq!(
        provider
            .stream(&request, &mut |_| Ok(()))
            .await
            .unwrap_err()
            .code,
        "unsupported_capability"
    );
    assert_eq!(server.join().unwrap().len(), 1);
}

#[tokio::test]
async fn retries_busy_before_stream_and_sanitizes_status_errors() {
    let (provider, server) = fixture(vec![
        ("429 Too Many Requests", "Retry-After: 0\r\n", "sensitive"),
        ("200 OK", "", r#"{"models":[]}"#),
        ("429 Too Many Requests", "Retry-After: 120\r\n", "sensitive"),
        (
            "302 Found",
            "Location: http://198.51.100.1/\r\n",
            "sensitive",
        ),
    ]);
    assert!(provider.models().await.unwrap().is_empty());
    let err = provider.models().await.unwrap_err();
    assert_eq!(err.code, "provider_rate_limit");
    assert!(!err.message.contains("sensitive"));
    assert_eq!(
        provider.models().await.unwrap_err().code,
        "provider_rejected"
    );
    assert_eq!(server.join().unwrap().len(), 4);
}

#[tokio::test]
async fn forwards_only_an_attested_ollama_reasoning_level() {
    use athena_providers::{ConfiguredProvider, ReasoningEffort};

    let show = (
        "200 OK",
        "",
        r#"{"capabilities":["completion","thinking"],"thinking":{"values":["low","medium","high"],"default":"medium"}}"#,
    );
    let (provider, server) = fixture(vec![
        show,
        show,
        show,
        (
            "200 OK",
            "",
            r#"{"done":true,"message":{"role":"assistant","thinking":"private","content":"four"}}"#,
        ),
    ]);
    let mut configured = ConfiguredProvider::Ollama(provider);
    assert_eq!(
        configured
            .configure_reasoning("chosen", Some(ReasoningEffort::Max))
            .await
            .unwrap_err()
            .code,
        "unsupported_reasoning_effort"
    );
    configured
        .configure_reasoning("chosen", Some(ReasoningEffort::High))
        .await
        .unwrap();
    let request = ModelRequest {
        model: "chosen".into(),
        messages: vec![Message::text(Role::User, "Twice two?")],
        tools: vec![],
    };
    let mut output = String::new();
    configured
        .adapter()
        .stream(&request, &mut |athena_core::ModelDelta::Text(text)| {
            output.push_str(&text);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(output, "four");
    let requests = server.join().unwrap();
    assert_eq!(requests[3].1["think"], "high");
}
