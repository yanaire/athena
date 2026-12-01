use std::collections::{BTreeMap, HashSet};

use athena_core::{EngineError, ModelDelta, ToolCall, TurnEnd, Usage};
use serde::Deserialize;
use serde_json::Value;

use crate::{event_stream::EventStream, ChatCompletionsPreset};
const MAX_CALLS: usize = 64;

fn protocol() -> EngineError {
    EngineError::new(
        "provider_protocol",
        "Invalid or incomplete Chat Completions stream",
    )
}

#[derive(Deserialize)]
struct Frame {
    #[serde(default)]
    choices: Vec<Choice>,
    error: Option<Value>,
    usage: Option<WireUsage>,
    x_groq: Option<Value>,
}

#[derive(Deserialize)]
struct GroqMetadata {
    usage: Option<WireUsage>,
}

#[derive(Deserialize)]
struct Choice {
    index: usize,
    #[serde(default)]
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct Delta {
    role: Option<String>,
    content: Option<Content>,
    tool_calls: Option<Vec<WireCall>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Blocks(Vec<Value>),
}

impl Content {
    fn public_text(self, mistral: bool) -> Result<String, EngineError> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Blocks(blocks) if mistral => {
                let mut text = String::new();
                for block in blocks {
                    match block["type"].as_str() {
                        Some("text") => text.push_str(block["text"].as_str().ok_or_else(protocol)?),
                        Some("thinking") => {}
                        _ => return Err(protocol()),
                    }
                }
                Ok(text)
            }
            Self::Blocks(_) => Err(protocol()),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Arguments {
    Fragment(String),
    Object(serde_json::Map<String, Value>),
}

#[derive(Deserialize)]
struct WireCall {
    index: Option<usize>,
    id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    function: Option<Function>,
}

#[derive(Deserialize)]
struct Function {
    name: Option<String>,
    arguments: Option<Arguments>,
}

#[derive(Deserialize)]
struct WireUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub(crate) struct ChatStream {
    frames: EventStream,
    events: Events,
}

#[derive(Default)]
struct Events {
    preset: Option<ChatCompletionsPreset>,
    calls: BTreeMap<usize, PartialCall>,
    usage: Option<Usage>,
    finish_reason: Option<String>,
    terminal: bool,
}

impl ChatStream {
    pub(crate) fn new(preset: Option<ChatCompletionsPreset>) -> Self {
        Self {
            events: Events {
                preset,
                ..Events::default()
            },
            ..Self::default()
        }
    }

    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<bool, EngineError> {
        self.frames.push(bytes, |data| {
            self.events.accept_event(data, emit)?;
            Ok(self.events.terminal)
        })
    }

    pub(crate) fn finish(self) -> Result<TurnEnd, EngineError> {
        self.events.finish()
    }
}

impl Events {
    fn accept_event(
        &mut self,
        data: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        if data == b"[DONE]\n" {
            self.terminal = true;
            return Ok(());
        }
        let frame: Frame = serde_json::from_slice(data).map_err(|_| protocol())?;
        if let Some(error) = frame.error {
            let code = match error["code"].as_u64() {
                Some(429) => Some("rate_limit_exceeded"),
                Some(401 | 403) => Some("invalid_api_key"),
                Some(500..=599) => Some("server_error"),
                _ => error["code"].as_str().or_else(|| error["type"].as_str()),
            };
            return Err(crate::vendor::stream_error(code));
        }
        let usage = match (frame.usage, frame.x_groq) {
            (None, Some(metadata)) if self.preset == Some(ChatCompletionsPreset::Groq) => {
                serde_json::from_value::<GroqMetadata>(metadata)
                    .map_err(|_| protocol())?
                    .usage
            }
            (usage, _) => usage,
        };
        if let Some(usage) = usage {
            if self.usage.is_some() {
                return Err(protocol());
            }
            self.usage = Some(Usage {
                input_tokens: usage.prompt_tokens,
                output_tokens: usage.completion_tokens,
            });
        }
        if frame.choices.len() > 1 {
            return Err(protocol());
        }
        for choice in frame.choices {
            if choice.index != 0
                || self.finish_reason.is_some()
                || choice
                    .delta
                    .role
                    .as_deref()
                    .is_some_and(|role| role != "assistant")
            {
                return Err(protocol());
            }
            let mistral = self.preset == Some(ChatCompletionsPreset::Mistral);
            for call in choice.delta.tool_calls.unwrap_or_default() {
                self.accept_call(call, mistral)?;
            }
            if let Some(content) = choice.delta.content {
                let text = content.public_text(mistral)?;
                if !text.is_empty() {
                    emit(ModelDelta::Text(text))?;
                }
            }
            self.finish_reason = choice.finish_reason;
        }
        Ok(())
    }

    fn accept_call(&mut self, delta: WireCall, mistral: bool) -> Result<(), EngineError> {
        if delta.kind.as_deref().is_some_and(|kind| kind != "function") {
            return Err(protocol());
        }
        let id = delta
            .id
            .filter(|id| !mistral || (!id.is_empty() && id != "null"));
        let index = match delta.index {
            Some(index) => index,
            None if mistral => {
                if let Some(id) = &id {
                    self.calls
                        .iter()
                        .find_map(|(index, call)| (&call.id == id).then_some(*index))
                        .unwrap_or(self.calls.len())
                } else if self.calls.len() <= 1 {
                    self.calls.keys().next().copied().unwrap_or(0)
                } else {
                    return Err(protocol());
                }
            }
            None => return Err(protocol()),
        };
        if index >= MAX_CALLS {
            return Err(EngineError::new(
                "provider_limit",
                "Chat Completions exceeded the tool call limit",
            ));
        }
        let call = self.calls.entry(index).or_default();
        if let Some(id) = id {
            if mistral && !call.id.is_empty() {
                if call.id != id {
                    return Err(protocol());
                }
            } else {
                call.id.push_str(&id);
            }
        }
        if let Some(function) = delta.function {
            if let Some(name) = function.name {
                if !mistral || call.name != name {
                    call.name.push_str(&name);
                }
            }
            match function.arguments {
                Some(Arguments::Fragment(fragment)) => call.arguments.push_str(&fragment),
                Some(Arguments::Object(object)) if mistral && call.arguments.is_empty() => {
                    call.arguments = Value::Object(object).to_string();
                }
                Some(Arguments::Object(_)) => return Err(protocol()),
                None => {}
            }
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<TurnEnd, EngineError> {
        if !self.terminal {
            return Err(protocol());
        }
        match self.finish_reason.as_deref() {
            Some("stop") if self.calls.is_empty() => {}
            Some("tool_calls") if !self.calls.is_empty() => {}
            Some("model_length") if self.preset == Some(ChatCompletionsPreset::Mistral) => {
                return Err(EngineError::new(
                    "provider_limit",
                    "Mistral reached the model context limit",
                ));
            }
            Some("error") if self.preset == Some(ChatCompletionsPreset::Mistral) => {
                return Err(EngineError::new(
                    "provider_stream_error",
                    "Mistral interrupted generation",
                ));
            }
            Some("length") => {
                return Err(EngineError::new(
                    "provider_limit",
                    "Chat Completions reached the generation limit",
                ));
            }
            Some("content_filter") => {
                return Err(EngineError::new(
                    "provider_rejected",
                    "Chat Completions filtered the response",
                ));
            }
            Some("insufficient_system_resource")
                if self.preset == Some(ChatCompletionsPreset::DeepSeek) =>
            {
                return Err(EngineError::new(
                    "provider_unavailable",
                    "DeepSeek lacked inference resources",
                ));
            }
            Some("aborted") if self.preset == Some(ChatCompletionsPreset::DeepSeek) => {
                return Err(EngineError::new(
                    "provider_stream_error",
                    "DeepSeek interrupted generation",
                ));
            }
            _ => return Err(protocol()),
        }
        let mut calls = Vec::new();
        let mut ids = HashSet::new();
        for (index, mut call) in self.calls {
            if self.preset == Some(ChatCompletionsPreset::Mistral) && call.id.is_empty() {
                // Mistral can omit its ID while consistently identifying the call by index.
                call.id = uuid::Uuid::new_v4().simple().to_string()[..9].to_owned();
            }
            if index != calls.len()
                || call.id.is_empty()
                || call.id.len() > 128
                || call.id.chars().any(char::is_control)
                || !ids.insert(call.id.clone())
                || call.name.is_empty()
            {
                return Err(protocol());
            }
            let arguments: Value = serde_json::from_str(&call.arguments).map_err(|_| protocol())?;
            if !arguments.is_object() {
                return Err(protocol());
            }
            calls.push(ToolCall {
                id: call.id,
                name: call.name,
                arguments,
            });
        }
        Ok(TurnEnd {
            tool_calls: calls,
            usage: self.usage.unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ChatCompletionsPreset, ChatStream};
    use athena_core::ModelDelta;

    #[test]
    fn accepts_split_utf8_bom_and_mixed_sse_line_endings() {
        let input = concat!(
            "\u{feff}: frame\r\n",
            "data: {\"choices\":[{\"index\":0,\r",
            "data: \"delta\":{\"content\":\"안녕\"},\"finish_reason\":\"stop\"}]}\r\r",
            "data: [DONE]\r\n\r\n"
        );
        let mut stream = ChatStream::default();
        let mut text = String::new();
        for byte in input.as_bytes() {
            if stream
                .push(std::slice::from_ref(byte), &mut |ModelDelta::Text(
                    fragment,
                )| {
                    text.push_str(&fragment);
                    Ok(())
                })
                .unwrap()
            {
                break;
            }
        }
        assert!(stream.finish().is_ok());
        assert_eq!(text, "안녕");
    }

    #[test]
    fn deepseek_terminal_failures_never_complete_a_turn() {
        for (reason, expected) in [
            ("insufficient_system_resource", "provider_unavailable"),
            ("aborted", "provider_stream_error"),
        ] {
            let input = format!(
                "data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{reason}\"}}]}}\n\ndata: [DONE]\n\n"
            );
            for (preset, expected) in [
                (Some(ChatCompletionsPreset::DeepSeek), expected),
                (None, "provider_protocol"),
            ] {
                let mut stream = ChatStream::new(preset);
                assert!(stream.push(input.as_bytes(), &mut |_| Ok(())).unwrap());
                assert_eq!(stream.finish().unwrap_err().code, expected);
            }
        }
    }
}
