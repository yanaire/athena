use athena_core::{EngineError, ModelDelta, ToolCall, TurnEnd, Usage};
use serde::Deserialize;
use serde_json::Value;

const MAX_FRAME: usize = 1 << 20;
const MAX_STREAM: usize = 8 << 20;
const MAX_CALLS: usize = 64;

fn protocol() -> EngineError {
    EngineError::new(
        "provider_protocol",
        "Invalid or incomplete Ollama chat stream",
    )
}

#[derive(Deserialize)]
struct Frame {
    done: Option<bool>,
    done_reason: Option<String>,
    error: Option<String>,
    message: Option<AssistantMessage>,
    prompt_eval_count: Option<u64>,
    eval_count: Option<u64>,
}

#[derive(Deserialize)]
struct AssistantMessage {
    role: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<WireCall>,
}

#[derive(Deserialize)]
struct WireCall {
    #[serde(default)]
    id: String,
    function: Function,
}

#[derive(Deserialize)]
struct Function {
    name: String,
    arguments: Value,
}

/// NDJSON rows and UTF-8 code points can be split at arbitrary byte boundaries.
#[derive(Default)]
pub(crate) struct ChatStream {
    assistant_turn: usize,
    partial: Vec<u8>,
    received: usize,
    calls: Vec<ToolCall>,
    usage: Option<Usage>,
}

impl ChatStream {
    pub(crate) fn new(assistant_turn: usize) -> Self {
        Self {
            assistant_turn,
            ..Self::default()
        }
    }

    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_STREAM {
            return Err(EngineError::new(
                "provider_limit",
                "Ollama stream exceeded byte limit",
            ));
        }
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.partial.len().saturating_add(piece.len()) > MAX_FRAME {
                return Err(EngineError::new(
                    "provider_limit",
                    "Ollama stream frame exceeded byte limit",
                ));
            }
            self.partial.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                self.accept_row(emit)?;
            }
        }
        Ok(())
    }

    fn accept_row(
        &mut self,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        if self.partial.iter().all(u8::is_ascii_whitespace) {
            self.partial.clear();
            return Ok(());
        }
        if self.usage.is_some() {
            return Err(protocol());
        }
        let frame: Frame = serde_json::from_slice(&self.partial).map_err(|_| protocol())?;
        self.partial.clear();
        if frame.error.is_some() {
            return Err(EngineError::new(
                "provider_stream_error",
                "Ollama reported an inference error",
            ));
        }
        let done = frame.done.ok_or_else(protocol)?;
        let message = frame.message.ok_or_else(protocol)?;
        if message.role != "assistant" {
            return Err(protocol());
        }
        if self.calls.len().saturating_add(message.tool_calls.len()) > MAX_CALLS {
            return Err(EngineError::new(
                "provider_limit",
                "Ollama exceeded the per-turn tool call limit",
            ));
        }
        for call in message.tool_calls {
            if call.function.name.is_empty() || !call.function.arguments.is_object() {
                return Err(protocol());
            }
            // Older servers omit IDs. Keep synthesized IDs distinct when a later turn
            // serializes multiple tool exchanges back to the provider.
            let id = if call.id.is_empty() {
                format!("ollama-call-{}-{}", self.assistant_turn, self.calls.len())
            } else {
                call.id
            };
            if self.calls.iter().any(|existing| existing.id == id) {
                return Err(protocol());
            }
            self.calls.push(ToolCall {
                id,
                name: call.function.name,
                arguments: call.function.arguments,
            });
        }
        if !message.content.is_empty() {
            emit(ModelDelta::Text(message.content))?;
        }
        if done {
            match frame.done_reason.as_deref() {
                None | Some("" | "stop") => {}
                Some("length") => {
                    return Err(EngineError::new(
                        "provider_limit",
                        "Ollama reached its generation limit",
                    ))
                }
                _ => return Err(protocol()),
            }
            self.usage = Some(Usage {
                input_tokens: frame.prompt_eval_count,
                output_tokens: frame.eval_count,
            });
        }
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.accept_row(emit)?;
        Ok(TurnEnd {
            tool_calls: self.calls,
            usage: self.usage.ok_or_else(protocol)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fragmented_utf8_calls_and_terminal_usage() {
        let bytes = concat!(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"안녕\"},\"done\":false}\r\n",
            "{\"message\":{\"role\":\"assistant\",\"tool_calls\":[{\"function\":{\"name\":\"stats\",\"arguments\":{\"x\":2}}}]},\"done\":false}\n",
            "{\"message\":{\"role\":\"assistant\"},\"done\":true,\"eval_count\":4,\"prompt_eval_count\":2}"
        ).as_bytes();
        let mut stream = ChatStream::new(2);
        let mut text = String::new();
        let mut emit = |ModelDelta::Text(delta)| {
            text.push_str(&delta);
            Ok(())
        };
        for byte in bytes {
            stream.push(std::slice::from_ref(byte), &mut emit).unwrap();
        }
        let result = stream.finish(&mut emit).unwrap();
        assert_eq!(text, "안녕");
        assert_eq!(result.tool_calls[0].id, "ollama-call-2-0");
        assert_eq!(result.tool_calls[0].arguments, json!({"x":2}));
        assert_eq!(result.usage.output_tokens, Some(4));
        assert_eq!(result.usage.input_tokens, Some(2));
    }

    #[test]
    fn rejects_partial_invalid_or_oversized_rows_and_server_errors() {
        let done = r#"{"message":{"role":"assistant"},"done":true}"#;
        for input in [
            r#"{"message":{"role":"assistant"},"done":false}"#.into(),
            r#"{"error":"sensitive body"}"#.into(),
            r#"{"message":{"role":"user"},"done":true}"#.into(),
            r#"{"message":{"role":"assistant"},"done":true,"done_reason":"length"}"#.into(),
            r#"{"message":{"role":"assistant"},"done":true,"done_reason":"connection_closed"}"#.into(),
            r#"{"message":{"role":"assistant","tool_calls":[{"function":{"name":"f","arguments":"oops"}}]},"done":true}"#.into(),
            format!("{done}\n{done}"),
            "x".repeat(MAX_FRAME + 1),
        ] {
            let mut stream = ChatStream::default();
            let outcome = stream.push(input.as_bytes(), &mut |_| Ok(())).and_then(|_| stream.finish(&mut |_| Ok(())));
            assert!(outcome.is_err());
            assert!(!outcome.err().unwrap().to_string().contains("sensitive"));
        }
    }

    #[test]
    fn propagates_consumer_errors_before_running_tools() {
        let mut stream = ChatStream::default();
        let frame = br#"{"message":{"role":"assistant","content":"hello"},"done":true}"#;
        stream.push(frame, &mut |_| Ok(())).unwrap();
        assert!(stream
            .finish(&mut |_| Err(EngineError::new("cancelled", "Cancelled")))
            .is_err());
    }
}
