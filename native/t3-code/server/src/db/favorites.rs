//! Model favorites belong to one environment, not a project or a driver.
//! Resolve operations against the latest settings inside the write transaction.
use crate::config::providers::validate_instance_id;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

type Row<'a> = (&'a str, &'a str);

fn trimmed(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn row(v: &Value) -> Result<Row<'_>> {
    let provider = trimmed(
        v["provider"]
            .as_str()
            .context("Missing provider instance")?,
    );
    validate_instance_id(provider)?;
    let model = trimmed(v["model"].as_str().context("Missing favorite model")?);
    ensure!(!model.is_empty(), "Empty favorite model");
    Ok((provider, model))
}

fn list(v: &Value) -> Result<Vec<Row<'_>>> {
    v.as_array()
        .context("Expected model favorites")?
        .iter()
        .map(row)
        .collect()
}

// Keep insert order, including pre-existing duplicates. Remove *every* exact
// match, and append a re-star at the end. Do not look up providers or aliases:
// clients can send multiple removals for an alias and its catalog slug.
fn fold<'a>(mut rows: Vec<Row<'a>>, changes: &'a Value) -> Result<Value> {
    let mut start = HashMap::new();
    for (i, &key) in rows.iter().enumerate() {
        start.entry(key).or_insert(i);
    }
    for change in changes.as_array().context("Expected favorite changes")? {
        let key = row(change)?;
        if change["favorite"]
            .as_bool()
            .context("Expected favorite switch")?
        {
            start.entry(key).or_insert_with(|| {
                rows.push(key);
                rows.len() - 1
            });
        } else {
            start.remove(&key);
        }
    }
    Ok(Value::Array(
        rows.into_iter()
            .enumerate()
            .filter(|(i, key)| start.get(key).is_some_and(|first| i >= first))
            .map(|(_, (provider, model))| json!({"provider":provider,"model":model}))
            .collect(),
    ))
}

// A legacy client may migrate both lists in one request. Their ownership
// is independent: clearing favorites must never restore the migrated list.
fn preferences(v: &Value) -> Result<Value> {
    let mut out = json!({});
    for (id, entry) in v.as_object().context("Invalid model preferences")? {
        let id = trimmed(id);
        validate_instance_id(id)?;
        ensure!(entry.is_object(), "Invalid model preference");
        for key in ["hiddenModels", "modelOrder"] {
            let values = entry.get(key).cloned().unwrap_or_else(|| json!([]));
            ensure!(
                values
                    .as_array()
                    .is_some_and(|v| v.iter().all(Value::is_string)),
                "Invalid model list"
            );
            out[id][key] = values;
        }
    }
    Ok(out)
}

pub(super) fn handles(key: &str) -> bool {
    matches!(
        key,
        "favorites" | "setModelFavorites" | "migrateModelPreferences" | "providerModelPreferences"
    )
}

pub(super) fn apply(
    current: &mut Value,
    patch: &Value,
    caller_project: Option<&str>,
) -> Result<()> {
    let relevant = |v: &Value| v.as_object().is_some_and(|m| m.keys().any(|k| handles(k)));
    if let Some(projects) = patch["projectSettingsOverrides"].as_object() {
        ensure!(
            !projects.values().any(relevant),
            "Model preferences are environment settings"
        );
    }
    if !relevant(patch) {
        return Ok(());
    }
    ensure!(
        caller_project.is_none(),
        "Project cannot edit environment model preferences"
    );

    let mut base = current.clone();
    crate::policy::apply(&mut base)?;
    let migration = &patch["migrateModelPreferences"];
    ensure!(
        patch.get("migrateModelPreferences").is_none() || migration.is_object(),
        "Invalid model preference migration"
    );
    let explicit = patch.get("favorites").map(list).transpose()?;
    let legacy = migration.get("favorites").map(list).transpose()?;
    let changes = patch.get("setModelFavorites");
    if explicit.is_some() || changes.is_some() || (base["favorites"].is_null() && legacy.is_some())
    {
        let initial = if let Some(values) = explicit {
            values
        } else if !base["favorites"].is_null() {
            list(&base["favorites"])?
        } else {
            legacy.unwrap_or_default()
        };
        current["favorites"] = fold(initial, changes.unwrap_or(&json!([])))?;
    }
    let explicit = patch
        .get("providerModelPreferences")
        .map(preferences)
        .transpose()?;
    let legacy = migration
        .get("providerModelPreferences")
        .map(preferences)
        .transpose()?;
    if let Some(values) =
        explicit.or_else(|| legacy.filter(|_| base["providerModelPreferences"].is_null()))
    {
        current["providerModelPreferences"] = values;
    }
    // Older hosts wrote transient commands to the settings object. Never replay them.
    let fields = current.as_object_mut().context("Invalid settings")?;
    fields.remove("setModelFavorites");
    fields.remove("migrateModelPreferences");
    Ok(())
}
