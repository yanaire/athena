//! Offline app-server protocol peer. No credentials, model or network.
mod claude_fixture;
use serde_json::{Value, json};
use std::io::{self, BufRead};

fn send(value: Value) {
    println!("{value}");
}
fn done(text: &str) {
    send(
        json!({"method":"item/completed","params":{"threadId":"native-session","item":{"id":"reply","type":"agentMessage","text":text}}}),
    );
    send(
        json!({"method":"turn/completed","params":{"threadId":"native-session","turn":{"id":"turn","status":"completed"}}}),
    );
}
fn request(id: u32, action: &str, input: Value) {
    send(
        json!({"id":id,"method":"item/tool/call","params":{"threadId":"native-session","turnId":"turn",
        "tool":"athena_research","callId":format!("fixture-{id}"),"arguments":{"action":action,"input":input}}}),
    );
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--print") {
        return claude_fixture::run();
    }
    if std::env::args().nth(1).as_deref() != Some("app-server") {
        return;
    }
    for line in io::stdin().lock().lines() {
        let f: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &f["id"];
        let params = &f["params"];
        let reply = |value: Value| send(json!({"id":id,"result":value}));
        match f["method"].as_str() {
            Some("initialize") => reply(json!({"userAgent":"athena-offline"})),
            Some("initialized") => {}
            Some("thread/start" | "thread/resume") => {
                assert!(
                    params["developerInstructions"]
                        .as_str()
                        .unwrap()
                        .contains("athena_research")
                );
                if f["method"] == "thread/start" {
                    assert!(
                        params["dynamicTools"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|v| v["name"] == "athena_research" && v["type"] == "function")
                    );
                } else {
                    assert!(params["dynamicTools"].is_null());
                    assert_eq!(params["threadId"], "native-session");
                }
                reply(json!({"thread":{"id":"native-session"}}));
            }
            Some("turn/start") => {
                reply(json!({"turn":{"id":"turn"}}));
                let text = params["input"][0]["text"].as_str().unwrap();
                if let Some((_, tail)) = text.rsplit_once("이전한 CSV") {
                    let reference = tail.split_whitespace().next().unwrap();
                    assert!(reference.starts_with("CSV-") && reference.len() == 28);
                    request(
                        99,
                        "analyze_csv",
                        json!({"source":reference,"column":"time"}),
                    );
                } else if text.contains("이전 결과") {
                    request(98, "status", json!({}));
                } else if text.contains("필터") {
                    request(97, "rc", json!({"targetHz":1000.0}));
                } else if text.contains("승인 범위") {
                    send(
                        json!({"id":96,"method":"item/tool/call","params":{"tool":"athena_research","threadId":"wrong-thread","turnId":"turn","callId":"wrong","arguments":{"action":"rc","input":{"targetHz":50}}}}),
                    );
                } else {
                    done("일반 대화");
                }
            }
            None if id == 99 => {
                assert_eq!(f["result"]["success"], true);
                let value: Value =
                    serde_json::from_str(f["result"]["contentItems"][0]["text"].as_str().unwrap())
                        .unwrap();
                let stats = &value["measurements"]["statistics"];
                assert_eq!(stats["rowCount"], 10000);
                assert_eq!(stats["statistics"][0]["mean"], 1.5);
                done("기존 자료에서 시간 열 확인");
            }
            None if id == 96 => {
                assert_eq!(f["result"]["success"], false);
                done("다른 대화 차단");
            }
            None if id == 97 => {
                let text = f["result"]["contentItems"][0]["text"].as_str().unwrap();
                if f["result"]["success"] == true {
                    let output: Value = serde_json::from_str(text).unwrap();
                    assert_eq!(output["measurements"]["verified"], true);
                    assert_eq!(output["status"], "completed");
                    assert!(!output["saved"].as_array().unwrap().is_empty());
                    done("회로 시뮬레이션 완료");
                } else {
                    done(if text.contains("declined") {
                        "실행 거절"
                    } else {
                        text
                    });
                }
            }
            None if id == 98 => {
                let text = f["result"]["contentItems"][0]["text"].as_str().unwrap();
                let stored: Value = serde_json::from_str(text).unwrap();
                assert_eq!(stored["status"], "completed");
                assert_eq!(stored["experiments"], 1);
                done("이전 측정 확인");
            }
            _ => panic!("Unexpected fixture frame"),
        }
    }
}
