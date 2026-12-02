use std::collections::{HashMap, HashSet, VecDeque};

use async_trait::async_trait;
use athena_core::{
    public_text::PublicText, EngineError, ImagePart, ModelDelta, ModelRequest, Provider,
    ProviderRunState, Role, ToolCall, TurnEnd, Usage,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    image::{self, ImageRequest},
    reasoning,
    secret::{self, Output},
    vendor::{check_model, emit_text, invalid_request, invalid_stream, stream_error, Vendor},
    CompatibleCapabilities, ReasoningEffort,
};

pub(crate) const ORIGIN: &str = "https://generativelanguage.googleapis.com/";
const MAX_CALLS: usize = 64;
const MAX_SIGNATURE: usize = 64 << 10;
const MAX_CACHE_BYTES: usize = 2 << 20;

#[derive(Clone)]
pub struct Gemini {
    vendor: Vendor,
    pub(crate) reasoning: Option<(String, ReasoningEffort)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    models: Vec<Model>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    name: String,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
    input_token_limit: Option<u64>,
    thinking: Option<bool>,
}

impl Gemini {
    pub fn new(api_key: &str) -> Result<Self, EngineError> {
        Self::connect(ORIGIN, api_key)
    }

    fn connect(origin: &str, api_key: &str) -> Result<Self, EngineError> {
        Ok(Self {
            reasoning: None,
            vendor: Vendor::new("Gemini", origin, "x-goog-api-key", api_key, None)?,
        })
    }

    async fn catalog(&self) -> Result<Vec<Model>, EngineError> {
        let catalog: Catalog = self.vendor.metadata("v1beta/models?pageSize=1000").await?;
        if catalog
            .next_page_token
            .is_some_and(|token| !token.is_empty())
        {
            return Err(EngineError::new(
                "provider_limit",
                "Gemini catalog needs more than one bounded page.",
            ));
        }
        let mut names: Vec<_> = catalog
            .models
            .into_iter()
            .filter(|model| {
                model
                    .supported_generation_methods
                    .iter()
                    .any(|method| method == "generateContent")
            })
            .filter(|entry| {
                model_name(&entry.name).is_ok()
                    && !secret::contains(&entry.name, self.vendor.token())
            })
            .collect();
        names.sort_by(|a, b| a.name.cmp(&b.name));
        names.dedup_by(|a, b| a.name == b.name);
        Ok(names)
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        Ok(self
            .catalog()
            .await?
            .into_iter()
            .map(|entry| entry.name)
            .collect())
    }

    pub(crate) async fn discover_models(
        &self,
    ) -> Result<Vec<(String, CompatibleCapabilities)>, EngineError> {
        self.catalog()
            .await?
            .into_iter()
            .map(|entry| Ok((entry.name.clone(), self.model_capabilities(&entry)?)))
            .collect()
    }

    pub(crate) async fn negotiated_capabilities(
        &self,
        model: &str,
    ) -> Result<CompatibleCapabilities, EngineError> {
        let baseline = self.capabilities(model)?;
        match self
            .catalog()
            .await?
            .into_iter()
            .find(|entry| entry.name == model)
        {
            Some(entry) => self.model_capabilities(&entry),
            None => Ok(baseline),
        }
    }

    fn model_capabilities(&self, entry: &Model) -> Result<CompatibleCapabilities, EngineError> {
        let mut caps = self.capabilities(&entry.name)?;
        caps.adapter.model_context_window = entry.input_token_limit.filter(|limit| *limit > 0);
        if entry.thinking == Some(false) {
            caps.adapter.set_reasoning_efforts(vec![]);
        }
        Ok(caps)
    }

    pub fn capabilities(&self, model: &str) -> Result<CompatibleCapabilities, EngineError> {
        use ReasoningEffort::*;
        let name = model_name(model)?;
        secret::check(model, self.vendor.token())?;
        let mut caps = CompatibleCapabilities::text_tools(model);
        // https://aistudio.google.com/docs/thinking#thinking-levels
        let levels: &[ReasoningEffort] = match name {
            "gemini-4-neon" | "gemini-4-hydrogen" => &[Low, Medium, High, Xhigh],
            "gemini-4-carbon"
            | "gemini-4-argon"
            | "gemini-3.8-flash"
            | "gemini-3.1-pro-preview"
            | "gemini-2.5-pro" => &[Low, Medium, High],
            "gemini-3.6-flash"
            | "gemini-3.5-flash-lite"
            | "gemini-3.1-flash-lite"
            | "gemini-3-flash-preview" => &[Minimal, Low, Medium, High],
            "gemini-3-pro-preview" => &[Low, High],
            "gemini-2.5-flash" | "gemini-2.5-flash-lite" => &[Off, Low, Medium, High],
            _ => return Ok(caps),
        };
        caps.attest_tools(true);
        // https://aistudio.google.com/docs/models
        caps.attest_image_input();
        caps.adapter.set_reasoning_efforts(levels.to_vec());
        Ok(caps)
    }
}

fn thinking_config(model: &str, effort: ReasoningEffort) -> Value {
    if matches!(
        model,
        "gemini-2.5-pro" | "gemini-2.5-flash" | "gemini-2.5-flash-lite"
    ) {
        let budget = match effort {
            ReasoningEffort::Off => 0,
            ReasoningEffort::Low => 512,
            ReasoningEffort::Medium => 2048,
            ReasoningEffort::High => 4096,
            _ => unreachable!(),
        };
        json!({"thinkingBudget":budget})
    } else {
        json!({"thinkingLevel":effort.as_str().to_ascii_uppercase()})
    }
}

fn model_name(model: &str) -> Result<&str, EngineError> {
    let name = model.strip_prefix("models/").unwrap_or(model);
    check_model(name)?;
    Ok(name)
}

#[derive(Default)]
struct Continuations {
    bytes: usize,
    turns: VecDeque<PrivateTurn>,
}

struct PrivateTurn {
    model: String,
    prefix: [u8; 32],
    calls: Vec<ToolCall>,
    assistant_text: String,
    entries: Vec<Continuation>,
    bytes: usize,
}

struct Continuation {
    id: String,
    wire_id: Option<String>,
    signature: Option<String>,
}

impl Continuation {
    fn check(&self, token: Option<&str>) -> Result<(), EngineError> {
        for value in [self.wire_id.as_deref(), self.signature.as_deref()]
            .into_iter()
            .flatten()
        {
            secret::check(value, token)?;
        }
        Ok(())
    }

    fn size(&self) -> usize {
        self.id.len()
            + self.wire_id.as_ref().map_or(0, String::len)
            + self.signature.as_ref().map_or(0, String::len)
    }
}

impl Continuations {
    fn record(
        &mut self,
        request: &ImageRequest<'_>,
        calls: &[ToolCall],
        assistant_text: String,
        entries: Vec<Continuation>,
    ) -> Result<(), EngineError> {
        let public =
            serde_json::to_vec(&(&request.model, &request.messages, calls, &assistant_text))
                .map_err(|_| invalid_stream())?;
        let bytes = public.len() + entries.iter().map(Continuation::size).sum::<usize>();
        if bytes > MAX_CACHE_BYTES {
            return Err(EngineError::new(
                "provider_limit",
                "Gemini continuation exceeded its private byte limit.",
            ));
        }
        self.bytes += bytes;
        self.turns.push_back(PrivateTurn {
            model: request.model.clone(),
            prefix: request.prefix_fingerprint(request.messages.len())?,
            calls: calls.to_vec(),
            assistant_text,
            entries,
            bytes,
        });
        while self.turns.len() > MAX_CALLS || self.bytes > MAX_CACHE_BYTES {
            if let Some(old) = self.turns.pop_front() {
                self.bytes -= old.bytes;
            }
        }
        Ok(())
    }
}

fn push_parts(messages: &mut Vec<Value>, role: &str, parts: Vec<Value>) {
    if let Some(last) = messages
        .last_mut()
        .filter(|message| message["role"] == role)
    {
        last["parts"].as_array_mut().unwrap().extend(parts);
    } else {
        messages.push(json!({"role":role,"parts":parts}));
    }
}

fn request_body(
    request: &ImageRequest<'_>,
    continuations: &Continuations,
    token: Option<&str>,
) -> Result<Value, EngineError> {
    let mut messages = Vec::new();
    let mut system = Vec::new();
    let mut calls = HashMap::<&str, (&str, Option<&str>)>::new();
    for (index, message) in request.messages.iter().enumerate() {
        let images = request.parts(index);
        if message.role == Role::System {
            system.push(json!({"text":message.content}));
            continue;
        }
        let mut parts = Vec::new();
        let role = match message.role {
            Role::Tool => {
                let id = message
                    .tool_call_id
                    .as_deref()
                    .ok_or_else(invalid_request)?;
                let (name, wire_id) = calls.remove(id).ok_or_else(invalid_request)?;
                if message
                    .tool_name
                    .as_deref()
                    .is_some_and(|value| value != name)
                {
                    return Err(invalid_request());
                }
                let result = serde_json::from_str::<Value>(&message.content)
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({"result":message.content}));
                let mut response = json!({"name":name,"response":result});
                if let Some(wire_id) = wire_id {
                    response["id"] = json!(wire_id);
                }
                parts.push(json!({"functionResponse":response}));
                "user"
            }
            Role::Assistant => {
                if !message.content.is_empty() {
                    parts.push(json!({"text":message.content}));
                }
                let continued = if message.tool_calls.is_empty() {
                    None
                } else {
                    let prefix = request.prefix_fingerprint(index)?;
                    continuations.turns.iter().rev().find(|turn| {
                        turn.model == request.model
                            && turn.prefix == prefix
                            && turn.calls == message.tool_calls
                            && turn.assistant_text == message.content
                    })
                };
                if let Some(continued) = continued {
                    for entry in &continued.entries {
                        entry.check(token)?;
                    }
                }
                for call in &message.tool_calls {
                    let entry = continued
                        .and_then(|turn| turn.entries.iter().find(|entry| entry.id == call.id));
                    let wire_id = entry.and_then(|entry| entry.wire_id.as_deref());
                    if !call.arguments.is_object()
                        || calls.insert(&call.id, (&call.name, wire_id)).is_some()
                    {
                        return Err(invalid_request());
                    }
                    let mut part = json!({"functionCall":{"name":call.name,"args":call.arguments}});
                    if let Some(wire_id) = wire_id {
                        part["functionCall"]["id"] = json!(wire_id);
                    }
                    if let Some(signature) = entry.and_then(|entry| entry.signature.as_deref()) {
                        part["thoughtSignature"] = json!(signature);
                    }
                    parts.push(part);
                }
                "model"
            }
            Role::User => {
                if !message.content.is_empty() || images.is_empty() {
                    parts.push(json!({"text":message.content}));
                }
                parts.extend(images.iter().map(|image| {
                    json!({"inlineData":{"mimeType":image.mime_type,"data":image.base64_data()}})
                }));
                "user"
            }
            Role::System => unreachable!(),
        };
        if !parts.is_empty() {
            push_parts(&mut messages, role, parts);
        }
    }
    if !calls.is_empty() {
        return Err(invalid_request());
    }
    let mut body = json!({"contents":messages,"generationConfig":{"maxOutputTokens":8192}});
    if !system.is_empty() {
        body["systemInstruction"] = json!({"parts":system});
    }
    if !request.tools.is_empty() {
        let declarations: Vec<_> = request.tools.iter().map(|tool| json!({
            "name":tool.name,"description":tool.description,"parametersJsonSchema":tool.parameters
        })).collect();
        body["tools"] = json!([{"functionDeclarations":declarations}]);
    }
    Ok(body)
}

#[async_trait]
impl Provider for Gemini {
    fn id(&self) -> &str {
        "gemini"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.stream_in_run(request, &mut ProviderRunState::default(), emit)
            .await
    }

    async fn stream_in_run(
        &self,
        request: &ModelRequest,
        state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.stream_with_images_in_run(request, &[], state, emit)
            .await
    }

    async fn stream_with_images_in_run(
        &self,
        request: &ModelRequest,
        images: &[ImagePart],
        state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        let model = model_name(&request.model)?;
        secret::check(model, self.vendor.token())?;
        let request = &ImageRequest::new(request, images)?;
        if !images.is_empty() && !self.capabilities(&request.model)?.adapter.image_input {
            return Err(image::unsupported());
        }
        let history = state.state::<Continuations>()?;
        let token = self.vendor.token();
        let mut body = request_body(request, history, token)?;
        if let Some(effort) = reasoning::for_model(&self.reasoning, &request.model) {
            body["generationConfig"]["thinkingConfig"] = thinking_config(model, effort);
        }
        let mut text = String::new();
        let mut filter = PublicText::default();
        let mut output = Output::new(token, images);
        let mut events = Events::default();
        self.vendor
            .sse(
                &format!("v1beta/models/{model}:streamGenerateContent?alt=sse"),
                &body,
                images,
                |bytes| {
                    events.accept(bytes, &mut |ModelDelta::Text(fragment)| {
                        text.push_str(&filter.push(&fragment));
                        output.text(fragment, emit)
                    })?;
                    // Gemini may append usage metadata after the candidate finish reason.
                    Ok(false)
                },
            )
            .await?;
        let (turn, continued) = events.finish()?;
        for entry in &continued {
            for value in [entry.wire_id.as_deref(), entry.signature.as_deref()]
                .into_iter()
                .flatten()
            {
                output.check(value)?;
            }
        }
        output.finish(&turn, emit)?;
        if !continued.is_empty() {
            history.record(request, &turn.tool_calls, text, continued)?;
        }
        Ok(turn)
    }
}

#[derive(Default)]
struct Events {
    calls: Vec<ToolCall>,
    continued: Vec<Continuation>,
    upstream_ids: HashSet<String>,
    usage: Usage,
    stop_reason: Option<String>,
}

fn bounded_optional(value: &Value, length: usize) -> Result<Option<String>, EngineError> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_str()
        .filter(|text| {
            !text.is_empty() && text.len() <= length && !text.chars().any(char::is_control)
        })
        .map(|text| Some(text.to_owned()))
        .ok_or_else(invalid_stream)
}

impl Events {
    fn accept(
        &mut self,
        bytes: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        let frame: Value = serde_json::from_slice(bytes).map_err(|_| invalid_stream())?;
        if frame.get("error").is_some() {
            return Err(stream_error(frame["error"]["status"].as_str()));
        }
        if frame["promptFeedback"]["blockReason"]
            .as_str()
            .is_some_and(|value| value != "BLOCK_REASON_UNSPECIFIED")
        {
            return Err(EngineError::new(
                "provider_rejected",
                "Gemini blocked the prompt.",
            ));
        }
        let usage = &frame["usageMetadata"];
        if let Some(input) = usage["promptTokenCount"].as_u64() {
            self.usage.input_tokens = Some(
                input
                    .checked_add(usage["toolUsePromptTokenCount"].as_u64().unwrap_or(0))
                    .ok_or_else(invalid_stream)?,
            );
        }
        let candidates_tokens = usage["candidatesTokenCount"].as_u64();
        let thought_tokens = usage["thoughtsTokenCount"].as_u64();
        if candidates_tokens.is_some() || thought_tokens.is_some() {
            self.usage.output_tokens = Some(
                candidates_tokens
                    .unwrap_or(0)
                    .checked_add(thought_tokens.unwrap_or(0))
                    .ok_or_else(invalid_stream)?,
            );
        }
        if let Some(candidates) = frame.get("candidates") {
            let candidates = candidates.as_array().ok_or_else(invalid_stream)?;
            if candidates.len() > 1 {
                return Err(invalid_stream());
            }
            if let Some(candidate) = candidates.first() {
                self.candidate(candidate, emit)?;
            }
        }
        Ok(())
    }

    fn candidate(
        &mut self,
        candidate: &Value,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        if self.stop_reason.is_some() || candidate["index"].as_u64().unwrap_or(0) != 0 {
            return Err(invalid_stream());
        }
        let content = &candidate["content"];
        if content["role"].as_str().is_some_and(|role| role != "model") {
            return Err(invalid_stream());
        }
        if let Some(parts) = content.get("parts") {
            for part in parts.as_array().ok_or_else(invalid_stream)? {
                if part["thought"] == true {
                    continue;
                }
                if let Some(text) = part.get("text") {
                    emit_text(text, emit)?;
                }
                if let Some(call) = part.get("functionCall") {
                    self.function_call(part, call)?;
                }
            }
        }
        if let Some(reason) = candidate["finishReason"]
            .as_str()
            .filter(|reason| *reason != "FINISH_REASON_UNSPECIFIED")
        {
            self.stop_reason = Some(reason.into());
        }
        Ok(())
    }

    fn function_call(&mut self, part: &Value, call: &Value) -> Result<(), EngineError> {
        if self.calls.len() >= MAX_CALLS
            || call.get("partialArgs").is_some()
            || call["willContinue"] == true
        {
            return Err(EngineError::new(
                "unsupported_capability",
                "Gemini returned an unsupported or oversized partial tool call.",
            ));
        }
        let name = bounded_optional(&call["name"], 128)?.ok_or_else(invalid_stream)?;
        let arguments = call.get("args").cloned().unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Err(invalid_stream());
        }
        let wire_id = bounded_optional(&call["id"], 128)?;
        if let Some(wire_id) = &wire_id {
            if !self.upstream_ids.insert(wire_id.clone()) {
                return Err(invalid_stream());
            }
        }
        let signature = bounded_optional(&part["thoughtSignature"], MAX_SIGNATURE)?;
        let id = format!("gemini-{}", Uuid::new_v4());
        if signature.is_some() || wire_id.is_some() {
            self.continued.push(Continuation {
                id: id.clone(),
                wire_id,
                signature,
            });
        }
        self.calls.push(ToolCall {
            id,
            name,
            arguments,
        });
        Ok(())
    }

    fn finish(self) -> Result<(TurnEnd, Vec<Continuation>), EngineError> {
        match self.stop_reason.as_deref() {
            Some("STOP") => {}
            Some("MAX_TOKENS") => {
                return Err(EngineError::new(
                    "provider_limit",
                    "Gemini reached its generation limit.",
                ))
            }
            Some(
                "SAFETY"
                | "RECITATION"
                | "BLOCKLIST"
                | "PROHIBITED_CONTENT"
                | "SPII"
                | "IMAGE_SAFETY"
                | "IMAGE_PROHIBITED_CONTENT",
            ) => {
                return Err(EngineError::new(
                    "provider_rejected",
                    "Gemini filtered the response.",
                ));
            }
            _ => return Err(invalid_stream()),
        }
        Ok((
            TurnEnd {
                tool_calls: self.calls,
                usage: self.usage,
            },
            self.continued,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_fixture::{event, fixture, history, model, response};

    #[tokio::test]
    async fn sends_inline_image_data_through_configured_adapter() {
        let stream = event(
            json!({"candidates":[{"content":{"role":"model","parts":[{"text":"Four."}]},"finishReason":"STOP"}]}),
        );
        let (origin, server) = fixture(vec![response("200 OK", "text/event-stream", stream)]);
        let configured =
            crate::ConfiguredProvider::Gemini(Gemini::connect(&origin, "fixture-token").unwrap());
        assert!(configured
            .capabilities("models/gemini-3.8-flash")
            .await
            .unwrap()
            .model_image_input_verified());
        assert!(!configured
            .capabilities("models/gemini-embedding-001")
            .await
            .unwrap()
            .model_image_input_verified());
        let adapter = configured.adapter();
        let image = crate::vendor_fixture::image();
        let unsupported = adapter
            .stream_with_images(
                &model("models/gemini-embedding-001"),
                std::slice::from_ref(&image),
                &mut |_| Ok(()),
            )
            .await
            .unwrap_err();
        assert_eq!(unsupported.code, "unsupported_capability");
        adapter
            .stream_with_images(
                &model("models/gemini-3.8-flash"),
                std::slice::from_ref(&image),
                &mut |_| Ok(()),
            )
            .await
            .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(
            requests[0].body["contents"][0]["parts"],
            json!([
                {"text":"What is twice two?"},
                {"inlineData":{"mimeType":image.mime_type,"data":image.base64_data()}}
            ])
        );
    }

    #[tokio::test]
    async fn roundtrips_gemini_tool_and_signature_on_its_official_wire_shape() {
        let first = [
            event(json!({"candidates":[{"content":{"role":"model","parts":[
                {"thought":true,"text":"private thought"},
                {"text":"Checking."}
            ]}}]})),
            event(json!({"candidates":[{"content":{"role":"model","parts":[
                {"functionCall":{"name":"double","args":{"value":2},"id":"vendor-call"},"thoughtSignature":"opaque"}
            ]},"finishReason":"STOP"}]})),
            event(json!({"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":3,"thoughtsTokenCount":2}})),
        ].concat();
        let second = event(
            json!({"candidates":[{"content":{"role":"model","parts":[{"text":"Four."}]},"finishReason":"STOP"}]}),
        );
        let (origin, server) = fixture(vec![
            response("200 OK", "application/json", json!({"models":[
                {"name":"models/gemini-3.8-flash","supportedGenerationMethods":["generateContent"]},
                {"name":"models/embedding-fixture","supportedGenerationMethods":["embedContent"]}
            ]}).to_string()),
            response("200 OK", "text/event-stream", first),
            response("200 OK", "text/event-stream", second),
        ]);
        let mut configured = crate::ConfiguredProvider::Gemini(
            Gemini::connect(&origin, "synthetic-fixture").unwrap(),
        );
        configured
            .configure_reasoning("models/gemini-3.8-flash", Some(ReasoningEffort::Medium))
            .await
            .unwrap();
        let gemini = configured.adapter();
        let mut request = model("models/gemini-3.8-flash");
        let mut state = ProviderRunState::default();
        let mut public = Vec::new();
        let turn = gemini
            .stream_in_run(&request, &mut state, &mut |ModelDelta::Text(fragment)| {
                public.push(fragment);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(
            turn.usage,
            Usage {
                input_tokens: Some(10),
                output_tokens: Some(5)
            }
        );
        let call = turn.tool_calls.into_iter().next().unwrap();
        assert_eq!(call.arguments, json!({"value":2}));
        assert!(call.id.starts_with("gemini-"));
        history(&mut request, call);
        assert!(!serde_json::to_string(&request.messages)
            .unwrap()
            .contains("opaque"));
        gemini
            .stream_in_run(&request, &mut state, &mut |ModelDelta::Text(fragment)| {
                public.push(fragment);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(public, ["Checking.", "Four."]);
        let requests = server.join().unwrap();
        assert!(requests
            .iter()
            .all(|r| r.headers["x-goog-api-key"] == "synthetic-fixture"));
        assert_eq!(
            requests[0].line,
            "GET /v1beta/models?pageSize=1000 HTTP/1.1"
        );
        assert_eq!(
            requests[1].line,
            "POST /v1beta/models/gemini-3.8-flash:streamGenerateContent?alt=sse HTTP/1.1"
        );
        assert_eq!(
            requests[1].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "MEDIUM"
        );
        assert_eq!(
            requests[1].body["systemInstruction"]["parts"][0]["text"],
            "Guide"
        );
        assert_eq!(
            requests[1].body["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"]["type"],
            "object"
        );
        assert_eq!(
            requests[2].body["contents"][1]["parts"][1],
            json!({
                "functionCall":{"name":"double","args":{"value":2},"id":"vendor-call"},"thoughtSignature":"opaque"
            })
        );
        assert_eq!(
            requests[2].body["contents"][2]["parts"][0],
            json!({
                "functionResponse":{"name":"double","response":{"value":4},"id":"vendor-call"}
            })
        );
    }

    #[tokio::test]
    async fn repeated_wire_ids_do_not_reuse_gemini_signatures_across_runs() {
        const CANARY: &str = "synthetic-fixture";
        let signed = |signature: &str| {
            event(json!({"candidates":[{"content":{"role":"model","parts":[
            {"thought":true,"text":"private thought"}, {"text":"Checking."},
            {"functionCall":{"name":"double","args":{"value":2},"id":"repeated-call"},"thoughtSignature":signature}
        ]},"finishReason":"STOP"}]}))
        };
        let final_response = event(
            json!({"candidates":[{"content":{"role":"model","parts":[{"text":"Four."}]},"finishReason":"STOP"}]}),
        );
        let (origin, server) = fixture(vec![
            response("200 OK", "text/event-stream", signed("signature-first")),
            response("200 OK", "text/event-stream", signed("signature-second")),
            response("200 OK", "text/event-stream", final_response.clone()),
            response("200 OK", "text/event-stream", final_response.clone()),
            response("200 OK", "text/event-stream", final_response),
            response("200 OK", "text/event-stream", signed(CANARY)),
        ]);
        let gemini = Gemini::connect(&origin, CANARY).unwrap();
        let mut a = model("gemini-fixture");
        let mut b = a.clone();
        let (mut state_a, mut state_b) = (ProviderRunState::default(), ProviderRunState::default());
        let mut emit_a = |ModelDelta::Text(text): ModelDelta| {
            assert_eq!(text, "Checking.");
            Ok(())
        };
        let mut emit_b = emit_a;
        let (first_a, first_b) = tokio::join!(
            gemini.stream_in_run(&a, &mut state_a, &mut emit_a),
            gemini.stream_in_run(&b, &mut state_b, &mut emit_b),
        );
        let a_call = first_a.unwrap().tool_calls.remove(0);
        let b_call = first_b.unwrap().tool_calls.remove(0);
        assert_ne!(a_call.id, b_call.id);
        assert_eq!(a_call.arguments, b_call.arguments);
        history(&mut a, a_call);
        history(&mut b, b_call);
        let signature = |state: &mut ProviderRunState| {
            state.state::<Continuations>().unwrap().turns[0].entries[0]
                .signature
                .as_deref()
                .unwrap()
                .to_owned()
        };
        let (signature_a, signature_b) = (signature(&mut state_a), signature(&mut state_b));
        assert_ne!(signature_a, signature_b);

        let mut altered = a.clone();
        altered.messages[2].tool_calls[0].arguments = json!({"value":8});
        let body = request_body(
            &ImageRequest::new(&altered, &[]).unwrap(),
            state_a.state::<Continuations>().unwrap(),
            None,
        )
        .unwrap();
        assert!(body["contents"][1]["parts"][1]
            .get("thoughtSignature")
            .is_none());
        assert!(body["contents"][2]["parts"][0]["functionResponse"]
            .get("id")
            .is_none());

        assert_eq!(
            request_body(
                &ImageRequest::new(&a, &[]).unwrap(),
                state_a.state::<Continuations>().unwrap(),
                Some(&signature_a)
            )
            .unwrap_err()
            .code,
            "provider_protocol"
        );
        for (request, state) in [(&a, &mut state_a), (&b, &mut state_b)] {
            gemini
                .stream_in_run(request, state, &mut |_| Ok(()))
                .await
                .unwrap();
        }
        gemini
            .stream_in_run(&a, &mut state_b, &mut |_| Ok(()))
            .await
            .unwrap();
        let mut reflected_state = ProviderRunState::default();
        let error = gemini
            .stream_in_run(&model("gemini-fixture"), &mut reflected_state, &mut |_| {
                Ok(())
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "provider_protocol");
        assert!(!error.message.contains(CANARY));
        assert!(reflected_state
            .state::<Continuations>()
            .unwrap()
            .turns
            .is_empty());
        let requests = server.join().unwrap();
        assert!(requests
            .iter()
            .all(|request| !request.body.to_string().contains(CANARY)));
        assert_eq!(
            requests[2].body["contents"][1]["parts"][1]["thoughtSignature"],
            signature_a
        );
        assert_eq!(
            requests[3].body["contents"][1]["parts"][1]["thoughtSignature"],
            signature_b
        );
        assert_eq!(
            requests[2].body["contents"][2]["parts"][0]["functionResponse"]["id"],
            "repeated-call"
        );
        let public = &requests[4].body["contents"];
        assert_eq!(
            public[1]["parts"][1],
            json!({"functionCall":{"name":"double","args":{"value":2}}})
        );
        assert_eq!(
            public[2]["parts"][0],
            json!({"functionResponse":{"name":"double","response":{"value":4}}})
        );
    }

    #[test]
    fn fails_closed_for_missing_terminal_unsupported_partial_call_or_blocked_content() {
        for (input, code) in [
            (br#"{"candidates":[{"content":{"role":"model","parts":[{"text":"partial"}]}}]}"#.as_slice(), "provider_protocol"),
            (br#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"tool","willContinue":true}}]}}]}"#, "unsupported_capability"),
            (br#"{"promptFeedback":{"blockReason":"SAFETY","blockReasonMessage":"private"}}"#, "provider_rejected"),
        ] {
            let mut stream = Events::default();
            let result = stream.accept(input, &mut |_| Ok(())).and_then(|()| stream.finish());
            let error = result.err().unwrap();
            assert_eq!(error.code, code);
            assert!(!error.message.contains("private"));
        }
        assert!(model_name("../../projects").is_err());
    }
}
