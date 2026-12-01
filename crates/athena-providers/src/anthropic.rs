use std::collections::{HashSet, VecDeque};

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
    vendor::{check_model, emit_text, invalid_request, invalid_stream, stream_error, Vendor},
    CompatibleCapabilities, ReasoningEffort,
};

pub(crate) const ORIGIN: &str = "https://api.anthropic.com/";
const ANTHROPIC_VERSION: &str = "2023-06-01";

const MAX_PRIVATE_BYTES: usize = 2 << 20;

#[derive(Clone)]
pub struct Anthropic {
    vendor: Vendor,
    pub(crate) reasoning: Option<(String, ReasoningEffort)>,
}

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Model>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    capabilities: Option<Value>,
    max_input_tokens: Option<u64>,
}

impl Anthropic {
    pub fn new(api_key: &str) -> Result<Self, EngineError> {
        Self::connect(ORIGIN, api_key)
    }

    fn connect(origin: &str, key: &str) -> Result<Self, EngineError> {
        Ok(Self {
            reasoning: None,
            vendor: Vendor::new(
                "Anthropic",
                origin,
                "x-api-key",
                key,
                Some(("anthropic-version", ANTHROPIC_VERSION)),
            )?,
        })
    }

    async fn catalog(&self) -> Result<Vec<Model>, EngineError> {
        let catalog: Catalog = self.vendor.metadata("v1/models?limit=1000").await?;
        if catalog.has_more {
            return Err(EngineError::new(
                "provider_limit",
                "Anthropic catalog needs more than one bounded page.",
            ));
        }
        let mut names: Vec<_> = catalog
            .data
            .into_iter()
            .filter(|entry| {
                check_model(&entry.id).is_ok() && !secret::contains(&entry.id, self.vendor.token())
            })
            .collect();
        names.sort_by(|a, b| a.id.cmp(&b.id));
        names.dedup_by(|a, b| a.id == b.id);
        Ok(names)
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        Ok(self
            .catalog()
            .await?
            .into_iter()
            .map(|entry| entry.id)
            .collect())
    }

    pub(crate) async fn discover_models(
        &self,
    ) -> Result<Vec<(String, CompatibleCapabilities)>, EngineError> {
        self.catalog()
            .await?
            .into_iter()
            .map(|entry| Ok((entry.id.clone(), self.model_capabilities(&entry)?)))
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
            .find(|entry| entry.id == model)
        {
            Some(entry) => self.model_capabilities(&entry),
            None => Ok(baseline),
        }
    }

    fn model_capabilities(&self, entry: &Model) -> Result<CompatibleCapabilities, EngineError> {
        let mut caps = self.capabilities(&entry.id)?;
        caps.adapter.model_context_window = entry.max_input_tokens.filter(|limit| *limit > 0);
        if let Some(info) = &entry.capabilities {
            // https://platform.claude.com/docs/en/api/models/list
            let thinking = &info["thinking"]["types"];
            let efforts = &info["effort"];
            let adaptive = thinking["adaptive"]["supported"] == true;
            let mut levels = Vec::new();
            if thinking["disabled"]["supported"] == true {
                levels.push(ReasoningEffort::Off);
            }
            if adaptive && efforts["supported"] == true {
                levels.extend(
                    ReasoningEffort::ALL
                        .into_iter()
                        .filter(|effort| efforts[effort.as_str()]["supported"] == true),
                );
            }
            caps.adapter.set_reasoning_efforts(levels);
        }
        Ok(caps)
    }

    pub fn capabilities(&self, model: &str) -> Result<CompatibleCapabilities, EngineError> {
        check_model(model)?;
        secret::check(model, self.vendor.token())?;
        let mut caps = CompatibleCapabilities::text_tools(model);
        // https://platform.claude.com/docs/en/models/overview
        if matches!(
            model,
            "claude-fable-5"
                | "claude-fable-5-1"
                | "claude-fable-5-2"
                | "claude-haiku-4-5"
                | "claude-haiku-4-5-20251001"
                | "claude-haiku-5-5"
                | "claude-opus-4-5"
                | "claude-opus-4-5-20251101"
                | "claude-opus-4-6"
                | "claude-opus-4-7"
                | "claude-opus-4-8"
                | "claude-opus-5"
                | "claude-opus-5-5"
                | "claude-sonnet-4-5"
                | "claude-sonnet-4-5-20250929"
                | "claude-sonnet-4-6"
                | "claude-sonnet-5"
                | "claude-sonnet-5-5"
        ) {
            caps.attest_tools(true);
            caps.attest_image_input();
        }
        Ok(caps)
    }
}

fn insert_blocks(messages: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if let Some(last) = messages
        .last_mut()
        .filter(|message| message["role"] == role)
    {
        last["content"].as_array_mut().unwrap().extend(blocks);
    } else {
        messages.push(json!({"role":role,"content":blocks}));
    }
}

#[derive(Default)]
struct Thinking {
    bytes: usize,
    turns: VecDeque<PrivateTurn>,
}

struct PrivateTurn {
    model: String,
    prefix: [u8; 32],
    calls: Vec<ToolCall>,
    assistant_text: String,
    blocks: Vec<Value>,
    bytes: usize,
}

impl Thinking {
    fn record(
        &mut self,
        request: &ImageRequest<'_>,
        calls: &[ToolCall],
        assistant_text: String,
        blocks: Vec<Value>,
    ) -> Result<(), EngineError> {
        let bytes = serde_json::to_vec(&(
            &request.model,
            &request.messages,
            calls,
            &assistant_text,
            &blocks,
        ))
        .map_err(|_| invalid_stream())?
        .len();
        if bytes > MAX_PRIVATE_BYTES {
            return Err(EngineError::new(
                "provider_limit",
                "Anthropic continuation exceeded its private byte limit.",
            ));
        }
        self.bytes += bytes;
        self.turns.push_back(PrivateTurn {
            model: request.model.clone(),
            prefix: request.prefix_fingerprint(request.messages.len())?,
            calls: calls.to_vec(),
            assistant_text,
            blocks,
            bytes,
        });
        while self.bytes > MAX_PRIVATE_BYTES || self.turns.len() > 64 {
            if let Some(prior) = self.turns.pop_front() {
                self.bytes -= prior.bytes;
            }
        }
        Ok(())
    }
}

fn request_body(
    request: &ImageRequest<'_>,
    thinking: &Thinking,
    token: Option<&str>,
) -> Result<Value, EngineError> {
    let mut messages = Vec::new();
    let mut system = Vec::new();
    for (index, message) in request.messages.iter().enumerate() {
        let images = request.parts(index);
        if message.role == Role::System {
            system.push(message.content.as_str());
            continue;
        }
        if message.role == Role::Assistant && !message.tool_calls.is_empty() {
            let prefix = request.prefix_fingerprint(index)?;
            if let Some(turn) = thinking.turns.iter().rev().find(|turn| {
                turn.model == request.model
                    && turn.prefix == prefix
                    && turn.calls == message.tool_calls
                    && turn.assistant_text == message.content
            }) {
                secret::check_values(&turn.blocks, token)?;
                insert_blocks(&mut messages, "assistant", turn.blocks.clone());
                continue;
            }
        }
        let mut blocks = Vec::new();
        let role = match message.role {
            Role::Tool => {
                let id = message
                    .tool_call_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(invalid_request)?;
                blocks
                    .push(json!({"type":"tool_result","tool_use_id":id,"content":message.content}));
                "user"
            }
            Role::Assistant => {
                if !message.content.is_empty() {
                    blocks.push(json!({"type":"text","text":message.content}));
                }
                for call in &message.tool_calls {
                    if !call.arguments.is_object() {
                        return Err(invalid_request());
                    }
                    blocks.push(json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments}));
                }
                "assistant"
            }
            Role::User => {
                if !message.content.is_empty() || images.is_empty() {
                    blocks.push(json!({"type":"text","text":message.content}));
                }
                blocks.extend(images.iter().map(|image| {
                    json!({"type":"image","source":{"type":"base64","media_type":image.mime_type,"data":image.base64_data()}})
                }));
                "user"
            }
            Role::System => unreachable!(),
        };
        if !blocks.is_empty() {
            insert_blocks(&mut messages, role, blocks);
        }
    }
    let mut body = json!({
        "model":request.model,"max_tokens":4096,"messages":messages,"stream":true
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n"));
    }
    if !request.tools.is_empty() {
        body["tools"] = request.tools.iter().map(|definition| json!({
            "name":definition.name,"description":definition.description,"input_schema":definition.parameters
        })).collect::<Vec<_>>().into();
    }
    Ok(body)
}

#[async_trait]
impl Provider for Anthropic {
    fn id(&self) -> &str {
        "anthropic"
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
        let thinking = state.state::<Thinking>()?;
        let token = self.vendor.token();
        let mut body = request_body(request, thinking, token)?;
        if let Some(effort) = reasoning::for_model(&self.reasoning, &request.model) {
            if effort == ReasoningEffort::Off {
                body["thinking"] = json!({"type":"disabled"});
            } else {
                body["thinking"] = json!({"type":"adaptive"});
                body["output_config"] = json!({"effort":effort.as_str()});
            }
        }
        let mut text = String::new();
        let mut filter = PublicText::default();
        let mut output = Output::new(token, images);
        let mut events = Events::default();
        self.vendor
            .sse("v1/messages", &body, images, |bytes| {
                events.accept(bytes, &mut |ModelDelta::Text(fragment)| {
                    text.push_str(&filter.push(&fragment));
                    output.text(fragment, emit)
                })
            })
            .await?;
        let (turn, blocks) = events.finish()?;
        if let Some(blocks) = &blocks {
            output.check_values(blocks)?;
        }
        output.finish(&turn, emit)?;
        if let Some(blocks) = blocks {
            thinking.record(request, &turn.tool_calls, text, blocks)?;
        }
        Ok(turn)
    }
}

enum Block {
    Text(String),
    Thinking {
        text: String,
        signature: String,
    },
    Redacted(String),
    Tool {
        id: String,
        name: String,
        initial: Value,
        partial: String,
    },
}

#[derive(Default)]
struct Events {
    started: bool,
    terminal: bool,
    next_index: u64,
    block: Option<Block>,
    calls: Vec<ToolCall>,
    blocks: Vec<Value>,
    has_thinking: bool,
    ids: HashSet<String>,
    usage: Usage,
    stop_reason: Option<String>,
}

fn bounded_string(value: &Value, length: usize) -> Result<&str, EngineError> {
    value
        .as_str()
        .filter(|text| {
            !text.is_empty() && text.len() <= length && !text.chars().any(char::is_control)
        })
        .ok_or_else(invalid_stream)
}

impl Events {
    fn usage(&mut self, usage: &Value) -> Result<(), EngineError> {
        if let Some(input) = usage["input_tokens"].as_u64() {
            self.usage.input_tokens = Some(
                input
                    .checked_add(usage["cache_creation_input_tokens"].as_u64().unwrap_or(0))
                    .and_then(|n| {
                        n.checked_add(usage["cache_read_input_tokens"].as_u64().unwrap_or(0))
                    })
                    .ok_or_else(invalid_stream)?,
            );
        }
        if let Some(output) = usage["output_tokens"].as_u64() {
            self.usage.output_tokens = Some(output);
        }
        Ok(())
    }

    fn accept(
        &mut self,
        bytes: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<bool, EngineError> {
        let event: Value = serde_json::from_slice(bytes).map_err(|_| invalid_stream())?;
        let kind = event["type"].as_str().ok_or_else(invalid_stream)?;
        match kind {
            "ping" => return Ok(false),
            "error" => return Err(stream_error(event["error"]["type"].as_str())),
            "message_start" if !self.started => {
                if event["message"]["role"] != "assistant"
                    || event["message"]["content"] != json!([])
                {
                    return Err(invalid_stream());
                }
                self.started = true;
                self.usage(&event["message"]["usage"])?;
                return Ok(false);
            }
            _ if !self.started => return Err(invalid_stream()),
            _ => {}
        }
        let index = event["index"].as_u64();
        match kind {
            "message_start" => return Err(invalid_stream()),
            "content_block_start"
                if self.block.is_none()
                    && self.stop_reason.is_none()
                    && index == Some(self.next_index) =>
            {
                let block = &event["content_block"];
                self.block = Some(match block["type"].as_str() {
                    Some("text") => {
                        emit_text(&block["text"], emit)?;
                        Block::Text(block["text"].as_str().ok_or_else(invalid_stream)?.into())
                    }
                    Some("thinking") => {
                        self.has_thinking = true;
                        Block::Thinking {
                            text: block["thinking"].as_str().unwrap_or_default().into(),
                            signature: block["signature"].as_str().unwrap_or_default().into(),
                        }
                    }
                    Some("redacted_thinking") => {
                        self.has_thinking = true;
                        Block::Redacted(block["data"].as_str().ok_or_else(invalid_stream)?.into())
                    }
                    Some("refusal") => {
                        return Err(EngineError::new(
                            "provider_rejected",
                            "Anthropic declined the request.",
                        ))
                    }
                    Some("tool_use") => {
                        if self.calls.len() >= 64 || !block["input"].is_object() {
                            return Err(invalid_stream());
                        }
                        let id = bounded_string(&block["id"], 128)?.to_owned();
                        if !self.ids.insert(id.clone()) {
                            return Err(invalid_stream());
                        }
                        Block::Tool {
                            id,
                            name: bounded_string(&block["name"], 128)?.into(),
                            initial: block["input"].clone(),
                            partial: String::new(),
                        }
                    }
                    _ => return Err(invalid_stream()),
                });
            }
            "content_block_delta" if index == Some(self.next_index) => {
                let delta = &event["delta"];
                match self.block.as_mut().ok_or_else(invalid_stream)? {
                    Block::Text(text) if delta["type"] == "text_delta" => {
                        emit_text(&delta["text"], emit)?;
                        text.push_str(delta["text"].as_str().ok_or_else(invalid_stream)?);
                    }
                    Block::Tool { partial, .. } if delta["type"] == "input_json_delta" => {
                        partial
                            .push_str(delta["partial_json"].as_str().ok_or_else(invalid_stream)?);
                    }
                    Block::Thinking { text, .. } if delta["type"] == "thinking_delta" => {
                        text.push_str(delta["thinking"].as_str().ok_or_else(invalid_stream)?);
                    }
                    Block::Thinking { signature, .. } if delta["type"] == "signature_delta" => {
                        signature.push_str(delta["signature"].as_str().ok_or_else(invalid_stream)?);
                    }
                    _ => return Err(invalid_stream()),
                }
            }
            "content_block_stop" if index == Some(self.next_index) => {
                let block = match self.block.take().ok_or_else(invalid_stream)? {
                    Block::Text(text) => json!({"type":"text","text":text}),
                    Block::Thinking { text, signature } => {
                        if signature.is_empty() {
                            return Err(invalid_stream());
                        }
                        json!({"type":"thinking","thinking":text,"signature":signature})
                    }
                    Block::Redacted(data) => json!({"type":"redacted_thinking","data":data}),
                    Block::Tool {
                        id,
                        name,
                        initial,
                        partial,
                    } => {
                        let arguments: Value = if partial.is_empty() {
                            initial
                        } else {
                            if initial != json!({}) {
                                return Err(invalid_stream());
                            }
                            serde_json::from_str(&partial).map_err(|_| invalid_stream())?
                        };
                        if !arguments.is_object() {
                            return Err(invalid_stream());
                        }
                        let block =
                            json!({"type":"tool_use","id":id,"name":name,"input":arguments});
                        self.calls.push(ToolCall {
                            id,
                            name,
                            arguments,
                        });
                        block
                    }
                };
                self.blocks.push(block);
                self.next_index += 1;
            }
            "message_delta" if self.block.is_none() => {
                self.usage(&event["usage"])?;
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    if self
                        .stop_reason
                        .as_deref()
                        .is_some_and(|prior| prior != reason)
                    {
                        return Err(invalid_stream());
                    }
                    self.stop_reason = Some(reason.into());
                }
            }
            "message_stop" if self.block.is_none() && self.stop_reason.is_some() => {
                self.terminal = true;
                return Ok(true);
            }
            "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_stop"
            | "message_delta" => {
                return Err(invalid_stream());
            }
            _ => {}
        }
        Ok(false)
    }

    fn finish(self) -> Result<(TurnEnd, Option<Vec<Value>>), EngineError> {
        if !self.terminal {
            return Err(invalid_stream());
        }
        match self.stop_reason.as_deref() {
            Some("tool_use") if !self.calls.is_empty() => {}
            Some("end_turn" | "stop_sequence") if self.calls.is_empty() => {}
            Some("max_tokens" | "model_context_window_exceeded") => {
                return Err(EngineError::new(
                    "provider_limit",
                    "Anthropic reached its generation limit.",
                ))
            }
            Some("refusal") => {
                return Err(EngineError::new(
                    "provider_rejected",
                    "Anthropic declined the request.",
                ))
            }
            _ => return Err(invalid_stream()),
        }
        let thinking = (self.has_thinking && !self.calls.is_empty()).then_some(self.blocks);
        Ok((
            TurnEnd {
                tool_calls: self.calls,
                usage: self.usage,
            },
            thinking,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_fixture::{event, fixture, history, model, response};
    use std::{io::Write, sync::mpsc, time::Duration};

    fn start() -> String {
        event(
            json!({"type":"message_start","message":{"content":[],"role":"assistant",
            "usage":{"input_tokens":8,"cache_read_input_tokens":2,"output_tokens":1}}}),
        )
    }

    fn finish(reason: &str) -> String {
        [
            event(json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":5}})),
            event(json!({"type":"message_stop"})),
        ].concat()
    }

    #[tokio::test]
    async fn sends_anthropic_base64_source_and_masks_reflected_stream_errors() {
        let image = crate::vendor_fixture::image();
        let stream = event(
            json!({"type":"error","error":{"type":"invalid_request_error","message":image.base64_data()}}),
        );
        let (origin, server) = fixture(vec![response("200 OK", "text/event-stream", stream)]);
        let provider = Anthropic::connect(&origin, "fixture-token").unwrap();
        assert!(
            provider
                .capabilities("claude-sonnet-4-6")
                .unwrap()
                .adapter
                .image_input
        );
        let unknown = provider
            .stream_with_images(
                &model("claude-unknown"),
                std::slice::from_ref(&image),
                &mut |_| Ok(()),
            )
            .await
            .unwrap_err();
        assert_eq!(unknown.code, "unsupported_capability");
        let err = provider
            .stream_with_images(
                &model("claude-sonnet-4-6"),
                std::slice::from_ref(&image),
                &mut |_| panic!("unexpected delta"),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "provider_stream_error");
        assert!(!format!("{err:?}").contains(image.base64_data()));
        let requests = server.join().unwrap();
        assert_eq!(
            requests[0].body["messages"][0]["content"],
            json!([
                {"type":"text","text":"What is twice two?"},
                {"type":"image","source":{"type":"base64","media_type":image.mime_type,"data":image.base64_data()}}
            ])
        );
    }

    #[tokio::test]
    async fn streams_text_before_finish_and_correlates_fragmented_anthropic_calls() {
        let (seen, wait) = mpsc::channel();
        let (origin, server) = fixture(vec![
            response("200 OK", "application/json", json!({"data":[{"id":"claude-fixture","max_input_tokens":200000,"capabilities":{
                "thinking":{"types":{"adaptive":{"supported":true}}},
                "effort":{"supported":true,"high":{"supported":true}}
            }}]}).to_string()),
            Box::new(move |mut socket| {
                socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
                let prefix = [
                    start(),
                    event(json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"private"}})),
                    event(json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque"}})),
                    event(json!({"type":"content_block_stop","index":0})),
                    event(json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}})),
                    event(json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Checking."}})),
                    event(json!({"type":"content_block_stop","index":1})),
                ].concat();
                socket.write_all(prefix.as_bytes()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                let suffix = [
                    event(json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"call-claude","name":"double","input":{}}})),
                    event(json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"value\":"}})),
                    event(json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"2}"}})),
                    event(json!({"type":"content_block_stop","index":2})),
                    finish("tool_use"),
                ].concat();
                socket.write_all(suffix.as_bytes()).unwrap();
            }),
            response("200 OK", "text/event-stream", [
                start(),
                event(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Four."}})),
                event(json!({"type":"content_block_stop","index":0})),
                finish("end_turn"),
            ].concat()),
        ]);
        let mut configured = crate::ConfiguredProvider::Anthropic(
            Anthropic::connect(&origin, "synthetic-fixture").unwrap(),
        );
        configured
            .configure_reasoning("claude-fixture", Some(ReasoningEffort::High))
            .await
            .unwrap();
        let anthropic = configured.adapter();
        let mut request = model("claude-fixture");
        let mut state = ProviderRunState::default();
        let first = anthropic
            .stream_in_run(&request, &mut state, &mut |ModelDelta::Text(text)| {
                assert_eq!(text, "Checking.");
                seen.send(()).unwrap();
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(first.tool_calls[0].arguments, json!({"value":2}));
        assert_eq!(
            first.usage,
            Usage {
                input_tokens: Some(10),
                output_tokens: Some(5)
            }
        );
        history(&mut request, first.tool_calls.into_iter().next().unwrap());
        let mut public = String::new();
        let second = anthropic
            .stream_in_run(&request, &mut state, &mut |ModelDelta::Text(text)| {
                public.push_str(&text);
                Ok(())
            })
            .await
            .unwrap();
        assert!(second.tool_calls.is_empty());
        assert_eq!(public, "Four.");
        let requests = server.join().unwrap();
        assert!(requests
            .iter()
            .all(|r| r.headers["x-api-key"] == "synthetic-fixture"
                && r.headers["anthropic-version"] == ANTHROPIC_VERSION));
        assert_eq!(requests[0].line, "GET /v1/models?limit=1000 HTTP/1.1");
        assert_eq!(requests[1].line, "POST /v1/messages HTTP/1.1");
        assert_eq!(requests[1].body["system"], "Guide");
        assert_eq!(requests[1].body["thinking"]["type"], "adaptive");
        assert_eq!(requests[1].body["output_config"]["effort"], "high");
        assert_eq!(requests[2].body["output_config"]["effort"], "high");
        assert_eq!(
            requests[1].body["tools"][0]["input_schema"]["type"],
            "object"
        );
        assert_eq!(
            requests[2].body["messages"][2]["content"][0],
            json!({
                "type":"tool_result","tool_use_id":"call-claude","content":"{\"value\":4}"
            })
        );
        assert_eq!(
            requests[2].body["messages"][1]["content"][0],
            json!({"type":"thinking","thinking":"private","signature":"opaque"})
        );
    }

    #[tokio::test]
    async fn repeated_tool_ids_cannot_share_anthropic_thinking_across_runs() {
        const CANARY: &str = "synthetic-fixture";
        fn signed(signature: &str) -> String {
            [
                start(),
                event(json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"private thought"}})),
                event(json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":signature}})),
                event(json!({"type":"content_block_stop","index":0})),
                event(json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"Checking."}})),
                event(json!({"type":"content_block_stop","index":1})),
                event(json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"repeated-call","name":"double","input":{"value":2}}})),
                event(json!({"type":"content_block_stop","index":2})),
                finish("tool_use"),
            ].concat()
        }
        let final_response = [
            start(),
            event(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Four."}})),
            event(json!({"type":"content_block_stop","index":0})),
            finish("end_turn")
        ].concat();
        let (origin, server) = fixture(vec![
            response("200 OK", "text/event-stream", signed("signature-first")),
            response("200 OK", "text/event-stream", signed("signature-second")),
            response("200 OK", "text/event-stream", final_response.clone()),
            response("200 OK", "text/event-stream", final_response.clone()),
            response("200 OK", "text/event-stream", final_response),
            response("200 OK", "text/event-stream", signed(CANARY)),
        ]);
        let anthropic = Anthropic::connect(&origin, CANARY).unwrap();
        let mut a = model("claude-fixture");
        let mut b = a.clone();
        let (mut state_a, mut state_b) = (ProviderRunState::default(), ProviderRunState::default());
        let mut emit_a = |ModelDelta::Text(text): ModelDelta| {
            assert_eq!(text, "Checking.");
            Ok(())
        };
        let mut emit_b = emit_a;
        let (first_a, first_b) = tokio::join!(
            anthropic.stream_in_run(&a, &mut state_a, &mut emit_a),
            anthropic.stream_in_run(&b, &mut state_b, &mut emit_b),
        );
        history(&mut a, first_a.unwrap().tool_calls.remove(0));
        history(&mut b, first_b.unwrap().tool_calls.remove(0));
        assert_eq!(a.messages, b.messages);
        let signature = |state: &mut ProviderRunState| {
            state.state::<Thinking>().unwrap().turns[0].blocks[0]["signature"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let (signature_a, signature_b) = (signature(&mut state_a), signature(&mut state_b));
        assert_ne!(signature_a, signature_b);

        let mut altered = a.clone();
        altered.messages[1].content = "New context".into();
        let a_state = state_a.state::<Thinking>().unwrap();
        assert!(
            !request_body(&ImageRequest::new(&altered, &[]).unwrap(), a_state, None)
                .unwrap()
                .to_string()
                .contains("signature")
        );
        altered.messages[1] = a.messages[1].clone();
        altered.messages[2].content = "Different public assistant text".into();
        assert!(
            !request_body(&ImageRequest::new(&altered, &[]).unwrap(), a_state, None)
                .unwrap()
                .to_string()
                .contains("signature")
        );

        assert_eq!(
            request_body(
                &ImageRequest::new(&a, &[]).unwrap(),
                state_a.state::<Thinking>().unwrap(),
                Some(&signature_a)
            )
            .unwrap_err()
            .code,
            "provider_protocol"
        );
        for (request, state) in [(&a, &mut state_a), (&b, &mut state_b)] {
            anthropic
                .stream_in_run(request, state, &mut |_| Ok(()))
                .await
                .unwrap();
        }
        anthropic.stream(&a, &mut |_| Ok(())).await.unwrap();
        let mut reflected_state = ProviderRunState::default();
        let error = anthropic
            .stream_in_run(&model("claude-fixture"), &mut reflected_state, &mut |_| {
                Ok(())
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "provider_protocol");
        assert!(!error.message.contains(CANARY));
        assert!(reflected_state
            .state::<Thinking>()
            .unwrap()
            .turns
            .is_empty());
        let requests = server.join().unwrap();
        assert!(requests
            .iter()
            .all(|request| !request.body.to_string().contains(CANARY)));
        assert_eq!(
            requests[2].body["messages"][1]["content"][0]["signature"],
            signature_a
        );
        assert_eq!(
            requests[3].body["messages"][1]["content"][0]["signature"],
            signature_b
        );
        assert!(!requests[4].body.to_string().contains("private thought"));
        assert_eq!(
            requests[4].body["messages"][2]["content"][0]["tool_use_id"],
            "repeated-call"
        );
    }

    #[test]
    fn rejects_unverified_terminal_and_masks_vendor_error_details() {
        let mut stream = Events::default();
        assert_eq!(
            stream
                .accept(
                    br#"{"type":"error","error":{"type":"overloaded_error","message":"private"}}"#,
                    &mut |_| Ok(())
                )
                .unwrap_err()
                .code,
            "provider_unavailable"
        );
        assert_eq!(stream.finish().err().unwrap().code, "provider_protocol");
    }
}
