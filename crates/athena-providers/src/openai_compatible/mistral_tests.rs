use super::*;
use crate::vendor_fixture::{event, fixture, history, model, response};
use athena_core::ToolCall;

const PRESET: ChatCompletionsPreset = ChatCompletionsPreset::Mistral;

#[test]
fn mistral_uses_documented_vision_models_and_string_image_urls() {
    let provider = OpenAiCompatible::for_preset(PRESET, None, Some("test-key")).unwrap();
    assert!(
        provider
            .capabilities("mistral-large-4-0")
            .unwrap()
            .adapter
            .image_input
    );
    assert!(
        !provider
            .capabilities("mistral-large-2407")
            .unwrap()
            .adapter
            .image_input
    );
    assert!(
        !provider
            .capabilities("unknown-mistral")
            .unwrap()
            .adapter
            .image_input
    );
    let image = crate::vendor_fixture::image();
    let message = wire_message(
        &Message::text(Role::User, ""),
        std::slice::from_ref(&image),
        Some(&mut crate::mistral::ToolIds::default()),
    )
    .unwrap();
    assert_eq!(
        message["content"],
        json!([{"type":"image_url","image_url":image.to_data_url()}])
    );
}

#[test]
fn mistral_key_is_sensitive_and_fixed_to_the_official_https_origin() {
    let provider = OpenAiCompatible::for_preset(PRESET, None, Some("test-key")).unwrap();
    assert_eq!(provider.id(), "mistral");
    for (method, path) in [(Method::GET, "models"), (Method::POST, "chat/completions")] {
        let request = provider.request(method, path).unwrap().build().unwrap();
        assert_eq!(
            request.url().as_str(),
            format!("https://api.mistral.ai/v1/{path}")
        );
        let auth = &request.headers()[header::AUTHORIZATION];
        assert_eq!(auth, "Bearer test-key");
        assert!(auth.is_sensitive());
    }
    for override_url in ["https://another.example/v1/", "http://127.0.0.1:8000/"] {
        assert_eq!(
            OpenAiCompatible::for_preset(PRESET, Some(override_url), Some("test-key"))
                .err()
                .unwrap()
                .code,
            "invalid_endpoint"
        );
    }
    for missing_or_invalid in [None, Some(""), Some("invalid\r\nheader")] {
        assert_eq!(
            OpenAiCompatible::for_preset(PRESET, None, missing_or_invalid)
                .err()
                .unwrap()
                .code,
            "invalid_credentials"
        );
    }
}

fn chunk(delta: Value, finish: Option<&str>) -> Value {
    json!({"id":"completion-fixture","object":"chat.completion.chunk","model":"mistral-fixture","created":1,
        "choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
}

fn stream(frames: &[Value]) -> String {
    let mut body: String = frames.iter().cloned().map(event).collect();
    body.push_str("data: [DONE]\r\n\r\n");
    body
}

fn local_transport(loopback: &str) -> OpenAiCompatible {
    // Change transport only inside this fixture. Public construction pins credential
    // and origin together and has no loopback override for Mistral.
    let mut provider = OpenAiCompatible::for_preset(PRESET, None, Some("fixture-token")).unwrap();
    provider.base = Url::parse(&format!("{loopback}v1/")).unwrap();
    provider
}

#[tokio::test]
async fn mistral_lists_chat_models_streams_text_and_correlates_multiple_tools() {
    let models = json!({"object":"list","data":[
        {"id":"embed","capabilities":{"embedding":true,"completion_chat":false}},
        {"id":"mistral-fixture","capabilities":{"completion_chat":true,"function_calling":true}},
        {"id":"capabilities-missing"},{"id":"other","capabilities":{"vision":true}},
        {"id":"mistral-fixture","capabilities":{"completion_chat":true}}
    ]});
    let mut tool_finish = chunk(json!({}), Some("tool_calls"));
    tool_finish["usage"] = json!({"prompt_tokens":12,"completion_tokens":8,"total_tokens":20});
    let mut text_finish = chunk(
        json!({"content":[
            {"type":"thinking","thinking":[{"type":"text","text":"hidden evaluation"}]},
            {"type":"text","text":" and six."}
        ]}),
        Some("stop"),
    );
    text_finish["usage"] = json!({"prompt_tokens":23,"completion_tokens":5,"total_tokens":28});
    let (loopback, server) = fixture(vec![
        response("200 OK", "application/json", models.to_string()),
        response(
            "200 OK",
            "text/event-stream",
            stream(&[
                chunk(
                    json!({"role":"assistant","tool_calls":[{"id":"A4kM7qeP1","type":"function",
                "function":{"name":"double","arguments":"{\"value\":"}}]}),
                    None,
                ),
                chunk(
                    json!({"tool_calls":[{"function":{"arguments":"2}"}}]}),
                    None,
                ),
                chunk(
                    json!({"tool_calls":[{"index":1,"id":"B28nXkL40","type":"function",
                "function":{"name":"double","arguments":{"value":3}}}]}),
                    None,
                ),
                tool_finish,
            ]),
        ),
        response(
            "200 OK",
            "text/event-stream",
            stream(&[
                chunk(json!({"role":"assistant","content":"Four"}), None),
                text_finish,
            ]),
        ),
    ]);
    let provider = local_transport(&loopback);
    assert_eq!(provider.models().await.unwrap(), ["mistral-fixture"]);
    let mut request = model("mistral-fixture");
    history(
        &mut request,
        ToolCall {
            id: "prior-adapter-call".into(),
            name: "double".into(),
            arguments: json!({"value":1}),
        },
    );
    let first = provider.stream(&request, &mut |_| Ok(())).await.unwrap();
    assert_eq!(first.usage.input_tokens, Some(12));
    assert_eq!(first.usage.output_tokens, Some(8));
    assert_eq!(first.tool_calls.len(), 2);
    let mut assistant = Message::text(Role::Assistant, "");
    assistant.tool_calls = first.tool_calls;
    assert_eq!(assistant.tool_calls[0].arguments, json!({"value":2}));
    assert_eq!(assistant.tool_calls[1].arguments, json!({"value":3}));
    let mut outputs = Vec::new();
    for (call, value) in assistant.tool_calls.iter().zip([4, 6]) {
        let mut result = Message::text(Role::Tool, json!({"value":value}).to_string());
        result.tool_name = Some(call.name.clone());
        result.tool_call_id = Some(call.id.clone());
        outputs.push(result);
    }
    request.messages.push(assistant);
    request.messages.extend(outputs);
    let mut text = String::new();
    let second = provider
        .stream(&request, &mut |ModelDelta::Text(piece)| {
            text.push_str(&piece);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(text, "Four and six.");
    assert!(second.tool_calls.is_empty());
    assert_eq!(second.usage.input_tokens, Some(23));
    assert_eq!(second.usage.output_tokens, Some(5));

    let requests = server.join().unwrap();
    assert_eq!(requests[0].line, "GET /v1/models HTTP/1.1");
    for req in &requests {
        assert_eq!(req.headers["authorization"], "Bearer fixture-token");
    }
    for req in &requests[1..] {
        assert_eq!(req.line, "POST /v1/chat/completions HTTP/1.1");
        assert_eq!(req.body["stream"], true);
        assert!(req.body.get("stream_options").is_none());
    }
    let messages = &requests[2].body["messages"];
    let mapped = messages[2]["tool_calls"][0]["id"].as_str().unwrap();
    assert_eq!(mapped.len(), 9);
    assert!(mapped.bytes().all(|b| b.is_ascii_alphanumeric()));
    assert_eq!(messages[3]["tool_call_id"], mapped);
    assert_eq!(messages[3]["name"], "double");
    assert_eq!(
        requests[1].body["messages"][2]["tool_calls"][0]["id"],
        mapped
    );
    for (index, expected) in ["A4kM7qeP1", "B28nXkL40"].into_iter().enumerate() {
        assert_eq!(messages[4]["tool_calls"][index]["id"], expected);
        assert_eq!(messages[5 + index]["tool_call_id"], expected);
        assert_eq!(messages[5 + index]["name"], "double");
    }
}

#[tokio::test]
async fn mistral_refuses_an_unindexed_continuation_after_parallel_calls() {
    let frame = chunk(
        json!({"tool_calls":[
            {"index":0,"id":"a12345678","function":{"name":"first","arguments":"{}"}},
            {"index":1,"id":"b12345678","function":{"name":"second","arguments":"{}"}}
        ]}),
        None,
    );
    let ambiguous = chunk(json!({"tool_calls":[{"function":{"arguments":" "}}]}), None);
    let body = stream(&[frame, ambiguous, chunk(json!({}), Some("tool_calls"))]);
    let (loopback, server) = fixture(vec![response("200 OK", "text/event-stream", body)]);
    let error = local_transport(&loopback)
        .stream(&model("mistral-fixture"), &mut |_| Ok(()))
        .await
        .unwrap_err();
    assert_eq!(error.code, "provider_protocol");
    server.join().unwrap();
}
