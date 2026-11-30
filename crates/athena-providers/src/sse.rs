use std::collections::{BTreeMap, HashSet};

use athena_core::{EngineError, ModelDelta, ToolCall, TurnEnd, Usage};
use serde::Deserialize;
use serde_json::Value;

const MAX_FRAME: usize = 1 << 20;
const MAX_STREAM: usize = 8 << 20;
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
    row: Vec<u8>,
    data: Vec<u8>,
    received: usize,
    calls: BTreeMap<usize, PartialCall>,
    usage: Option<Usage>,
    finish_reason: Option<String>,
    terminal: bool,
    first_row_read: bool,
    after_cr: bool,
}

impl ChatStream {
    /// Returns true when a complete terminal event has been received.
    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<bool, EngineError> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_STREAM {
            return Err(EngineError::new(
                "provider_limit",
                "Chat Completions stream exceeded byte limit",
            ));
        }
        for piece in bytes.split_inclusive(|byte| matches!(*byte, b'\n' | b'\r')) {
            if self.after_cr && piece == b"\n" {
                self.after_cr = false;
                continue;
            }
            let end = piece.last().copied();
            self.after_cr = end == Some(b'\r');
            if self.row.len() + self.data.len() + piece.len() > MAX_FRAME {
                return Err(EngineError::new(
                    "provider_limit",
                    "Chat Completions frame exceeded byte limit",
                ));
            }
            self.row.extend_from_slice(piece);
            if matches!(end, Some(b'\n' | b'\r')) {
                let row = &self.row[..self.row.len() - 1];
                let row = if self.first_row_read {
                    row
                } else {
                    self.first_row_read = true;
                    row.strip_prefix(b"\xef\xbb\xbf").unwrap_or(row)
                };
                if row.is_empty() {
                    let data = std::mem::take(&mut self.data);
                    if !data.is_empty() {
                        self.accept_event(&data, emit)?;
                    }
                } else if let Some(data) = row
                    .strip_prefix(b"data:")
                    .or_else(|| (row == b"data").then_some(&[][..]))
                {
                    let data = data.strip_prefix(b" ").unwrap_or(data);
                    self.data.extend_from_slice(data);
                    self.data.push(b'\n');
                }
                self.row.clear();
                if self.terminal {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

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
        if let Some(usage) = frame.usage {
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
    use super::ChatStream;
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
}
