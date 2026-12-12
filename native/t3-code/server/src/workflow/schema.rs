//! T3 workflow schemas represented as JSON Schema. These are also the
//! structured response contracts passed to provider adapters.
use super::*;

pub fn build(name: &str, args: &[Value]) -> Result<Value> {
    let first = args.first().unwrap_or(&Value::Null);
    Ok(match name {
        "Struct" => {
            let fields = first.as_object().context("Schema.Struct needs fields")?;
            let mut required = Vec::new();
            let mut props = json!({});
            for (k, v) in fields {
                ensure!(v.is_object(), "Missing schema for {k}");
                let mut copy = v.clone();
                if copy.as_object_mut().unwrap().remove("x-optional").is_none() {
                    required.push(k);
                }
                props[k] = copy;
            }
            json!({"type":"object","properties":props,"required":required,"additionalProperties":false})
        }
        "Record" => {
            json!({"type":"object","additionalProperties":args.get(1).context("Record requires key and value schemas")?})
        }
        "Array" => json!({"type":"array","items":first}),
        "Literal" => json!({"const":first}),
        "Literals" => json!({"enum":first}),
        "Union" => json!({"anyOf":first}),
        "NullOr" => json!({"anyOf":[first,{"type":"null"}]}),
        "optional" | "optionalKey" => {
            ensure!(first.is_object(), "Expected a schema");
            let mut s = first.clone();
            s["x-optional"] = json!(true);
            s
        }
        _ => bail!("Unknown schema constructor"),
    })
}

pub fn check(schema: &Value, value: &Value, name: &str) -> Result<()> {
    if let Some(items) = schema["anyOf"].as_array() {
        ensure!(
            items.iter().any(|s| check(s, value, name).is_ok()),
            "{name} does not match any allowed type"
        );
    }
    if let Some(c) = schema.get("const") {
        ensure!(c == value, "Invalid value at {name}");
    }
    if let Some(items) = schema["enum"].as_array() {
        ensure!(items.contains(value), "Unknown option at {name}");
    }
    match schema["type"].as_str() {
        Some("object") => {
            let fields = value
                .as_object()
                .with_context(|| format!("Expected an object at {name}"))?;
            for key in list(schema, "required").iter().filter_map(Value::as_str) {
                ensure!(fields.contains_key(key), "Missing {name}.{key}");
            }
            for (key, v) in fields {
                if let Some(s) = schema["properties"].get(key) {
                    check(s, v, &format!("{name}.{key}"))?;
                } else if schema["additionalProperties"].is_object() {
                    check(&schema["additionalProperties"], v, &format!("{name}.{key}"))?;
                }
            }
        }
        Some("array") => {
            let entries = value
                .as_array()
                .with_context(|| format!("Expected an array at {name}"))?;
            for (i, v) in entries.iter().enumerate() {
                check(&schema["items"], v, &format!("{name}[{i}]"))?;
            }
        }
        Some("string") => ensure!(value.is_string(), "Expected text at {name}"),
        Some("number") => ensure!(value.is_number(), "Expected a number at {name}"),
        Some("integer") => ensure!(
            value.as_f64().is_some_and(|v| v.fract() == 0.),
            "Expected an integer at {name}"
        ),
        Some("boolean") => ensure!(value.is_boolean(), "Expected a boolean at {name}"),
        Some("null") => ensure!(value.is_null(), "Expected null at {name}"),
        _ => {}
    }
    Ok(())
}
