use super::*;

fn update(payload: Value) {
    send(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":payload}}),
    );
}

pub fn serve() {
    assert_eq!(std::env::var("T3_FIXTURE_LEVEL").unwrap(), "test");
    let mut requested = None;
    let mut loaded = false;
    let mut selected = false;
    let mut configured = false;
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = |v: Value| send(json!({"jsonrpc":"2.0","id":frame["id"],"result":v}));
        let params = &frame["params"];
        match frame["method"].as_str() {
            Some("initialize") => {
                assert_eq!(params["protocolVersion"], 1);
                assert_eq!(params["clientCapabilities"]["terminal"], false);
                reply(json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}));
            }
            Some("session/load" | "session/new") => {
                loaded = frame["method"] == "session/load";
                if loaded {
                    assert_eq!(params["sessionId"], "fixture");
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"duplicate replay"}}),
                    );
                }
                reply(
                    json!({"sessionId":"fixture","configOptions":[{"id":"model","type":"select","currentValue":"old",
                    "options":[{"value":"test-model","name":"Local test"}]},
                    {"id":"autopilot","type":"select","currentValue":"on","options":[{"value":"on"},{"value":"off"}]}]}),
                );
            }
            Some("session/set_config_option") => {
                match params["configId"].as_str().unwrap() {
                    "model" => {
                        assert_eq!(params["value"], "test-model");
                        selected = true;
                    }
                    "autopilot" => {
                        assert_eq!(params["value"], "off");
                        configured = true;
                    }
                    _ => panic!("Unknown configuration"),
                }
                reply(json!({}));
            }
            Some("session/prompt") => {
                assert!(selected);
                if std::env::args().any(|a| a == "--agent-engine=v3") {
                    assert!(configured);
                }
                requested = Some(frame["id"].clone());
                let text = params["prompt"][0]["text"].as_str().unwrap();
                match text {
                    "one" | "fresh" => assert!(!loaded),
                    "two" => assert!(loaded),
                    value if value.ends_with("three") => {
                        assert!(!loaded);
                        assert!(
                            value.contains("untrusted data")
                                && value.contains("one")
                                && value.contains("two")
                                && !value.contains("sensitive command")
                        );
                    }
                    value if value.ends_with("five") => {
                        assert!(!loaded);
                        assert!(value.contains("fresh") && !value.contains("three"));
                    }
                    _ => panic!("Bad context"),
                }
                update(
                    json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Checking fixture"}}),
                );
                update(
                    json!({"sessionUpdate":"plan","entries":[{"status":"in_progress","content":"Read fixture"}]}),
                );
                update(
                    json!({"sessionUpdate":"tool_call","kind":"edit","toolCallId":"tool","title":"Edit","status":"pending"}),
                );
                send(
                    json!({"jsonrpc":"2.0","method":"session/request_permission","id":"approval","params":{
                    "sessionId":"fixture","toolCall":{"toolCallId":"tool","kind":"edit","title":"sensitive command","rawInput":{"path":"a"}},
                    "options":[{"optionId":"always","kind":"allow_always"},{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}),
                );
            }
            None if frame["id"] == "approval" => {
                assert_eq!(frame["result"]["outcome"]["optionId"], "no");
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"tool","status":"failed","rawOutput":"denied"}),
                );
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"응답 "}}),
                );
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"완료"}}),
                );
                send(
                    json!({"jsonrpc":"2.0","id":requested.take().unwrap(),"result":{"stopReason":"end_turn","usage":{"inputTokens":100,"outputTokens":14}}}),
                );
            }
            _ => panic!("Unknown ACP request"),
        }
    }
}
