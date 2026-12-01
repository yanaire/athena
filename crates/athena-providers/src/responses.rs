//! OpenAI Responses over bounded HTTPS SSE and client-side function tools.

use std::collections::{BTreeMap, HashSet, VecDeque};

use async_trait::async_trait;
use athena_core::{
    public_text::PublicText, EngineError, ImagePart, ModelDelta, ModelRequest, Provider,
    ProviderRunState, Role, ToolCall, TurnEnd, Usage,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    image::{self, ImageRequest},
    reasoning,
    secret::{self, Output},
    vendor::{check_model, emit_text, invalid_request, invalid_stream, Vendor},
    CompatibleCapabilities, ReasoningEffort,
};

pub(crate) const ORIGIN: &str = "https://api.openai.com/";
const MAX_ITEMS: usize = 64;
const MAX_CONTINUATION_BYTES: usize = 2 << 20;

#[derive(Clone)]
pub struct OpenAiResponses {
    vendor: Vendor,
    pub(crate) reasoning: Option<(String, ReasoningEffort)>,
}

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

impl OpenAiResponses {
    pub fn new(api_key: &str) -> Result<Self, EngineError> {
        Self::connect(ORIGIN, api_key)
    }

    fn connect(origin: &str, api_key: &str) -> Result<Self, EngineError> {
        Ok(Self {
            reasoning: None,
            vendor: Vendor::bearer("OpenAI Responses", origin, api_key)?,
        })
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        let catalog: Catalog = self.vendor.metadata("v1/models").await?;
        let mut names: Vec<_> = catalog
            .data
            .into_iter()
            .map(|entry| entry.id)
            .filter(|name| {
                check_model(name).is_ok() && !secret::contains(name, self.vendor.token())
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    pub fn capabilities(&self, model: &str) -> Result<CompatibleCapabilities, EngineError> {
        check_model(model)?;
        secret::check(model, self.vendor.token())?;
        let mut caps = CompatibleCapabilities::text_tools(model);
        reasoning::openai_capabilities(&mut caps, model, true);
        Ok(caps)
    }
}

#[derive(Default)]
struct Continuations {
    turns: VecDeque<PrivateTurn>,
    bytes: usize,
}

struct PrivateTurn {
    model: String,
    prefix: [u8; 32],
    calls: Vec<ToolCall>,
    assistant_text: String,
    items: Vec<Value>,
    bytes: usize,
}

impl Continuations {
    fn record(
        &mut self,
        request: &ImageRequest<'_>,
        calls: &[ToolCall],
        assistant_text: String,
        items: Vec<Value>,
    ) -> Result<(), EngineError> {
        let bytes = serde_json::to_vec(&(
            &request.model,
            &request.messages,
            calls,
            &assistant_text,
            &items,
        ))
        .map_err(|_| invalid_stream())?
        .len();
        if bytes > MAX_CONTINUATION_BYTES {
            return Err(EngineError::new(
                "provider_limit",
                "Responses continuation exceeded its private byte limit.",
            ));
        }
        self.bytes += bytes;
        self.turns.push_back(PrivateTurn {
            model: request.model.clone(),
            prefix: request.prefix_fingerprint(request.messages.len())?,
            calls: calls.to_vec(),
            assistant_text,
            items,
            bytes,
        });
        while self.bytes > MAX_CONTINUATION_BYTES || self.turns.len() > MAX_ITEMS {
            if let Some(turn) = self.turns.pop_front() {
                self.bytes -= turn.bytes;
            }
        }
        Ok(())
    }
}

fn request_body(
    request: &ImageRequest<'_>,
    continuations: &Continuations,
    token: Option<&str>,
) -> Result<Value, EngineError> {
    let mut input = Vec::new();
    let mut pending = HashSet::<&str>::new();
    for (index, message) in request.messages.iter().enumerate() {
        let images = request.parts(index);
        if message.role == Role::Tool {
            let id = message
                .tool_call_id
                .as_deref()
                .filter(|id| pending.remove(*id))
                .ok_or_else(invalid_request)?;
            input
                .push(json!({"type":"function_call_output","call_id":id,"output":message.content}));
            continue;
        }
        if !pending.is_empty()
            || (message.role != Role::Assistant && !message.tool_calls.is_empty())
        {
            return Err(invalid_request());
        }
        if message.role == Role::Assistant {
            for call in &message.tool_calls {
                if !valid_id(&call.id)
                    || !valid_name(&call.name)
                    || !call.arguments.is_object()
                    || !pending.insert(call.id.as_str())
                {
                    return Err(invalid_request());
                }
            }
            if !message.tool_calls.is_empty() {
                let prefix = request.prefix_fingerprint(index)?;
                if let Some(turn) = continuations.turns.iter().rev().find(|turn| {
                    turn.model == request.model
                        && turn.prefix == prefix
                        && turn.calls == message.tool_calls
                        && turn.assistant_text == message.content
                }) {
                    secret::check_values(&turn.items, token)?;
                    input.extend(turn.items.iter().cloned());
                    continue;
                }
            }
            if !message.content.is_empty() {
                input.push(json!({"role":"assistant","content":message.content}));
            }
            for call in &message.tool_calls {
                input.push(
                    json!({"type":"function_call","call_id":call.id,"name":call.name,
                    "arguments":call.arguments.to_string()}),
                );
            }
        } else {
            let role = if message.role == Role::System {
                "developer"
            } else {
                "user"
            };
            let content = if images.is_empty() {
                json!(message.content)
            } else {
                let mut parts = Vec::new();
                if !message.content.is_empty() {
                    parts.push(json!({"type":"input_text","text":message.content}));
                }
                parts.extend(images.iter().map(|image| {
                    json!({"type":"input_image","image_url":image.to_data_url(),"detail":"auto"})
                }));
                parts.into()
            };
            input.push(json!({"role":role,"content":content}));
        }
    }
    if !pending.is_empty() {
        return Err(invalid_request());
    }
    let mut body = json!({
        "model":request.model, "input":input, "store":false, "stream":true,
        "include":["reasoning.encrypted_content"]
    });
    if !request.tools.is_empty() {
        let mut tools = Vec::new();
        for definition in &request.tools {
            if !valid_name(&definition.name) || !definition.parameters.is_object() {
                return Err(invalid_request());
            }
            tools.push(json!({"type":"function","name":definition.name,"description":definition.description,
                "parameters":definition.parameters,"strict":false}));
        }
        body["tools"] = tools.into();
    }
    Ok(body)
}

#[async_trait]
impl Provider for OpenAiResponses {
    fn id(&self) -> &str {
        "openai-responses"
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
        check_model(&request.model)?;
        secret::check(&request.model, self.vendor.token())?;
        let request = &ImageRequest::new(request, images)?;
        if !images.is_empty() && !self.capabilities(&request.model)?.adapter.image_input {
            return Err(image::unsupported());
        }
        let turns = state.state::<Continuations>()?;
        let token = self.vendor.token();
        let mut body = request_body(request, turns, token)?;
        if let Some(effort) = reasoning::for_model(&self.reasoning, &request.model) {
            body["reasoning"] = json!({"effort":effort.openai()});
        }
        let allowed: HashSet<_> = request
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let mut events = Events::default();
        let mut text = String::new();
        let mut filter = PublicText::default();
        let mut output = Output::new(token, images);
        self.vendor
            .sse("v1/responses", &body, images, |bytes| {
                events.accept(
                    bytes,
                    &mut |ModelDelta::Text(fragment)| {
                        text.push_str(&filter.push(&fragment));
                        output.text(fragment, emit)
                    },
                    &allowed,
                )
            })
            .await?;
        let (turn, items) = events.terminal.ok_or_else(invalid_stream)?;
        if !turn.tool_calls.is_empty() {
            output.check_values(&items)?;
        }
        output.finish(&turn, emit)?;
        if !turn.tool_calls.is_empty() {
            turns.record(request, &turn.tool_calls, text, items)?;
        }
        Ok(turn)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn id(value: &Value) -> Result<&str, EngineError> {
    value
        .as_str()
        .filter(|value| valid_id(value))
        .ok_or_else(invalid_stream)
}

fn index(value: &Value) -> Result<usize, EngineError> {
    value
        .as_u64()
        .filter(|n| *n < MAX_ITEMS as u64)
        .map(|n| n as usize)
        .ok_or_else(invalid_stream)
}

fn inference_error(code: &Value) -> EngineError {
    let code = match code.as_str() {
        Some("rate_limit_exceeded" | "insufficient_quota") => "provider_rate_limit",
        Some("server_error" | "overloaded") => "provider_unavailable",
        Some("invalid_api_key") => "provider_auth",
        _ => "provider_stream_error",
    };
    EngineError::new(code, "OpenAI Responses reported an inference error.")
}

#[derive(Default)]
struct Events {
    next_sequence: Option<u64>,
    response_id: Option<String>,
    items: Vec<Item>,
    terminal: Option<(TurnEnd, Vec<Value>)>,
}

struct Item {
    id: String,
    kind: String,
    parts: BTreeMap<usize, Part>,
    arguments: String,
    arguments_done: bool,
    added_call: Option<(String, String)>,
    completed: Option<Value>,
}

struct Part {
    kind: &'static str,
    text: String,
}

fn assistant_phase(item: &Value) -> Result<Option<&str>, EngineError> {
    match item["phase"].as_str() {
        Some(phase @ ("commentary" | "final_answer")) => Ok(Some(phase)),
        None if item["phase"].is_null() => Ok(None),
        _ => Err(invalid_stream()),
    }
}

impl Item {
    fn added(item: &Value) -> Result<Self, EngineError> {
        let kind = item["type"].as_str().ok_or_else(invalid_stream)?;
        let mut arguments = String::new();
        let mut added_call = None;
        match kind {
            "message" if item["role"] == "assistant" && item["content"] == json!([]) => {
                assistant_phase(item)?;
            }
            "reasoning" => {}
            "function_call" => {
                added_call = Some((
                    id(&item["call_id"])?.into(),
                    item["name"]
                        .as_str()
                        .filter(|name| valid_name(name))
                        .ok_or_else(invalid_stream)?
                        .into(),
                ));
                arguments = item["arguments"]
                    .as_str()
                    .ok_or_else(invalid_stream)?
                    .into();
            }
            _ => return Err(invalid_stream()),
        }
        Ok(Self {
            id: id(&item["id"])?.into(),
            kind: kind.into(),
            parts: BTreeMap::new(),
            arguments,
            arguments_done: false,
            added_call,
            completed: None,
        })
    }

    fn finish(&self, item: &Value) -> Result<Value, EngineError> {
        if item["id"] != self.id
            || item["type"] != self.kind
            || (!item["status"].is_null() && item["status"] != "completed")
        {
            return Err(invalid_stream());
        }
        match self.kind.as_str() {
            "message" if item["role"] == "assistant" => {
                let content = item["content"].as_array().ok_or_else(invalid_stream)?;
                if content.len() != self.parts.len() {
                    return Err(invalid_stream());
                }
                let mut parts = Vec::new();
                for (index, part) in content.iter().enumerate() {
                    let observed = self.parts.get(&index).ok_or_else(invalid_stream)?;
                    let field = if observed.kind == "output_text" {
                        "text"
                    } else {
                        "refusal"
                    };
                    if part["type"] != observed.kind || part[field] != observed.text {
                        return Err(invalid_stream());
                    }
                    parts.push(if observed.kind == "output_text" {
                        json!({"type":"output_text","text":observed.text,"annotations":[]})
                    } else {
                        json!({"type":"refusal","refusal":observed.text})
                    });
                }
                let mut sanitized = json!({"type":"message","id":self.id,"role":"assistant",
                    "status":"completed","content":parts});
                if let Some(phase) = assistant_phase(item)? {
                    sanitized["phase"] = phase.into();
                }
                Ok(sanitized)
            }
            "reasoning" => {
                let encrypted = item["encrypted_content"]
                    .as_str()
                    .ok_or_else(invalid_stream)?;
                if encrypted.is_empty() {
                    return Err(invalid_stream());
                }
                Ok(
                    json!({"type":"reasoning","id":self.id,"summary":[],"encrypted_content":encrypted}),
                )
            }
            "function_call" => {
                let (call_id, name) = self.added_call.as_ref().ok_or_else(invalid_stream)?;
                if !self.arguments_done
                    || item["arguments"] != self.arguments
                    || item["name"] != *name
                    || item["call_id"] != *call_id
                {
                    return Err(invalid_stream());
                }
                Ok(
                    json!({"type":"function_call","id":self.id,"call_id":call_id,
                    "name":name,"arguments":self.arguments,"status":"completed"}),
                )
            }
            _ => Err(invalid_stream()),
        }
    }
}

impl Events {
    fn open_item(&mut self, event: &Value, kind: &str) -> Result<&mut Item, EngineError> {
        let item = self
            .items
            .get_mut(index(&event["output_index"])?)
            .ok_or_else(invalid_stream)?;
        if item.kind != kind || item.completed.is_some() || event["item_id"] != item.id {
            return Err(invalid_stream());
        }
        Ok(item)
    }

    fn accept(
        &mut self,
        bytes: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
        allowed: &HashSet<&str>,
    ) -> Result<bool, EngineError> {
        let event: Value = serde_json::from_slice(bytes).map_err(|_| invalid_stream())?;
        let kind = event["type"].as_str().ok_or_else(invalid_stream)?;
        if kind == "error" {
            return Err(inference_error(&event["code"]));
        }
        let sequence = event["sequence_number"]
            .as_u64()
            .ok_or_else(invalid_stream)?;
        if self
            .next_sequence
            .map_or(sequence > 1, |expected| expected != sequence)
        {
            return Err(invalid_stream());
        }
        self.next_sequence = Some(sequence.checked_add(1).ok_or_else(invalid_stream)?);
        if kind == "response.created"
            && self.response_id.is_none()
            && event["response"]["output"] == json!([])
        {
            self.response_id = Some(id(&event["response"]["id"])?.into());
            return Ok(false);
        }
        let response_id = self.response_id.as_ref().ok_or_else(invalid_stream)?;
        match kind {
            "response.in_progress" if event["response"]["id"] == *response_id => {}
            "response.failed" if event["response"]["id"] == *response_id => {
                return Err(inference_error(&event["response"]["error"]["code"]));
            }
            "response.incomplete" if event["response"]["id"] == *response_id => {
                return Err(
                    match event["response"]["incomplete_details"]["reason"].as_str() {
                        Some("max_output_tokens") => EngineError::new(
                            "provider_limit",
                            "Responses reached its generation limit.",
                        ),
                        Some("content_filter") => {
                            EngineError::new("provider_rejected", "Responses filtered the output.")
                        }
                        _ => invalid_stream(),
                    },
                );
            }
            "response.output_item.added" if index(&event["output_index"])? == self.items.len() => {
                let item = Item::added(&event["item"])?;
                if self.items.iter().any(|prior| prior.id == item.id) {
                    return Err(invalid_stream());
                }
                self.items.push(item);
            }
            "response.content_part.added" | "response.content_part.done"
                if event["part"]["type"] == "reasoning_text" =>
            {
                self.open_item(&event, "reasoning")?;
            }
            "response.content_part.added" => {
                let item = self.open_item(&event, "message")?;
                let at = index(&event["content_index"])?;
                let (kind, field) = match event["part"]["type"].as_str() {
                    Some("output_text") => ("output_text", "text"),
                    Some("refusal") => ("refusal", "refusal"),
                    _ => return Err(invalid_stream()),
                };
                if at != item.parts.len() {
                    return Err(invalid_stream());
                }
                let text = &event["part"][field];
                emit_text(text, emit)?;
                item.parts.insert(
                    at,
                    Part {
                        kind,
                        text: text.as_str().ok_or_else(invalid_stream)?.into(),
                    },
                );
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                let item = self.open_item(&event, "message")?;
                let part = item
                    .parts
                    .get_mut(&index(&event["content_index"])?)
                    .ok_or_else(invalid_stream)?;
                if (part.kind == "output_text") != (kind == "response.output_text.delta") {
                    return Err(invalid_stream());
                }
                emit_text(&event["delta"], emit)?;
                part.text
                    .push_str(event["delta"].as_str().ok_or_else(invalid_stream)?);
            }
            "response.function_call_arguments.delta" | "response.function_call_arguments.done" => {
                let item = self.open_item(&event, "function_call")?;
                if item.arguments_done {
                    return Err(invalid_stream());
                }
                if kind.ends_with(".delta") {
                    item.arguments
                        .push_str(event["delta"].as_str().ok_or_else(invalid_stream)?);
                } else if event["arguments"] == item.arguments {
                    item.arguments_done = true;
                } else {
                    return Err(invalid_stream());
                }
            }
            "response.output_item.done" => {
                let item = self
                    .items
                    .get_mut(index(&event["output_index"])?)
                    .ok_or_else(invalid_stream)?;
                if item.completed.is_some() {
                    return Err(invalid_stream());
                }
                item.completed = Some(item.finish(&event["item"])?);
            }
            "response.content_part.done"
            | "response.output_text.done"
            | "response.refusal.done" => {
                let item = self.open_item(&event, "message")?;
                let part = item
                    .parts
                    .get(&index(&event["content_index"])?)
                    .ok_or_else(invalid_stream)?;
                let (final_kind, final_text) = match kind {
                    "response.content_part.done" => {
                        let field = if part.kind == "output_text" {
                            "text"
                        } else {
                            "refusal"
                        };
                        (&event["part"]["type"], &event["part"][field])
                    }
                    "response.output_text.done" if part.kind == "output_text" => {
                        (&Value::Null, &event["text"])
                    }
                    "response.refusal.done" if part.kind == "refusal" => {
                        (&Value::Null, &event["refusal"])
                    }
                    _ => return Err(invalid_stream()),
                };
                if event["status"] == "incomplete"
                    || final_text.as_str() != Some(&part.text)
                    || (kind == "response.content_part.done"
                        && final_kind.as_str() != Some(part.kind))
                {
                    return Err(invalid_stream());
                }
            }
            "response.output_text.annotation.added" => {
                self.open_item(&event, "message")?;
            }
            "response.completed" if event["response"]["id"] == *response_id => {
                self.terminal = Some(self.complete(&event["response"], allowed)?);
                return Ok(true);
            }
            private if private.starts_with("response.reasoning_") => {
                self.open_item(&event, "reasoning")?;
            }
            _ => return Err(invalid_stream()),
        }
        Ok(false)
    }

    fn complete(
        &self,
        response: &Value,
        allowed: &HashSet<&str>,
    ) -> Result<(TurnEnd, Vec<Value>), EngineError> {
        let output = response["output"].as_array().ok_or_else(invalid_stream)?;
        if response["status"] != "completed"
            || !response["error"].is_null()
            || !response["incomplete_details"].is_null()
            || output.len() != self.items.len()
        {
            return Err(invalid_stream());
        }
        let mut calls = Vec::new();
        let mut items = Vec::new();
        let mut call_ids = HashSet::new();
        for (state, output) in self.items.iter().zip(output) {
            let item = state.finish(output)?;
            if state.completed.as_ref() != Some(&item) {
                return Err(invalid_stream());
            }
            if let Some((id, name)) = &state.added_call {
                let arguments: Value =
                    serde_json::from_str(&state.arguments).map_err(|_| invalid_stream())?;
                if !arguments.is_object()
                    || !call_ids.insert(id)
                    || !allowed.contains(name.as_str())
                {
                    return Err(invalid_stream());
                }
                calls.push(ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments,
                });
            }
            items.push(item);
        }
        let usage = &response["usage"];
        let usage = if usage.is_null() {
            Usage::default()
        } else {
            Usage {
                input_tokens: Some(usage["input_tokens"].as_u64().ok_or_else(invalid_stream)?),
                output_tokens: Some(usage["output_tokens"].as_u64().ok_or_else(invalid_stream)?),
            }
        };
        Ok((
            TurnEnd {
                tool_calls: calls,
                usage,
            },
            items,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_fixture::{event, fixture, history, model, response};
    use athena_core::Message;
    use std::{
        io::{Read, Write},
        sync::mpsc,
        time::Duration,
    };

    fn frames(values: impl IntoIterator<Item = Value>) -> String {
        numbered(1, values)
    }

    fn numbered(start: usize, values: impl IntoIterator<Item = Value>) -> String {
        values
            .into_iter()
            .enumerate()
            .map(|(seq, mut value)| {
                value["sequence_number"] = (start + seq).into();
                event(value)
            })
            .collect()
    }

    fn created() -> Value {
        json!({"type":"response.created","response":{"id":"resp_fixture","output":[],"status":"in_progress",
            "usage":{"input_tokens":900,"output_tokens":900}}})
    }

    fn add(index: usize, item: Value) -> Value {
        json!({"type":"response.output_item.added","output_index":index,"item":item})
    }

    fn done(index: usize, item: Value) -> Value {
        json!({"type":"response.output_item.done","output_index":index,"item":item})
    }

    fn message(index: usize, text: &str) -> ([Value; 6], Value) {
        let mut item = json!({"id":"msg_fixture","type":"message","role":"assistant","content":[],"status":"in_progress"});
        let start = add(index, item.clone());
        let part = json!({"type":"response.content_part.added","item_id":"msg_fixture","output_index":index,
            "content_index":0,"part":{"type":"output_text","text":"","annotations":[]}});
        let delta = json!({"type":"response.output_text.delta","item_id":"msg_fixture",
            "output_index":index,"content_index":0,"delta":text});
        item["content"] = json!([{"type":"output_text","text":text,"annotations":[]}]);
        item["status"] = "completed".into();
        item["phase"] = "commentary".into();
        let text_done = json!({"type":"response.output_text.done","item_id":"msg_fixture",
            "output_index":index,"content_index":0,"text":text});
        let part_done = json!({"type":"response.content_part.done","item_id":"msg_fixture","output_index":index,
            "content_index":0,"part":item["content"][0]});
        (
            [
                start,
                part,
                delta,
                text_done,
                part_done,
                done(index, item.clone()),
            ],
            item,
        )
    }

    fn completed(items: &[Value], input: u64, output: u64) -> Value {
        json!({"type":"response.completed","response":{"id":"resp_fixture","status":"completed","output":items,
            "usage":{"input_tokens":input,"output_tokens":output,"total_tokens":input+output,
            "input_tokens_details":{"cached_tokens":5},"output_tokens_details":{"reasoning_tokens":3}}}})
    }

    #[tokio::test]
    async fn sends_responses_input_image_and_masks_reflected_http_error_body() {
        let image = crate::vendor_fixture::image();
        let (origin, server) = fixture(vec![response(
            "400 Bad Request",
            "application/json",
            json!({"error":{"message":image.to_data_url()}}).to_string(),
        )]);
        let provider = OpenAiResponses::connect(&origin, "fixture-token").unwrap();
        assert!(
            provider
                .capabilities("gpt-4.1")
                .unwrap()
                .adapter
                .image_input
        );
        assert!(
            !provider
                .capabilities("gpt-4.1-unknown")
                .unwrap()
                .adapter
                .image_input
        );
        let error = provider
            .stream_with_images(&model("gpt-4.1"), std::slice::from_ref(&image), &mut |_| {
                panic!("unexpected delta")
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "provider_rejected");
        assert!(!format!("{error:?}").contains(image.base64_data()));
        let requests = server.join().unwrap();
        assert_eq!(requests[0].body["input"][0]["content"], "Guide");
        assert_eq!(
            requests[0].body["input"][1]["content"],
            json!([
                {"type":"input_text","text":"What is twice two?"},
                {"type":"input_image","image_url":image.to_data_url(),"detail":"auto"}
            ])
        );
    }

    fn function() -> ([Value; 5], Value) {
        let mut item = json!({"type":"function_call","id":"fc_fixture","call_id":"call_fixture","name":"double",
            "status":"in_progress","arguments":""});
        let start = add(2, item.clone());
        let args = r#"{"value":2}"#;
        let delta = |text: &str| {
            json!({"type":"response.function_call_arguments.delta","output_index":2,
            "item_id":"fc_fixture","delta":text})
        };
        let end = json!({"type":"response.function_call_arguments.done","output_index":2,
            "item_id":"fc_fixture","arguments":args});
        item["arguments"] = args.into();
        item["status"] = "completed".into();
        (
            [
                start,
                delta("{\"value\":"),
                delta("2}"),
                end,
                done(2, item.clone()),
            ],
            item,
        )
    }

    #[tokio::test]
    async fn streams_public_deltas_then_replays_only_encrypted_reasoning_and_correlated_output() {
        let (seen, unblock) = mpsc::channel();
        let (lead, commentary) = message(1, "Checking.");
        let (function_events, call) = function();
        let reasoning = json!({"type":"reasoning","id":"rs_fixture","summary":[{"type":"summary_text","text":"NEVER_PUBLIC"}],
            "encrypted_content":"opaque-reasoning"});
        let private = [
            add(
                0,
                json!({"type":"reasoning","id":"rs_fixture","summary":[]}),
            ),
            json!({"type":"response.reasoning_summary_text.delta","output_index":0,"item_id":"rs_fixture","delta":"NEVER_PUBLIC"}),
            done(0, reasoning.clone()),
        ];
        let (final_events, final_item) = message(0, "Four.");
        let (origin, server) = fixture(vec![
            response(
                "200 OK",
                "application/json",
                json!({"data":[{"id":"gpt-6.2-sol"},{"id":"invalid / name"}]}).to_string(),
            ),
            Box::new(move |mut socket| {
                socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
                let next_sequence = 2 + private.len() + lead.len();
                let lead = frames([created()].into_iter().chain(private).chain(lead));
                socket.write_all(lead.as_bytes()).unwrap();
                unblock.recv_timeout(Duration::from_secs(5)).unwrap();
                let rest = numbered(
                    next_sequence,
                    function_events.into_iter().chain([completed(
                        &[reasoning, commentary, call],
                        12,
                        5,
                    )]),
                );
                socket.write_all(rest.as_bytes()).unwrap();
            }),
            response(
                "200 OK",
                "text/event-stream",
                frames(
                    [created()]
                        .into_iter()
                        .chain(final_events)
                        .chain([completed(&[final_item], 20, 4)]),
                ),
            ),
        ]);
        let mut configured = crate::ConfiguredProvider::OpenAiResponses(
            OpenAiResponses::connect(&origin, "synthetic-fixture").unwrap(),
        );
        assert_eq!(configured.models().await.unwrap(), ["gpt-6.2-sol"]);
        configured
            .configure_reasoning("gpt-6.2-sol", Some(ReasoningEffort::Xhigh))
            .await
            .unwrap();
        let provider = configured.adapter();
        let mut request = model("gpt-6.2-sol");
        let mut run_state = ProviderRunState::default();
        let first = provider
            .stream_in_run(&request, &mut run_state, &mut |ModelDelta::Text(text)| {
                assert_eq!(text, "Checking.");
                seen.send(()).unwrap();
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(
            first.usage,
            Usage {
                input_tokens: Some(12),
                output_tokens: Some(5)
            }
        );
        assert_eq!(first.tool_calls[0].arguments, json!({"value":2}));
        assert_eq!(first.tool_calls[0].id, "call_fixture");
        history(&mut request, first.tool_calls.into_iter().next().unwrap());
        let mut text = String::new();
        let last = provider
            .stream_in_run(&request, &mut run_state, &mut |ModelDelta::Text(
                fragment,
            )| {
                text.push_str(&fragment);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(text, "Four.");
        assert_eq!(
            last.usage,
            Usage {
                input_tokens: Some(20),
                output_tokens: Some(4)
            }
        );
        assert!(last.tool_calls.is_empty());
        let requests = server.join().unwrap();
        assert!(requests
            .iter()
            .all(|r| r.headers["authorization"] == "Bearer synthetic-fixture"));
        assert_eq!(requests[0].line, "GET /v1/models HTTP/1.1");
        assert_eq!(requests[1].line, "POST /v1/responses HTTP/1.1");
        assert_eq!(
            requests[1].body["input"][0],
            json!({"role":"developer","content":"Guide"})
        );
        assert_eq!(requests[1].body["store"], false);
        assert_eq!(requests[1].body["reasoning"]["effort"], "xhigh");
        assert!(requests[1].body.get("previous_response_id").is_none());
        assert_eq!(requests[1].body["tools"][0]["type"], "function");
        assert_eq!(requests[1].body["tools"][0]["strict"], false);
        let continued = &requests[2].body["input"];
        assert_eq!(continued[2]["encrypted_content"], "opaque-reasoning");
        assert!(!requests[2].body.to_string().contains("NEVER_PUBLIC"));
        assert_eq!(continued[3]["phase"], "commentary");
        assert_eq!(continued[4]["call_id"], "call_fixture");
        assert_eq!(
            continued[5],
            json!({"type":"function_call_output","call_id":"call_fixture","output":"{\"value\":4}"})
        );
        let mut other = request.clone();
        other.messages[1].content = "Unrelated conversation".to_owned();
        let cache = run_state.state::<Continuations>().unwrap();
        assert!(
            !request_body(&ImageRequest::new(&other, &[]).unwrap(), cache, None)
                .unwrap()
                .to_string()
                .contains("opaque-reasoning")
        );
    }

    #[tokio::test]
    async fn identical_concurrent_runs_keep_separate_private_continuations() {
        const CANARY: &str = "synthetic-fixture";
        fn first_round(ciphertext: &str) -> String {
            let (lead, commentary) = message(1, "Checking.");
            let (function_events, call) = function();
            let reasoning = json!({"type":"reasoning","id":"rs_fixture","summary":[],
                "encrypted_content":ciphertext});
            frames(
                [
                    created(),
                    add(
                        0,
                        json!({"type":"reasoning","id":"rs_fixture","summary":[]}),
                    ),
                    done(0, reasoning.clone()),
                ]
                .into_iter()
                .chain(lead)
                .chain(function_events)
                .chain([completed(&[reasoning, commentary, call], 12, 5)]),
            )
        }
        let (last, item) = message(0, "Four.");
        let final_frame = frames([created()].into_iter().chain(last).chain([completed(
            &[item],
            16,
            3,
        )]));
        let (origin, server) = fixture(vec![
            response(
                "200 OK",
                "text/event-stream",
                first_round("encrypted-first"),
            ),
            response(
                "200 OK",
                "text/event-stream",
                first_round("encrypted-second"),
            ),
            response("200 OK", "text/event-stream", final_frame.clone()),
            response("200 OK", "text/event-stream", final_frame),
            response("200 OK", "text/event-stream", first_round(CANARY)),
        ]);
        let provider = OpenAiResponses::connect(&origin, CANARY).unwrap();
        let mut a = model("fixture-v1");
        let mut b = a.clone();
        let mut state_a = ProviderRunState::default();
        let mut state_b = ProviderRunState::default();
        let mut emit_a = |_| Ok(());
        let mut emit_b = |_| Ok(());
        let (first_a, first_b) = tokio::join!(
            provider.stream_in_run(&a, &mut state_a, &mut emit_a),
            provider.stream_in_run(&b, &mut state_b, &mut emit_b)
        );
        let first_a = first_a.unwrap().tool_calls.remove(0);
        let first_b = first_b.unwrap().tool_calls.remove(0);
        assert_eq!(first_a, first_b);
        history(&mut a, first_a);
        history(&mut b, first_b);
        assert_eq!(a.messages, b.messages);
        let cipher = |scope: &mut ProviderRunState| {
            scope.state::<Continuations>().unwrap().turns[0].items[0]["encrypted_content"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let (cipher_a, cipher_b) = (cipher(&mut state_a), cipher(&mut state_b));
        assert_ne!(cipher_a, cipher_b);
        let mut changed = a.clone();
        changed.messages[2].content = "Different public response.".into();
        assert!(!request_body(
            &ImageRequest::new(&changed, &[]).unwrap(),
            state_a.state::<Continuations>().unwrap(),
            None
        )
        .unwrap()
        .to_string()
        .contains(&cipher_a));
        assert_eq!(
            request_body(
                &ImageRequest::new(&a, &[]).unwrap(),
                state_a.state::<Continuations>().unwrap(),
                Some(&cipher_a)
            )
            .unwrap_err()
            .code,
            "provider_protocol"
        );
        for (request, state) in [(&a, &mut state_a), (&b, &mut state_b)] {
            provider
                .stream_in_run(request, state, &mut |_| Ok(()))
                .await
                .unwrap();
        }
        let mut reflected_state = ProviderRunState::default();
        let error = provider
            .stream_in_run(&model("fixture-v1"), &mut reflected_state, &mut |_| Ok(()))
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
        assert_eq!(requests[2].body["input"][2]["encrypted_content"], cipher_a);
        assert_eq!(requests[3].body["input"][2]["encrypted_content"], cipher_b);
    }

    #[tokio::test]
    async fn rejects_unfinished_http_stream_and_incomplete_terminal() {
        let (body, item) = message(0, "Partial");
        let mut corrupt = item;
        corrupt["content"][0]["text"] = "Changed".into();
        let (origin, server) = fixture(vec![
            response("200 OK", "text/event-stream", frames([created()].into_iter().chain(body.clone()))),
            response("200 OK", "text/event-stream", frames([created()].into_iter().chain(body.clone()).chain([
                json!({"type":"response.incomplete","response":{"id":"resp_fixture","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"}}})
            ]))),
            response("200 OK", "text/event-stream", frames([created()].into_iter().chain(body).chain([completed(&[corrupt],10,9)]))),
            response("200 OK", "text/event-stream", frames([created(), json!({"type":"response.failed","response":{"id":"resp_fixture","error":{
                "code":"server_error","message":"SYNTHETIC_PROVIDER_PRIVATE"}}})])),
        ]);
        let provider = OpenAiResponses::connect(&origin, "synthetic-fixture").unwrap();
        let request = model("fixture-v1");
        for code in [
            "provider_protocol",
            "provider_limit",
            "provider_protocol",
            "provider_unavailable",
        ] {
            let err = provider
                .stream(&request, &mut |_| Ok(()))
                .await
                .unwrap_err();
            assert_eq!(err.code, code);
            assert!(!err.message.contains("SYNTHETIC_PROVIDER_PRIVATE"));
        }
        assert_eq!(server.join().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn request_deadline_drops_the_incomplete_stream() {
        let (started, ready) = mpsc::channel();
        let (origin, server) = fixture(vec![Box::new(move |mut socket| {
            socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
            socket.write_all(frames([created()]).as_bytes()).unwrap();
            started.send(()).unwrap();
            match socket.read(&mut [0]) {
                Ok(0) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                    ) => {}
                outcome => panic!("cancelled client left an open SSE connection: {outcome:?}"),
            }
        })]);
        let provider = OpenAiResponses::connect(&origin, "synthetic-fixture").unwrap();
        let request = model("fixture-v1");
        let mut emit = |_| panic!("the incomplete stream emitted text");
        assert!(
            tokio::time::timeout(Duration::from_secs(1), provider.stream(&request, &mut emit))
                .await
                .is_err()
        );
        assert!(ready.try_recv().is_ok());
        let requests = tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap();
        assert_eq!(requests.len(), 1);
    }

    #[test]
    fn rejects_unmatched_tool_history_without_an_http_request() {
        let mut request = model("fixture-v1");
        request
            .messages
            .push(Message::text(Role::Tool, "unassociated result"));
        assert_eq!(
            request_body(
                &ImageRequest::new(&request, &[]).unwrap(),
                &Continuations::default(),
                None
            )
            .unwrap_err()
            .code,
            "provider_request"
        );
    }
}
