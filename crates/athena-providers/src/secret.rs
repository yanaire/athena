use athena_core::{public_text::PublicText, EngineError, ModelDelta, TurnEnd};
use reqwest::header::HeaderValue;
use serde_json::Value;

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

fn contains_value(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(value) => value.contains(secret),
        Value::Array(items) => items.iter().any(|value| contains_value(value, secret)),
        Value::Object(items) => items
            .iter()
            .any(|(key, value)| key.contains(secret) || contains_value(value, secret)),
        Value::Number(value) => value.to_string().contains(secret),
        Value::Bool(value) => value.to_string().contains(secret),
        Value::Null => "null".contains(secret),
    }
}

pub(crate) fn check_values(values: &[Value], secret: Option<&str>) -> Result<(), EngineError> {
    if secret.is_some_and(|secret| values.iter().any(|value| contains_value(value, secret))) {
        return Err(reflected());
    }
    Ok(())
}

fn check_fragment(
    pending: &mut String,
    fragment: &str,
    secret: &str,
) -> Result<String, EngineError> {
    pending.push_str(fragment);
    check(pending, Some(secret))?;
    let bytes = pending.as_bytes();
    let remaining = (1..=bytes.len().min(secret.len() - 1))
        .rev()
        .find(|length| {
            secret
                .as_bytes()
                .starts_with(&bytes[bytes.len() - length..])
        })
        .unwrap_or(0);
    // The matching suffix can only contain ASCII credential bytes.
    let suffix = pending.split_off(pending.len() - remaining);
    Ok(std::mem::replace(pending, suffix))
}

/// Keep only possible credential prefixes pending across streamed text deltas.
pub(crate) struct Output<'a> {
    secret: Option<&'a str>,
    pending: String,
    public_text: PublicText,
    projected_suffix: String,
}

impl<'a> Output<'a> {
    pub(crate) fn new(secret: Option<&'a str>) -> Self {
        Self {
            secret,
            pending: String::new(),
            public_text: PublicText::default(),
            projected_suffix: String::new(),
        }
    }

    pub(crate) fn text(
        &mut self,
        fragment: String,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        let Some(secret) = self.secret else {
            return emit(ModelDelta::Text(fragment));
        };
        let visible = check_fragment(&mut self.pending, &fragment, secret)?;
        self.check_projected(&visible, secret)?;
        if !visible.is_empty() {
            emit(ModelDelta::Text(visible))?;
        }
        Ok(())
    }

    fn check_projected(&mut self, fragment: &str, secret: &str) -> Result<(), EngineError> {
        // The runtime strips internal reasoning markup before making text public.
        let projected = self.public_text.push(fragment);
        check_fragment(&mut self.projected_suffix, &projected, secret).map(drop)
    }

    pub(crate) fn finish(
        mut self,
        turn: &TurnEnd,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<(), EngineError> {
        if let Some(secret) = self.secret {
            let reflected_usage = [turn.usage.input_tokens, turn.usage.output_tokens]
                .into_iter()
                .flatten()
                .any(|tokens| tokens.to_string().contains(secret));
            if reflected_usage
                || turn.tool_calls.iter().any(|call| {
                    call.id.contains(secret)
                        || call.name.contains(secret)
                        || contains_value(&call.arguments, secret)
                })
            {
                return Err(reflected());
            }
        }
        let pending = std::mem::take(&mut self.pending);
        if let Some(secret) = self.secret {
            self.check_projected(&pending, secret)?;
        }
        if !pending.is_empty() {
            emit(ModelDelta::Text(pending))?;
        }
        Ok(())
    }
}
