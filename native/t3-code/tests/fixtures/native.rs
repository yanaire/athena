use super::*;
pub(super) fn muse() {
    assert!(std::env::args().any(|a| a == "--trust-workspace"));
    assert!(!std::env::args().any(|a| a == "--disable-sandbox"));
    let mut active = Value::Null;
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &frame["params"];
        let reply = |v: Value| send(json!({"jsonrpc":"2.0","id":frame["id"],"result":v}));
        if !matches!(frame["method"].as_str(), Some("initialize" | "initialized")) {
            let cmd = uuid::Uuid::parse_str(params["commandId"].as_str().unwrap()).unwrap();
            assert_eq!(cmd.get_version_num(), 7);
        }
        match frame["method"].as_str() {
            Some("initialize") => reply(json!({"schema":{"version":1,"fingerprint":"test"}})),
            Some("initialized") => {}
            Some("session/start" | "session/resume") => {
                assert_eq!(params["permissionProfile"], ":ask-me");
                reply(
                    json!({"session":{"sessionId":params["sessionId"],"modelId":"muse-local","activeTurnId":null}}),
                );
            }
            Some("session/setApprovalMode") => {
                assert_eq!(params["mode"], "promptUnmatched");
                reply(json!({}));
            }
            Some("turn/start") => {
                active = params["commandId"].clone();
                send(
                    json!({"method":"approval/requested","params":{"approvalId":"access","sessionId":params["sessionId"],
                    "turnId":active,"currentRequirementId":{"approvalId":"access","sourceIndex":0},
                    "subject":{"kind":"shell","command":"test"},"availableChoices":[
                    {"decision":"approved","choiceId":"yes","label":"Once","scope":"once"},
                    {"decision":"denied","choiceId":"no","label":"No","scope":"once"}]}}),
                );
                reply(json!({"turnId":active,"commandId":active}));
            }
            Some("approval/decide") => {
                assert_eq!(params["choiceId"], "yes");
                send(
                    json!({"method":"item/started","params":{"item":{"kind":"agentMessage","itemId":"m1","status":"inProgress"}}}),
                );
                send(json!({"method":"item/delta","params":{"itemId":"m1","delta":"okay"}}));
                send(
                    json!({"method":"item/completed","params":{"item":{"kind":"agentMessage","itemId":"m1","status":"completed","text":"okay"}}}),
                );
                send(
                    json!({"method":"turn/completed","params":{"turnId":active,"terminal":"completed","usage":{"inputTokens":10,"outputTokens":2}}}),
                );
                reply(json!({"commandId":params["commandId"]}));
            }
            _ => panic!("unknown Muse request"),
        }
    }
}
pub(super) fn pi() {
    let args = std::env::args().collect::<Vec<_>>();
    assert!(args.iter().any(|a| a == "--no-extensions"));
    assert!(args.iter().any(|a| a == "--no-tools"));
    let path = std::env::current_dir().unwrap().join("fixture-pi.jsonl");
    if let Some(i) = args.iter().position(|a| a == "--session") {
        assert_eq!(std::path::Path::new(&args[i + 1]), path);
    }
    for line in io::stdin().lock().lines() {
        let f: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = |v: Value| {
            send(
                json!({"type":"response","id":f["id"],"command":f["type"],"success":true,"data":v}),
            )
        };
        match f["type"].as_str() {
            Some("get_state") => reply(json!({"sessionFile":path,"isStreaming":false})),
            Some("get_available_models") => {
                reply(json!({"models":[{"id":"test-model","name":"Test","provider":"local"}]}))
            }
            Some("set_model") => {
                assert_eq!(f["modelId"], "test-model");
                assert_eq!(f["provider"], "local");
                reply(json!({}));
            }
            Some("prompt") => {
                reply(json!({}));
                send(
                    json!({"type":"extension_ui_request","id":"permission","method":"confirm","title":"Test"}),
                );
            }
            Some("extension_ui_response") => {
                assert_eq!(f["confirmed"], true);
                send(
                    json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"okay"}}),
                );
                send(
                    json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"okay"}],"usage":{"input":10,"output":2}}}),
                );
                send(json!({"type":"agent_end","willRetry":false}));
            }
            _ => panic!("unknown Pi request"),
        }
    }
}

pub(super) fn codex() {
    for line in io::stdin().lock().lines() {
        let f: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = |v: Value| send(json!({"id":f["id"],"result":v}));
        let p = &f["params"];
        let done = |text: &str| {
            send(
                json!({"method":"item/completed","params":{"threadId":"c","item":{"id":"a","type":"agentMessage","text":text}}}),
            );
            send(
                json!({"method":"turn/completed","params":{"threadId":"c","turn":{"id":"t","status":"completed"}}}),
            );
        };
        match f["method"].as_str() {
            Some("initialize") => reply(json!({})),
            Some("initialized") => {}
            Some("thread/start" | "thread/resume") => reply(json!({"thread":{"id":"c"}})),
            Some("turn/start") => {
                reply(json!({"turn":{"id":"t"}}));
                let text = p["input"][0]["text"].as_str().unwrap();
                if text == "wait" {
                    send(
                        json!({"method":"turn/plan/updated","params":{"threadId":"c","plan":[{"step":"Wait","status":"inProgress"}]}}),
                    );
                    send(
                        json!({"method":"item/plan/delta","params":{"threadId":"c","itemId":"p","delta":"Start"}}),
                    );
                    send(
                        json!({"method":"item/completed","params":{"threadId":"c","item":{"id":"p","type":"plan","text":"Start here"}}}),
                    );
                    send(
                        json!({"method":"item/started","params":{"threadId":"c","item":{"id":"cmd","type":"commandExecution","command":"test"}}}),
                    );
                    send(
                        json!({"method":"item/commandExecution/outputDelta","params":{"threadId":"c","itemId":"cmd","delta":"out"}}),
                    );
                    send(
                        json!({"method":"item/completed","params":{"threadId":"c","item":{"id":"cmd","type":"commandExecution","command":"test","exitCode":0}}}),
                    );
                } else {
                    done(&format!("sent {text}"));
                }
            }
            Some("turn/steer") => {
                assert_eq!(p["threadId"], "c");
                assert_eq!(p["expectedTurnId"], "t");
                if p["input"][0]["text"] == "reject" {
                    send(json!({"id":f["id"],"error":{"code":1,"message":"too late"}}));
                    done("too late");
                } else {
                    assert_eq!(p["input"][0]["text"], "change");
                    reply(json!({"turnId":"t"}));
                    done("steered");
                }
            }
            _ => panic!("unexpected Codex frame"),
        }
    }
}
