//! Identity chips are display metadata, not permission to read another thread
//! or connect to a machine. Decode them without access to a Host or database.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

fn trimmed(v: &Value) -> Option<&str> {
    // Match String.trim() on the original wire (including BOM but not NEL).
    let text = v
        .as_str()?
        .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
    (!text.is_empty()).then_some(text)
}

fn label(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| s.encode_utf16().count() <= 200)
}

fn identity(v: &Value) -> Option<Value> {
    let id = trimmed(&v["contextId"])?;
    if v["version"].as_f64() != Some(1.0)
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let kind = v["kind"].as_str()?;
    let label_text = label(&v["label"])?;
    let environment = trimmed(&v["environmentId"])?;
    let mut clean = json!({"kind":kind,"version":1,"contextId":id,"label":label_text,"environmentId":environment});
    match kind {
        "thread" => {
            clean["threadId"] = json!(trimmed(&v["threadId"])?);
            clean["title"] = json!(label(&v["title"])?);
        }
        "environment" => {}
        _ => return None,
    }
    Some(clean)
}

/// Mirror OrchestrationMessageContext for identity records on direct author
/// messages. Leave other record kinds and server-generated attribution alone.
pub(super) fn author_context(message: &Value, context: &Value) -> Result<Value> {
    let scoped = |v: &Value| matches!(trimmed(&v["kind"]), Some("thread" | "environment"));
    let Some(records) = context["records"].as_array().filter(|records| {
        message["createdBy"] == "user"
            && matches!(
                message["creationSource"].as_str(),
                Some("web" | "mobile" | "desktop" | "cli")
            )
            && context.get("guest").is_none()
            && records.iter().any(scoped)
    }) else {
        return Ok(context.clone());
    };
    ensure!(
        context["version"].as_f64() == Some(1.0),
        "Invalid composer context version"
    );
    ensure!(
        records.len() <= 200 && context["records"].to_string().encode_utf16().count() <= 16_000_000,
        "Composer context is too large"
    );
    // Like ForwardCompatibleArray, discard malformed records before checking
    // uniqueness. A broken chip must not make the author's text disappear.
    let mut clean = Vec::with_capacity(records.len());
    for row in records {
        if scoped(row) {
            if let Some(record) = identity(row) {
                clean.push(record);
            }
        } else {
            clean.push(row.clone());
        }
    }
    let mut ids = HashSet::new();
    for id in clean.iter().filter_map(|r| trimmed(&r["contextId"])) {
        ensure!(ids.insert(id), "Duplicate composer context ID");
    }
    let mut result = json!({"version":1});
    result["records"] = Value::Array(clean);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_chip_limits_use_the_original_utf16_and_id_rules() -> Result<()> {
        let author = json!({"createdBy":"user","creationSource":"mobile"});
        let valid = json!({"version":1,"kind":"thread","label":"🤖".repeat(100),
            "contextId":"A_-0".repeat(32),"environmentId":"\u{feff}env ","threadId":" thread ","title":""});
        let context = |row: &Value| author_context(&author, &json!({"version":1,"records":[row]}));
        let accepted = context(&valid)?;
        assert_eq!(accepted["records"][0]["environmentId"], "env");
        assert_eq!(accepted["records"][0]["threadId"], "thread");
        for (key, value) in [
            ("version", json!(2)),
            ("label", json!("🤖".repeat(101))),
            ("title", json!("x".repeat(201))),
            ("threadId", json!(1)),
            ("environmentId", json!(" ")),
            ("contextId", json!("a/b")),
            ("contextId", json!("x".repeat(129))),
            ("contextId", json!("\u{85}bad")),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            assert_eq!(context(&bad)?["records"], json!([]), "{key}");
        }
        let many = (0..201)
            .map(|i| {
                let mut v = valid.clone();
                v["contextId"] = json!(i.to_string());
                v
            })
            .collect::<Vec<_>>();
        assert!(author_context(&author, &json!({"version":1,"records":many})).is_err());
        assert!(author_context(&author, &json!({"version":2,"records":[valid]})).is_err());
        Ok(())
    }

    #[test]
    fn non_author_and_server_attribution_stay_on_existing_paths() -> Result<()> {
        let context = json!({"version":1,"records":[{"kind":"thread","contextId":"unknown"}]});
        for (actor, source) in [("agent", "mcp"), ("system", "server"), ("user", "provider")] {
            assert_eq!(
                author_context(
                    &json!({"createdBy":actor,"creationSource":source}),
                    &context
                )?,
                context
            );
        }
        let guest = json!({"version":1,"guest":{"name":"fixture"},"records":context["records"]});
        assert_eq!(
            author_context(&json!({"createdBy":"user","creationSource":"web"}), &guest)?,
            guest
        );
        Ok(())
    }
}
