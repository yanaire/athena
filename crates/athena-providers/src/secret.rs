use athena_core::{public_text::PublicText, EngineError, ImagePart, ModelDelta, TurnEnd};
use reqwest::header::HeaderValue;
use serde_json::Value;
use std::collections::HashSet;

const IMAGE_BLOCK: usize = 32;

pub(crate) fn token(header: &HeaderValue) -> Option<&str> {
    header
        .to_str()
        .ok()
        .map(|value| value.strip_prefix("Bearer ").unwrap_or(value))
        .filter(|value| !value.is_empty())
}

pub(crate) fn contains(value: &str, secret: Option<&str>) -> bool {
    secret.is_some_and(|secret| value.contains(secret))
}

pub(crate) fn check(value: &str, secret: Option<&str>) -> Result<(), EngineError> {
    if contains(value, secret) {
        return Err(reflected());
    }
    Ok(())
}

fn reflected() -> EngineError {
    EngineError::new(
        "provider_protocol",
        "Provider response contained restricted data.",
    )
}

fn contains_value(value: &Value, restricted: &impl Fn(&str) -> bool) -> bool {
    match value {
        Value::String(value) => restricted(value),
        Value::Array(items) => items.iter().any(|value| contains_value(value, restricted)),
        Value::Object(items) => items
            .iter()
            .any(|(key, value)| restricted(key) || contains_value(value, restricted)),
        Value::Number(value) => restricted(&value.to_string()),
        Value::Bool(value) => restricted(&value.to_string()),
        Value::Null => restricted("null"),
    }
}

pub(crate) fn check_values(values: &[Value], secret: Option<&str>) -> Result<(), EngineError> {
    if secret.is_some_and(|secret| {
        values
            .iter()
            .any(|value| contains_value(value, &|text| text.contains(secret)))
    }) {
        return Err(reflected());
    }
    Ok(())
}

struct Restricted<'a> {
    secret: Option<&'a str>,
    image_blocks: HashSet<&'a [u8]>,
}

impl Restricted<'_> {
    fn contains(&self, value: &str) -> bool {
        contains(value, self.secret)
            || (!self.image_blocks.is_empty()
                && value
                    .as_bytes()
                    .windows(IMAGE_BLOCK)
                    .any(|block| self.image_blocks.contains(block)))
    }

    fn check_fragment(&self, pending: &mut String, fragment: &str) -> Result<String, EngineError> {
        pending.push_str(fragment);
        if self.contains(pending) {
            return Err(reflected());
        }
        let bytes = pending.as_bytes();
        let secret_suffix = self
            .secret
            .and_then(|secret| {
                (1..=bytes.len().min(secret.len() - 1))
                    .rev()
                    .find(|length| {
                        secret
                            .as_bytes()
                            .starts_with(&bytes[bytes.len() - length..])
                    })
            })
            .unwrap_or(0);
        let image_suffix = if self.image_blocks.is_empty() {
            0
        } else {
            // Hold enough to cover any split of a span containing a whole indexed block.
            bytes
                .iter()
                .rev()
                .take(2 * (IMAGE_BLOCK - 1))
                .take_while(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(byte))
                .count()
        };
        // Both suffix lengths count only ASCII bytes.
        let suffix = pending.split_off(pending.len() - secret_suffix.max(image_suffix));
        Ok(std::mem::replace(pending, suffix))
    }
}

/// Hold possible credential or image-payload fragments across streamed text deltas.
pub(crate) struct Output<'a> {
    restricted: Restricted<'a>,
    pending: String,
    public_text: PublicText,
    projected_suffix: String,
}

impl<'a> Output<'a> {
    pub(crate) fn new(secret: Option<&'a str>, images: &'a [ImagePart]) -> Self {
        // shortcut: reflect detection covers contiguous canonical base64 spans of at least 63 bytes, index shorter spans if the output contract requires them.
        let image_blocks = images
            .iter()
            .flat_map(|image| image.base64_data().as_bytes().as_chunks::<IMAGE_BLOCK>().0)
            .map(|block| block.as_slice())
            .collect();
        Self {
            restricted: Restricted {
                secret,
                image_blocks,
            },
            pending: String::new(),
            public_text: PublicText::default(),
            projected_suffix: String::new(),
        }
    }

    pub(crate) fn check(&self, value: &str) -> Result<(), EngineError> {
        if self.restricted.contains(value) {
            return Err(reflected());
        }
        Ok(())
    }

    pub(crate) fn check_values(&self, values: &[Value]) -> Result<(), EngineError> {
        if values
            .iter()
            .any(|value| contains_value(value, &|text| self.restricted.contains(text)))
        {
            return Err(reflected());
        }
        Ok(())
    }

    pub(crate) fn text(
        &mut self,
        fragment: String,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        if self.restricted.secret.is_none() && self.restricted.image_blocks.is_empty() {
            return emit(ModelDelta::Text(fragment));
        }
        let visible = self
            .restricted
            .check_fragment(&mut self.pending, &fragment)?;
        self.check_projected(&visible)?;
        if !visible.is_empty() {
            emit(ModelDelta::Text(visible))?;
        }
        Ok(())
    }

    fn check_projected(&mut self, fragment: &str) -> Result<(), EngineError> {
        // The runtime strips internal reasoning markup before making text public.
        let projected = self.public_text.push(fragment);
        self.restricted
            .check_fragment(&mut self.projected_suffix, &projected)
            .map(drop)
    }

    pub(crate) fn finish(
        mut self,
        turn: &TurnEnd,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        let reflected_usage = [turn.usage.input_tokens, turn.usage.output_tokens]
            .into_iter()
            .flatten()
            .any(|tokens| contains(&tokens.to_string(), self.restricted.secret));
        if reflected_usage
            || turn.tool_calls.iter().any(|call| {
                self.restricted.contains(&call.id)
                    || self.restricted.contains(&call.name)
                    || contains_value(&call.arguments, &|text| self.restricted.contains(text))
            })
        {
            return Err(reflected());
        }
        let pending = std::mem::take(&mut self.pending);
        if !pending.is_empty() {
            self.check_projected(&pending)?;
        }
        if !pending.is_empty() {
            emit(ModelDelta::Text(pending))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use athena_core::{ToolCall, Usage};
    use serde_json::json;

    #[test]
    fn rejects_reflected_image_suffix_in_nested_tool_arguments() {
        let image = crate::vendor_fixture::image();
        let suffix = &image.base64_data()[35..];
        assert!(suffix.len() >= 63);
        let turn = TurnEnd {
            tool_calls: vec![ToolCall {
                id: "fixture-call".into(),
                name: "extract".into(),
                arguments: json!({"parts":[{"payload":suffix}]}),
            }],
            usage: Usage::default(),
        };
        let error = Output::new(None, std::slice::from_ref(&image))
            .finish(&turn, &mut |_| panic!("unexpected delta"))
            .unwrap_err();
        assert_eq!(error.code, "provider_protocol");
        assert!(!format!("{error:?}").contains(suffix));
    }
}
