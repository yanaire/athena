use super::*;
use crate::native::test_http;
use athena_runtime::{
    chat_tools::approval::{ApprovalFuture, ApprovalRequest, Decision},
    CancellationToken,
};
use athena_tooling::http_mcp::{self, HttpMcpConfig};
use serde_json::{json, Value};
use std::{io::Write, net::TcpListener, thread};

struct Review {
    pin: String,
    foreground: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Completion,
    CancelAfterDispatch,
    SwitchDuringPreflight,
}

impl ApprovalBroker for Review {
    fn requires_foreground_selection(&self) -> bool {
        self.foreground
    }

    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        assert_eq!(request.project, "p");
        assert_eq!(request.session, "s");
        assert_eq!(request.arguments, json!({"value":19}));
        assert_eq!(request.subject["tool"], "double");
        assert_eq!(request.subject["registrationSha256"], self.pin);
        Box::pin(std::future::ready(Ok(Decision::Approve)))
    }
}

#[test]
fn scoped_model_invokes_only_the_registered_mcp_tool() {
    exercise_registered_tool(None, Scenario::Completion);
}

#[test]
fn cancellation_after_mcp_dispatch_persists_an_unknown_outcome() {
    exercise_registered_tool(None, Scenario::CancelAfterDispatch);
}

#[test]
fn desktop_selection_switch_during_mcp_preflight_prevents_dispatch() {
    exercise_registered_tool(None, Scenario::SwitchDuringPreflight);
}

#[test]
#[ignore = "requires a real loopback Ollama endpoint and local tool-capable model"]
fn real_ollama_registered_mcp_chat() {
    exercise_registered_tool(
        Some((
            std::env::var("ATHENA_LIVE_CSV_ENDPOINT").unwrap(),
            std::env::var("ATHENA_LIVE_CSV_MODEL").unwrap(),
        )),
        Scenario::Completion,
    );
}

fn exercise_registered_tool(real: Option<(String, String)>, scenario: Scenario) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let fixture = real.is_none();
    let switch = scenario == Scenario::SwitchDuringPreflight;
    let cancel_after_dispatch = scenario == Scenario::CancelAfterDispatch;
    let (dispatched, received) = tokio::sync::oneshot::channel();
    let mut dispatched = Some(dispatched);
    let (release, hold) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let mut calls = 0;
        let mut chats = 0;
        let mut lists = 0;
        while calls < 1 || (fixture && chats < 2) {
            let (mut stream, route, bytes) = test_http::request_any(&listener);
            let body: Value = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            };
            match route.as_str() {
                "/api/tags" => test_http::reply(stream, r#"{"models":[{"name":"fixture:1"}]}"#),
                "/api/show" => {
                    test_http::reply(stream, r#"{"capabilities":["completion","tools"]}"#)
                }
                "/api/chat" => {
                    chats += 1;
                    let message = if chats == 1 {
                        let advertised = body["tools"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|tool| tool["function"]["name"] == "mcp_1_double")
                            .unwrap();
                        assert_eq!(
                            advertised["function"]["parameters"]["required"],
                            json!(["value"])
                        );
                        json!({"role":"assistant","tool_calls":[{"function":{"name":"mcp_1_double","arguments":{"value":19}}}]})
                    } else {
                        let messages = body["messages"].as_array().unwrap();
                        let response = messages
                            .iter()
                            .find(|message| message["role"] == "tool")
                            .unwrap();
                        assert!(response["content"].as_str().unwrap().contains("38"));
                        json!({"role":"assistant","content":"The registered tool returned 38."})
                    };
                    test_http::reply(stream, &json!({"message":message,"done":true,"prompt_eval_count":100,"eval_count":20}).to_string());
                }
                "/mcp" => {
                    let result = match body["method"].as_str().unwrap() {
                        "initialize" => {
                            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"Arithmetic fixture","version":"1"}})
                        }
                        "notifications/initialized" => {
                            stream.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                            continue;
                        }
                        "tools/list" => {
                            lists += 1;
                            if switch && lists == 2 {
                                dispatched.take().unwrap().send(()).unwrap();
                                hold.recv_timeout(Duration::from_secs(10)).unwrap();
                            }
                            json!({"tools":[{"name":"double","inputSchema":{"type":"object","properties":{"value":{"type":"integer"}},"required":["value"],"additionalProperties":false}}]})
                        }
                        "tools/call" => {
                            calls += 1;
                            assert_eq!(
                                body["params"],
                                json!({"name":"double","arguments":{"value":19}})
                            );
                            if cancel_after_dispatch {
                                let _ = dispatched.take().unwrap().send(());
                                hold.recv_timeout(Duration::from_secs(10)).unwrap();
                                return;
                            }
                            json!({"content":[{"type":"text","text":"38"}]})
                        }
                        _ => panic!("Unexpected MCP method {body}"),
                    };
                    let data = json!({"jsonrpc":"2.0","id":body["id"],"result":result}).to_string();
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
                    if switch && lists == 2 {
                        return;
                    }
                }
                _ => panic!("Unexpected path {route}"),
            }
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("private/workspace.sqlite");
    let (provider, model) = real.unwrap_or((endpoint.clone(), "fixture:1".into()));
    tauri::async_runtime::block_on(async {
        let host = NativeHost::open(&database, None, &provider).unwrap();
        host.store.create_project("p", "Project").unwrap();
        host.store.create_session("p", "other", "Other").unwrap();
        host.store.create_session("p", "s", "Conversation").unwrap();
        host.select_model("p", &model).await.unwrap();
        let pin = http_mcp::discover(
            HttpMcpConfig {
                endpoint: format!("{endpoint}/mcp"),
                tool_names: vec!["double".into()],
                bearer_origin: None,
            },
            None,
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .result
        .unwrap();
        let registration = host
            .store
            .save_http_mcp("p", "arithmetic", json!(pin), None)
            .unwrap();
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        let started = host.send_scoped("p".into(), "s".into(),
            "Please call the registered MCP tool double with the value 19 and report its output.".into(),
            Scope { attachment:None, cost_limit:CostLimit::LocalOnly, lead:None, members:Vec::new(),
                allow_delegation:false, max_tokens:16_384, timeout_seconds:60 },
            ScopedTools { app:None, approver:Some(Arc::new(Review { pin:registration.sha256, foreground:switch })) },
            move |_, event| { let _ = tx.send(event.clone()); }).await.unwrap();
        if switch || cancel_after_dispatch {
            tokio::time::timeout(Duration::from_secs(8), received)
                .await
                .unwrap()
                .unwrap();
            if switch {
                host.store.select_session("p", "other").unwrap();
                release.send(()).unwrap();
                while let Some(event) = tokio::time::timeout(Duration::from_secs(8), events.recv())
                    .await
                    .unwrap()
                {
                    assert_eq!(event.run_id, started.run_id);
                    assert_ne!(event.kind, "tool.completed");
                    if event.kind == "run.failed" {
                        assert_eq!(event.payload["code"], "research_selection_changed");
                        assert!(host
                            .store
                            .publications_page("p", None)
                            .unwrap()
                            .editions
                            .is_empty());
                        return;
                    }
                }
                panic!("MCP selection changed without a failed run");
            }
            assert!(host.cancel("p", "s", &started.run_id).unwrap());
            while let Some(event) = tokio::time::timeout(Duration::from_secs(8), events.recv())
                .await
                .unwrap()
            {
                assert_eq!(event.run_id, started.run_id);
                assert_ne!(event.kind, "tool.completed");
                if event.kind == "run.cancelled" {
                    break;
                }
            }
            let publications = host.store.publications_page("p", None).unwrap().editions;
            assert_eq!(publications.len(), 1);
            let receipt = &publications[0];
            let (_, body) = host
                .store
                .publication("p", &receipt.name, receipt.version)
                .unwrap();
            let record: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(record["status"], "outcome_unknown");
            assert_eq!(receipt.run.as_deref(), Some(started.run_id.as_str()));
            let call = host
                .store
                .http_mcp_audit("p", record["callId"].as_str().unwrap())
                .unwrap();
            assert_eq!(call.status, "outcome_unknown");
            assert_eq!(call.receipt.as_ref(), Some(receipt));
            release.send(()).unwrap();
            return;
        }
        let mut audit = None;
        let mut done = false;
        tokio::time::timeout(Duration::from_secs(65), async {
            while let Some(event) = events.recv().await {
                assert_eq!(event.run_id, started.run_id);
                if event.kind == "tool.completed" && event.payload["name"] == "mcp_1_double" {
                    assert_eq!(
                        event.payload["result"]["result"]["content"][0]["text"],
                        "38"
                    );
                    audit = Some(
                        serde_json::from_value::<Receipt>(event.payload["result"]["audit"].clone())
                            .unwrap(),
                    );
                }
                assert_ne!(event.kind, "run.failed", "{:?}", event.payload);
                if event.kind == "run.completed" {
                    done = true;
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(done);
        let receipt = audit.expect("The model selected the registered tool");
        let (pin, body) = host
            .store
            .publication("p", &receipt.name, receipt.version)
            .unwrap();
        assert_eq!(pin, receipt);
        assert_eq!(pin.run.as_deref(), Some(started.run_id.as_str()));
        let record: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(record["source"], "registered-tool");
        assert_eq!(record["operatorApproval"], true);
        let call = host
            .store
            .http_mcp_audit("p", record["callId"].as_str().unwrap())
            .unwrap();
        assert_eq!(call.status, "completed");
        assert_eq!(call.receipt, Some(pin.clone()));
        if !fixture {
            println!("real Ollama model {model}; registered loopback MCP fixture double returned 38; audit {} SHA-256 {}", pin.name, pin.sha256);
        }
    });
    server.join().unwrap();
}
