//! The object-root subset of Athena's external MCP validator.
//! Schema evaluation never resolves references or executes patterns.

use super::{error, EngineError, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Object,
    Array,
    String,
    Number,
    Integer,
    Boolean,
    Null,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Schema {
    #[serde(rename = "type")]
    kind: Option<Kind>,
    #[serde(default)]
    properties: BTreeMap<String, Schema>,
    #[serde(default)]
    required: Vec<String>,
    additional_properties: Option<bool>,
    items: Option<Box<Schema>>,
    #[serde(rename = "enum")]
    choices: Option<Vec<Value>>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    min_length: Option<usize>,
    max_length: Option<usize>,
    min_items: Option<usize>,
    max_items: Option<usize>,
    #[serde(default, rename = "description")]
    _description: String,
    #[serde(default, rename = "title")]
    _title: String,
    #[serde(rename = "$schema")]
    _dialect: Option<String>,
    #[serde(rename = "default")]
    _default: Option<Value>,
    #[serde(rename = "examples")]
    _examples: Option<Vec<Value>>,
}

fn schema_error() -> EngineError {
    error(
        "mcp_unsupported_schema",
        "Expected a bounded MCP object schema with supported JSON Schema keywords.",
    )
}

fn parse(raw: &Value) -> Result<Schema, EngineError> {
    if raw.to_string().len() > 32 * 1024 || !valid_nodes(raw, 0) {
        return Err(schema_error());
    }
    let schema: Schema = serde_json::from_value(raw.clone()).map_err(|_| schema_error())?;
    if !matches!(schema.kind, Some(Kind::Object)) || !schema.bounded() {
        return Err(schema_error());
    }
    Ok(schema)
}

fn valid_nodes(raw: &Value, depth: usize) -> bool {
    depth <= 16
        && raw.as_object().is_some_and(|raw| {
            raw.iter()
                .all(|(key, value)| key == "default" || !value.is_null())
                && raw.get("properties").is_none_or(|field| {
                    field.as_object().is_some_and(|properties| {
                        properties
                            .values()
                            .all(|child| valid_nodes(child, depth + 1))
                    })
                })
                && raw
                    .get("items")
                    .is_none_or(|child| valid_nodes(child, depth + 1))
        })
}

impl Schema {
    fn bounded(&self) -> bool {
        self.properties.len() <= 256
            && self.required.len() <= 256
            && self.required.iter().collect::<BTreeSet<_>>().len() == self.required.len()
            && self
                .choices
                .as_ref()
                .is_none_or(|values| (1..=256).contains(&values.len()))
            && self.properties.values().all(|child| child.bounded())
            && self.items.as_ref().is_none_or(|child| child.bounded())
    }

    fn matches(&self, value: &Value) -> bool {
        if self
            .choices
            .as_ref()
            .is_some_and(|choices| !choices.contains(value))
        {
            return false;
        }
        let kind_matches = match self.kind {
            None => true,
            Some(Kind::Object) => value.is_object(),
            Some(Kind::Array) => value.is_array(),
            Some(Kind::String) => value.is_string(),
            Some(Kind::Number) => value.is_number(),
            Some(Kind::Integer) => value.as_f64().is_some_and(|v| v.fract() == 0.0),
            Some(Kind::Boolean) => value.is_boolean(),
            Some(Kind::Null) => value.is_null(),
        };
        if !kind_matches {
            return false;
        }
        match value {
            Value::Object(values) => {
                self.required.iter().all(|key| values.contains_key(key))
                    && values
                        .iter()
                        .all(|(key, value)| match self.properties.get(key) {
                            Some(schema) => schema.matches(value),
                            None => self.additional_properties != Some(false),
                        })
            }
            Value::Array(values) => {
                bounded_size(values.len(), self.min_items, self.max_items)
                    && self
                        .items
                        .as_ref()
                        .is_none_or(|schema| values.iter().all(|value| schema.matches(value)))
            }
            Value::String(value) => {
                bounded_size(value.chars().count(), self.min_length, self.max_length)
            }
            Value::Number(number) => number.as_f64().is_some_and(|value| {
                self.minimum.is_none_or(|min| value >= min)
                    && self.maximum.is_none_or(|max| value <= max)
            }),
            _ => true,
        }
    }
}

fn bounded_size(size: usize, min: Option<usize>, max: Option<usize>) -> bool {
    min.is_none_or(|min| size >= min) && max.is_none_or(|max| size <= max)
}

pub(super) fn validate(raw: &Value) -> Result<(), EngineError> {
    parse(raw).map(|_| ())
}

pub(super) fn matches(raw: &Value, input: &Value) -> Result<bool, EngineError> {
    Ok(parse(raw)?.matches(input))
}
