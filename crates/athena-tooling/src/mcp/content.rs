use super::protocol_error;
use athena_core::EngineError;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use url::Url;

pub(crate) const MAX_ITEMS: usize = 64;

#[derive(Clone, Copy)]
pub(crate) enum Request<'a> {
    ListResources,
    ReadResource(&'a str),
    ListPrompts,
    GetPrompt(&'a str, &'a Value),
}

pub(crate) fn bounded_text(value: Option<&Value>, limit: usize) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| valid_text(text, limit))
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

fn valid_uri(uri: &str) -> bool {
    valid_text(uri, 2048)
        && !uri.chars().any(char::is_whitespace)
        && !uri.as_bytes().windows(3).any(|triplet| {
            triplet[0] == b'%'
                && ((matches!(triplet[1], b'0' | b'1') && triplet[2].is_ascii_hexdigit())
                    || (triplet[1] == b'7' && matches!(triplet[2], b'f' | b'F')))
        })
        && Url::parse(uri).is_ok()
}

fn optional_string(value: &Value, key: &str) -> bool {
    value.get(key).is_none_or(Value::is_string)
}

fn resource(value: &Value) -> bool {
    value["uri"].as_str().is_some_and(valid_uri)
        && bounded_text(value.get("name"), 256).is_some()
        && optional_string(value, "description")
        && optional_string(value, "mimeType")
}

fn resource_content(value: &Value) -> bool {
    value["uri"].as_str().is_some_and(valid_uri)
        && optional_string(value, "mimeType")
        && match (value.get("text"), value.get("blob")) {
            (Some(text), None) => text.is_string(),
            (None, Some(blob)) => blob.is_string(),
            _ => false,
        }
}

fn prompt(value: &Value) -> bool {
    bounded_text(value.get("name"), 128).is_some()
        && optional_string(value, "description")
        && value.get("arguments").is_none_or(|items| {
            items.as_array().is_some_and(|items| {
                let mut names = BTreeSet::new();
                items.len() <= MAX_ITEMS
                    && items.iter().all(|item| {
                        bounded_text(item.get("name"), 128).is_some_and(|name| names.insert(name))
                            && optional_string(item, "description")
                            && item.get("required").is_none_or(Value::is_boolean)
                    })
            })
        })
}

fn message(value: &Value) -> bool {
    let content = &value["content"];
    matches!(value["role"].as_str(), Some("assistant" | "user"))
        && match content["type"].as_str() {
            Some("text") => content["text"].is_string(),
            Some("image" | "audio") => {
                content["data"].is_string() && content["mimeType"].is_string()
            }
            Some("resource") => resource_content(&content["resource"]),
            Some("resource_link") => resource(content),
            _ => false,
        }
}

impl Request<'_> {
    pub(crate) fn capability(self) -> &'static str {
        match self {
            Self::ListResources | Self::ReadResource(_) => "resources",
            Self::ListPrompts | Self::GetPrompt(_, _) => "prompts",
        }
    }

    pub(crate) fn list_key(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::ListResources => Some(("resources", "uri")),
            Self::ListPrompts => Some(("prompts", "name")),
            _ => None,
        }
    }

    pub(crate) fn rpc(self) -> Result<(&'static str, Value), EngineError> {
        match self {
            Self::ListResources => Ok(("resources/list", json!({}))),
            Self::ListPrompts => Ok(("prompts/list", json!({}))),
            Self::ReadResource(uri) if valid_uri(uri) => Ok(("resources/read", json!({"uri":uri}))),
            Self::GetPrompt(name, args)
                if valid_text(name, 128)
                    && args.as_object().is_some_and(|args| {
                        args.len() <= MAX_ITEMS
                            && args.iter().all(|(name, value)| {
                                valid_text(name, 128)
                                    && value.as_str().is_some_and(|s| s.len() <= 8192)
                            })
                    }) =>
            {
                Ok(("prompts/get", json!({"name":name,"arguments":args})))
            }
            _ => Err(EngineError::new(
                "mcp_invalid_input",
                "Expected a bounded MCP resource URI or prompt and string arguments.",
            )),
        }
    }

    pub(crate) fn validate(self, result: Value) -> Result<Value, EngineError> {
        let (field, valid): (&str, fn(&Value) -> bool) = match self {
            Self::ListResources => ("resources", resource),
            Self::ReadResource(_) => ("contents", resource_content),
            Self::ListPrompts => ("prompts", prompt),
            Self::GetPrompt(_, _) => ("messages", message),
        };
        let items = result[field]
            .as_array()
            .filter(|items| items.len() <= MAX_ITEMS && items.iter().all(valid))
            .ok_or_else(protocol_error)?;
        if let Self::ReadResource(uri) = self {
            if items.is_empty() || items.iter().any(|item| item["uri"] != uri) {
                return Err(protocol_error());
            }
        }
        if let Some((_, key)) = self.list_key() {
            let mut seen = BTreeSet::new();
            if items.iter().any(|item| !seen.insert(item[key].as_str())) {
                return Err(protocol_error());
            }
        }
        if matches!(self, Self::GetPrompt(_, _)) && !optional_string(&result, "description") {
            return Err(protocol_error());
        }
        Ok(result)
    }
}
