use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

fn cli(provider: &str, base: &str, directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_athena-native"));
    command
        .current_dir(directory)
        .args(["--provider", provider, "--endpoint", base]);
    command
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn request(socket: &mut TcpStream) -> (String, Value) {
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut length = 0;
    loop {
        let mut header = String::new();
        assert_ne!(reader.read_line(&mut header).unwrap(), 0);
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (line.trim().into(), body)
}

fn delta(socket: &mut TcpStream, delta: Value, finish_reason: Option<&str>) {
    writeln!(
        socket,
        "data: {}\n",
        json!({
            "choices":[{"index":0,"delta":delta,"finish_reason":finish_reason}]
        })
    )
    .unwrap();
}

#[test]
fn selected_compatible_provider_discovers_models_roundtrips_tools_and_replays_public_text() {
    for provider in ["openai-compatible", "llama-cpp", "lm-studio", "mlx-lm"] {
        compatible_roundtrip(provider);
    }
}

fn compatible_roundtrip(provider: &str) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let db = root.join("native").join("sessions.sqlite");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api-prefix/v1/", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        assert_eq!(request(&mut socket).0, "GET /api-prefix/v1/models HTTP/1.1");
        let models =
            r#"{"data":[{"id":"fixture/model"},{"id":"fixture/model"},{"id":"invalid name"}]}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{models}",
            models.len()
        )
        .unwrap();
        drop(socket);

        for round in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            let (line, body) = request(&mut socket);
            assert_eq!(line, "POST /api-prefix/v1/chat/completions HTTP/1.1");
            assert_eq!(body["model"], "fixture/model");
            assert_eq!(body["stream"], true);
            assert_eq!(body["stream_options"], json!({"include_usage":true}));
            assert_eq!(body["tools"][0]["function"]["name"], "descriptive_stats");
            socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
            if round == 0 {
                assert_eq!(body["messages"][0]["role"], "system");
                assert_eq!(body["messages"][1]["role"], "user");
                delta(
                    &mut socket,
                    json!({"role":"assistant", "content":"Checking. <thi"}),
                    None,
                );
                delta(&mut socket, json!({"content":"nk>hidden-1</th"}), None);
                delta(
                    &mut socket,
                    json!({
                        "content":"ink>",
                        "tool_calls":[{"index":0,"id":"call-", "type":"function",
                            "function":{"name":"descriptive_", "arguments":"{\"values\":[2,"}}]
                    }),
                    None,
                );
                delta(
                    &mut socket,
                    json!({"tool_calls":[
                        {"index":0,"id":"1","function":{"name":"stats","arguments":"4,6]}"}}
                    ]}),
                    None,
                );
                delta(&mut socket, json!({}), Some("tool_calls"));
            } else {
                let assistant = &body["messages"][2];
                assert_eq!(assistant["content"], "Checking. ");
                assert_eq!(
                    assistant["tool_calls"][0],
                    json!({"id":"call-1","type":"function",
                    "function":{"name":"descriptive_stats","arguments":"{\"values\":[2,4,6]}"}})
                );
                let tool = &body["messages"][3];
                assert_eq!(tool["role"], "tool");
                assert_eq!(tool["tool_call_id"], "call-1");
                assert_eq!(
                    serde_json::from_str::<Value>(tool["content"].as_str().unwrap()).unwrap(),
                    json!({"count":3,"mean":4.0,"min":2.0,"max":6.0})
                );
                delta(
                    &mut socket,
                    json!({"reasoning_content":"hidden-2","content":"<analysis>hidden-3</analy"}),
                    None,
                );
                delta(
                    &mut socket,
                    json!({"content":"sis>The mean is 4.<reas"}),
                    None,
                );
                delta(&mut socket, json!({}), Some("stop"));
            }
            socket.write_all(b"data: {\"choices\":[],\n: keepalive\ndata: \"usage\":{\"prompt_tokens\":12,\"completion_tokens\":8}}\n\ndata: [DONE]\n\n").unwrap();
        }
    });
    assert_eq!(
        stdout(cli(provider, &base, root).arg("models").output().unwrap()).trim(),
        r#"["fixture/model"]"#
    );
    let caps = stdout(
        cli(provider, &base, root)
            .args(["capabilities", "--model", "fixture/model"])
            .output()
            .unwrap(),
    );
    let caps: Value = serde_json::from_str(&caps).unwrap();
    assert_eq!(caps["model_capabilities_verified"], false);
    assert_eq!(caps["tools"], true);

    let output = stdout(
        cli(provider, &base, root)
            .args(["run", "--db"])
            .arg(&db)
            .args([
                "--session",
                "sample",
                "--model",
                "fixture/model",
                "--prompt",
                "Compute the mean of 2, 4, and 6.",
                "--max-tokens",
                "40",
            ])
            .output()
            .unwrap(),
    );
    assert!(!output.contains("hidden"));
    assert!(!output.contains("<reas"));
    let events: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let public_text: String = events
        .iter()
        .filter(|event| event["kind"] == "model.text_delta")
        .map(|event| event["payload"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(public_text, "Checking. The mean is 4.");
    assert!(events
        .iter()
        .any(|event| event["payload"]["provider"] == provider));
    assert_eq!(events.last().unwrap()["kind"], "run.completed");
    assert_eq!(
        events.last().unwrap()["payload"]["usage"],
        json!({"input_tokens":12,"output_tokens":8})
    );
    assert_eq!(
        output,
        stdout(
            cli(provider, &base, root)
                .args(["replay", "--db"])
                .arg(&db)
                .args(["--session", "sample"])
                .output()
                .unwrap()
        )
    );
    server.join().unwrap();
}

#[test]
fn cli_rejects_misdirected_credentials_before_contacting_a_provider() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let hosted = [
        "anthropic",
        "gemini",
        "openai-chat-completions",
        "openai",
        "openrouter",
        "deepseek",
        "xai",
        "groq",
        "mistral",
    ];
    for provider in hosted.into_iter().chain(["openai-compatible"]) {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_athena-native"));
        cli.current_dir(root)
            .env("ATHENA_LOCAL_FIXTURE_TEST_TOKEN", "synthetic-fixture");
        cli.args([
            "--provider",
            provider,
            "--endpoint",
            "https://unintended.invalid/v1",
            "--api-key-env",
            "ATHENA_LOCAL_FIXTURE_TEST_TOKEN",
        ]);
        if provider == "openai-compatible" {
            cli.args(["--api-key-origin", "https://approved.invalid"]);
        }
        let output = cli.arg("models").output().unwrap();
        assert!(!output.status.success());
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(
            error["code"],
            if provider == "openai-compatible" {
                "credential_origin_mismatch"
            } else {
                "invalid_endpoint"
            }
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-fixture"));
    }
    for provider in hosted {
        let output = Command::new(env!("CARGO_BIN_EXE_athena-native"))
            .current_dir(root)
            .env("ATHENA_LOCAL_FIXTURE_TEST_TOKEN", "synthetic-fixture")
            .args([
                "--provider",
                provider,
                "--api-key-env",
                "ATHENA_LOCAL_FIXTURE_TEST_TOKEN",
                "capabilities",
                "--model",
                "fixture",
            ])
            .output()
            .unwrap();
        let caps: Value = serde_json::from_str(&stdout(output)).unwrap();
        assert_eq!(caps["model_capabilities_verified"], false);
        assert_eq!(caps["streaming"], true);
    }
}

#[test]
fn local_named_presets_require_explicit_loopback_bases_and_refuse_keys() {
    let directory = tempfile::tempdir().unwrap();
    for provider in ["llama-cpp", "lm-studio", "mlx-lm", "mlx"] {
        for (args, expected) in [
            (&[][..], "invalid_endpoint"),
            (
                &["--endpoint", "https://remote.invalid/v1"][..],
                "invalid_endpoint",
            ),
            (
                &["--endpoint", "http://localhost.example/v1"][..],
                "invalid_endpoint",
            ),
            (
                &[
                    "--endpoint",
                    "http://localhost:1234/v1",
                    "--api-key-env",
                    "NO_ENV_READ",
                ][..],
                "invalid_credentials",
            ),
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_athena-native"))
                .current_dir(directory.path())
                .args(["--provider", provider, "capabilities", "--model", "fixture"])
                .args(args)
                .output()
                .unwrap();
            assert!(!output.status.success(), "{provider} {args:?}");
            let error: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(error["code"], expected);
        }
    }
}

#[test]
fn azure_cli_requires_a_matching_resource_binding_and_a_deployment_name() {
    let root = tempfile::tempdir().unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_athena-native"))
            .current_dir(root.path())
            .env("ATHENA_AZURE_FIXTURE_KEY", "synthetic-key")
            .args(["--provider", "azure", "capabilities"])
            .args(args)
            .output()
            .unwrap()
    };
    let origin = "https://study-23.services.ai.azure.com";
    let endpoint = "https://study-23.services.ai.azure.com/openai/v1/";
    let valid = invoke(&[
        "--endpoint",
        endpoint,
        "--api-key-env",
        "ATHENA_AZURE_FIXTURE_KEY",
        "--api-key-origin",
        origin,
        "--model",
        "Study_4.1-Blue",
    ]);
    let caps: Value = serde_json::from_str(&stdout(valid)).unwrap();
    assert_eq!(caps["model"], "Study_4.1-Blue");
    assert_eq!(caps["model_capabilities_verified"], false);
    for (options, code) in [
        (&["--model", "deployed"][..], "invalid_endpoint"),
        (
            &[
                "--endpoint",
                endpoint,
                "--api-key-env",
                "ATHENA_AZURE_FIXTURE_KEY",
                "--model",
                "deployed",
            ][..],
            "invalid_credentials",
        ),
        (
            &[
                "--endpoint",
                endpoint,
                "--api-key-origin",
                origin,
                "--model",
                "deployed",
            ][..],
            "invalid_credentials",
        ),
        (
            &[
                "--endpoint",
                endpoint,
                "--api-key-env",
                "ATHENA_AZURE_FIXTURE_KEY",
                "--api-key-origin",
                "https://another.services.ai.azure.com",
                "--model",
                "deployed",
            ][..],
            "credential_origin_mismatch",
        ),
        (
            &[
                "--endpoint",
                "https://eastus.api.cognitive.microsoft.com/openai/v1",
                "--api-key-env",
                "ATHENA_AZURE_FIXTURE_KEY",
                "--api-key-origin",
                origin,
                "--model",
                "deployed",
            ][..],
            "invalid_endpoint",
        ),
        (
            &[
                "--endpoint",
                endpoint,
                "--api-key-env",
                "ATHENA_AZURE_FIXTURE_KEY",
                "--api-key-origin",
                origin,
                "--model",
                "other%2Fdeployment",
            ][..],
            "invalid_model",
        ),
    ] {
        let result = invoke(options);
        assert!(!result.status.success());
        let error: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(error["code"], code);
        assert!(!String::from_utf8_lossy(&result.stderr).contains("synthetic-key"));
    }
}
