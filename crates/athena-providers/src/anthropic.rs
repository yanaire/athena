use std::{
    collections::{HashSet, VecDeque},
    sync::Mutex,
};

use async_trait::async_trait;
use athena_core::{
    EngineError, ModelDelta, ModelRequest, Provider, Role, ToolCall, TurnEnd, Usage,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    vendor::{check_model, emit_text, invalid_request, invalid_stream, stream_error, Vendor},
    CompatibleCapabilities,
};

const ORIGIN: &str = "https://api.anthropic.com/";
const ANTHROPIC_VERSION: &str = "2023-06-01";

const MAX_PRIVATE_BYTES: usize = 2 << 20;

pub struct Anthropic {
    vendor: Vendor,
    thinking: Mutex<Thinking>,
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
}

impl Anthropic {
    pub fn new(api_key: &str) -> Result<Self, EngineError> {
        Self::connect(ORIGIN, api_key)
    }

    fn connect(origin: &str, key: &str) -> Result<Self, EngineError> {
        Ok(Self {
            vendor: Vendor::new(
                "Anthropic",
                origin,
                "x-api-key",
                key,
                Some(("anthropic-version", ANTHROPIC_VERSION)),
            )?,
            thinking: Mutex::default(),
        })
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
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
            .map(|entry| entry.id)
            .filter(|name| check_model(name).is_ok())
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    pub fn capabilities(&self, model: &str) -> Result<CompatibleCapabilities, EngineError> {
        check_model(model)?;
        Ok(CompatibleCapabilities::text_tools(model))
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
    calls: Vec<ToolCall>,
    blocks: Vec<Value>,
    bytes: usize,
}

impl Thinking {
    fn record(&mut self, turn: PrivateTurn) {
        self.bytes += turn.bytes;
        self.turns.push_back(turn);
        while self.bytes > MAX_PRIVATE_BYTES || self.turns.len() > 64 {
            if let Some(prior) = self.turns.pop_front() {
                self.bytes -= prior.bytes;
            }
        }
    }
}

fn request_body(request: &ModelRequest, thinking: &Thinking) -> Result<Value, EngineError> {
    let mut messages = Vec::new();
    let mut system = Vec::new();
    for message in &request.messages {
        if message.role == Role::System {
            system.push(message.content.as_str());
            continue;
        }
        if message.role == Role::Assistant && !message.tool_calls.is_empty() {
            if let Some(turn) = thinking
                .turns
                .iter()
                .find(|turn| turn.calls == message.tool_calls)
            {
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
                blocks.push(json!({"type":"text","text":message.content}));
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
        check_model(&request.model)?;
        let body = {
            let thinking = self.thinking.lock().map_err(|_| invalid_request())?;
            request_body(request, &thinking)?
        };
        let mut events = Events::default();
        self.vendor
            .sse("v1/messages", &body, |bytes| events.accept(bytes, emit))
            .await?;
        let (turn, thinking) = events.finish()?;
        if let Some(thinking) = thinking {
            self.thinking
                .lock()
                .map_err(|_| invalid_request())?
                .record(thinking);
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

    fn finish(self) -> Result<(TurnEnd, Option<PrivateTurn>), EngineError> {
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
        let thinking = if self.has_thinking && !self.calls.is_empty() {
            let bytes = serde_json::to_vec(&self.blocks)
                .map_err(|_| invalid_stream())?
                .len();
            if bytes > MAX_PRIVATE_BYTES {
                return Err(EngineError::new(
                    "provider_limit",
                    "Anthropic continuation exceeded its private byte limit.",
                ));
            }
            Some(PrivateTurn {
                calls: self.calls.clone(),
                blocks: self.blocks,
                bytes,
            })
        } else {
            None
        };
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
    async fn streams_text_before_finish_and_correlates_fragmented_anthropic_calls() {
        let (seen, wait) = mpsc::channel();
        let (origin, server) = fixture(vec![
            response("200 OK", "application/json", json!({"data":[{"id":"claude-fixture"}]}).to_string()),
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
        let anthropic = Anthropic::connect(&origin, "synthetic-fixture").unwrap();
        assert_eq!(anthropic.models().await.unwrap(), ["claude-fixture"]);
        let mut request = model("claude-fixture");
        let first = anthropic
            .stream(&request, &mut |ModelDelta::Text(text)| {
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
            .stream(&request, &mut |ModelDelta::Text(text)| {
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
