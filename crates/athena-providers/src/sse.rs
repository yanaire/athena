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
    content: Option<String>,
    tool_calls: Option<Vec<WireCall>>,
}

#[derive(Deserialize)]
struct WireCall {
    index: usize,
    id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    function: Option<Function>,
}

#[derive(Deserialize)]
struct Function {
    name: Option<String>,
    arguments: Option<String>,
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
        if frame.error.is_some() {
            return Err(EngineError::new(
                "provider_stream_error",
                "Chat Completions reported an inference error",
            ));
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
            for delta in choice.delta.tool_calls.unwrap_or_default() {
                if delta.index >= MAX_CALLS {
                    return Err(EngineError::new(
                        "provider_limit",
                        "Chat Completions exceeded the tool call limit",
                    ));
                }
                if delta.kind.as_deref().is_some_and(|kind| kind != "function") {
                    return Err(protocol());
                }
                let call = self.calls.entry(delta.index).or_default();
                if let Some(id) = delta.id {
                    call.id.push_str(&id);
                }
                if let Some(function) = delta.function {
                    if let Some(name) = function.name {
                        call.name.push_str(&name);
                    }
                    if let Some(arguments) = function.arguments {
                        call.arguments.push_str(&arguments);
                    }
                }
            }
            if let Some(text) = choice.delta.content.filter(|text| !text.is_empty()) {
                emit(ModelDelta::Text(text))?;
            }
            self.finish_reason = choice.finish_reason;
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
        for (index, call) in self.calls {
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
