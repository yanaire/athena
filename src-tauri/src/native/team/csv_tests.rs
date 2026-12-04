use super::*;
use crate::native::{publications, test_http};
use athena_runtime::chat_tools::{
    approval::{ApprovalFuture, ApprovalRequest, Decision},
    csv::NAME,
};
use athena_storage::{BotDraft, BotRole};
use serde_json::{json, Value};
use std::{
    net::TcpListener,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

struct CsvApproval {
    times: Arc<AtomicUsize>,
    digest: String,
    approved: bool,
}

impl ApprovalBroker for CsvApproval {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        self.times.fetch_add(1, Ordering::Relaxed);
        assert_eq!(request.tool, NAME);
        assert_eq!(request.arguments, json!({"column":"reading"}));
        assert_eq!(request.subject["sha256"], self.digest);
        assert!(
            request.message.contains(&self.digest) && request.message.contains("Column: reading")
        );
        assert!(!request.message.contains("private-label"));
        Box::pin(std::future::ready(Ok(if self.approved {
            Decision::Approve
        } else {
            Decision::Deny
        })))
    }
}

const SOURCE: &[u8] = b"reading,condition\r\n4,private-label\r\n,private-label\r\n10,private-label\r\n16,private-label\r\n";

fn assert_statistics(result: &Value) {
    assert_eq!(result["rowCount"], 4);
    assert_eq!(
        result["statistics"],
        json!([{
            "column":"reading","count":3,"missing":1,"nonNumeric":0,"min":4.0,"max":16.0,"mean":10.0
        }])
    );
}

#[test]
fn scoped_team_csv_uses_model_result_and_reopens_exact_edition() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut requests = 0;
        while requests < 3 {
            let (stream, route, bytes) = test_http::request_any(&listener);
            match route.as_str() {
                "/api/tags" => test_http::reply(stream, r#"{"models":[{"name":"fixture:1"}]}"#),
                "/api/show" => {
                    test_http::reply(stream, r#"{"capabilities":["completion","tools"]}"#)
                }
                "/api/chat" => {
                    requests += 1;
                    let request: Value = serde_json::from_slice(&bytes).unwrap();
                    assert!(!request.to_string().contains("private-label"));
                    let tools = request["tools"].as_array().unwrap();
                    assert!(tools
                        .iter()
                        .any(|tool| tool["function"]["name"] == "delegate_team"));
                    let analysis = tools.iter().any(|tool| tool["function"]["name"] == NAME);
                    let message = if analysis {
                        assert_ne!(requests, 3);
                        let content =
                            &request["messages"].as_array().unwrap().last().unwrap()["content"];
                        assert_eq!(content, "Please summarize the attached measurements.");
                        json!({"role":"assistant","tool_calls":[{"function":{"name":NAME,"arguments":{"column":"reading"}}}]})
                    } else {
                        let tool = request["messages"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|message| message["role"] == "tool")
                            .unwrap();
                        let result: Value =
                            serde_json::from_str(tool["content"].as_str().unwrap()).unwrap();
                        assert_statistics(&result);
                        json!({"role":"assistant","content":"The mean is 10 and one reading is missing."})
                    };
                    test_http::reply(stream, &json!({"message":message,"done":true,"prompt_eval_count":100,"eval_count":20}).to_string());
                }
                _ => panic!("Unexpected model endpoint {route}"),
            }
        }
    });
    exercise_route(
        &endpoint,
        "fixture:1",
        "Please summarize the attached measurements.",
        true,
    );
    server.join().unwrap();
}

#[test]
#[ignore = "requires a real loopback Ollama endpoint and local tool-capable model"]
fn real_ollama_csv_chat() {
    let endpoint = std::env::var("ATHENA_LIVE_CSV_ENDPOINT").unwrap();
    let model = std::env::var("ATHENA_LIVE_CSV_MODEL").unwrap();
    exercise_route(&endpoint, &model,
        "Use the attached CSV to compute the arithmetic mean and missing-value count for the reading column. Please use the verified analysis result to answer.", false);
}

fn exercise_route(endpoint: &str, model: &str, prompt: &str, test_decline: bool) {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("private/workspace.sqlite");
    let csv = temp.path().join("measurements.csv");
    std::fs::write(&csv, SOURCE).unwrap();
    tauri::async_runtime::block_on(async {
        let host =
            NativeHost::open(&database, crate::native::test_storage_helper(), endpoint).unwrap();
        host.store.create_project("p", "Project").unwrap();
        host.store.create_session("p", "other", "Other").unwrap();
        host.store.create_session("p", "s", "Conversation").unwrap();
        host.store
            .create_bot(
                "p",
                "reviewer",
                BotDraft {
                    name: "Reviewer",
                    role: BotRole::Reviewer,
                    instructions: "",
                    enabled: true,
                },
            )
            .unwrap();
        let bot = host.store.bot("p", "reviewer").unwrap();
        host.select_model("p", model).await.unwrap();
        let source = publications::import_text(&host.store, "p", "s", &csv).unwrap();
        assert!(host
            .store
            .chat_attachment_receipt("p", "other", &source.name, source.version, &source.sha256)
            .is_err());
        assert!(host
            .store
            .chat_attachment_receipt("p", "s", &source.name, source.version, &"0".repeat(64))
            .is_err());
        let times = Arc::new(AtomicUsize::new(0));
        let mut approved_run = None;
        for approved in [false, true]
            .into_iter()
            .filter(|&approved| approved || test_decline)
        {
            let times = Arc::clone(&times);
            let digest = source.sha256.clone();
            let scope = Scope {
                attachment: Some(Attachment {
                    name: source.name.clone(),
                    version: source.version,
                    sha256: source.sha256.clone(),
                }),
                cost_limit: CostLimit::LocalOnly,
                lead: None,
                members: vec![MemberInput {
                    bot_id: bot.id.clone(),
                    revision: bot.revision,
                }],
                allow_delegation: true,
                max_tokens: 16_384,
                timeout_seconds: 60,
            };
            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let run = host
                .send_scoped(
                    "p".into(),
                    "s".into(),
                    prompt.into(),
                    scope,
                    ScopedTools {
                        app: None,
                        approver: Some(Arc::new(CsvApproval {
                            times,
                            digest,
                            approved,
                        })),
                    },
                    move |_, event| {
                        let _ = tx.send(event.clone());
                    },
                )
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(65), async {
                let mut started = false;
                let mut analyzed = false;
                while let Some(event) = events.recv().await {
                    assert_eq!(event.run_id, run.run_id);
                    if event.kind == "tool.started" && event.payload["name"] == NAME {
                        started = true;
                    }
                    if event.kind == "tool.completed" && event.payload["name"] == NAME {
                        assert_statistics(&event.payload["result"]);
                        analyzed = true;
                    }
                    if event.kind == "run.completed" {
                        assert!(approved && started && analyzed);
                        let receipt: Receipt = serde_json::from_value(
                            event.payload["workflowReceipt"]["editions"][0].clone(),
                        )
                        .unwrap();
                        assert_eq!(receipt.run.as_deref(), Some(run.run_id.as_str()));
                        assert_eq!(receipt.session.as_deref(), Some("s"));
                        approved_run = Some((run.run_id.clone(), receipt));
                        break;
                    }
                    if event.kind == "run.failed" {
                        assert!(!approved && started && !analyzed, "{:?}", event.payload);
                        assert_eq!(event.payload["code"], "approval_declined");
                        assert_eq!(
                            host.store.publications_page("p", None).unwrap().editions,
                            vec![source.clone()]
                        );
                        break;
                    }
                }
            })
            .await
            .unwrap();
        }
        assert_eq!(
            times.load(Ordering::Relaxed),
            if test_decline { 2 } else { 1 }
        );
        let (run, receipt) =
            approved_run.expect("The model requested analysis and completed the chat");
        std::fs::write(&csv, b"reading,condition\n100,new-edition\n").unwrap();
        let latest = publications::import_text(&host.store, "p", "s", &csv).unwrap();
        assert_eq!(latest.version, source.version + 1);
        drop(host);
        let reopened =
            NativeHost::open(&database, crate::native::test_storage_helper(), endpoint).unwrap();
        let terminal = reopened
            .store
            .journal()
            .replay("s", 0)
            .unwrap()
            .into_iter()
            .find(|event| event.run_id == run && event.kind == "run.completed")
            .unwrap();
        assert_eq!(
            terminal.payload["workflowReceipt"]["editions"],
            json!([receipt])
        );
        let (pin, bytes) = reopened
            .store
            .publication("p", &receipt.name, receipt.version)
            .unwrap();
        assert_eq!(pin, receipt);
        let report: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["source"], json!(source));
        assert_eq!(report["runId"], run);
        assert_eq!(report["operatorApproval"], true);
        assert_statistics(&report["result"]);
        if !test_decline {
            println!(
                "real Ollama model {model}; reopened edition {} v{} SHA-256 {}\n{}",
                pin.name, pin.version, pin.sha256, report
            );
        }
    });
}
