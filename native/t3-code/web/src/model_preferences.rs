//! Configuration exported by the current environment only. In particular,
//! don't merge driver-wide custom models into another signed-in instance.
use crate::{rows, s};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) struct OptionRow<'a> {
    pub slug: &'a str,
    pub name: &'a str,
    pub raw: &'a Value,
    custom: bool,
}

fn custom<'a>(config: &'a Value, id: &str) -> impl Iterator<Item = OptionRow<'a>> {
    let instance = &config["settings"]["providerInstances"][id];
    rows(&instance["config"], "customModels")
        .iter()
        .filter_map(|entry| {
            let slug = entry.as_str().or_else(|| entry["slug"].as_str())?.trim();
            if slug.is_empty() || slug.encode_utf16().count() > 256 {
                return None;
            }
            let name = s(entry, "name").trim();
            Some(OptionRow {
                slug,
                name: if name.is_empty() { slug } else { name },
                raw: &Value::Null,
                custom: true,
            })
        })
}

pub fn custom_name<'a>(config: &'a Value, provider: &Value, slug: &str) -> Option<&'a str> {
    if provider["driver"] == "antigravity" {
        return None;
    }
    custom(config, s(provider, "instanceId"))
        .find(|row| row.slug == slug)
        .map(|row| row.name)
}

/// v0.1.15 getAppModelOptionsForInstance: a server snapshot can include
/// deleted custom rows, or lag a new setting. Build these rows from settings.
/// Built-in slugs reserve their name even when the row is hidden.
pub(crate) fn all<'a>(config: &'a Value, provider: &'a Value) -> Vec<OptionRow<'a>> {
    let mut entries = vec![];
    let mut seen = HashSet::new();
    for model in rows(provider, "models") {
        let slug = s(model, "slug");
        if model["isCustom"] == true
            || slug.trim().is_empty()
            || (provider["driver"] == "antigravity" && slug == "antigravity-default")
            || !seen.insert(slug)
        {
            continue;
        }
        let name = s(model, "name");
        entries.push(OptionRow {
            slug,
            name: if name.trim().is_empty() { slug } else { name },
            raw: model,
            custom: false,
        });
    }
    if provider["driver"] != "antigravity" {
        entries.extend(custom(config, s(provider, "instanceId")).filter(|c| seen.insert(c.slug)));
    }
    entries
}

fn preferences<'a>(config: &'a Value, provider: &Value) -> &'a Value {
    let preferences = &config["settings"]["providerModelPreferences"][s(provider, "instanceId")];
    // Older partial settings may omit hiddenModels. The original defaults
    // both lists in that case rather than applying a partial order.
    if preferences["hiddenModels"].is_array() {
        preferences
    } else {
        &Value::Null
    }
}

fn ordered<'a>(preferences: &Value, mut models: Vec<OptionRow<'a>>) -> Vec<OptionRow<'a>> {
    let hidden: HashSet<_> = rows(preferences, "hiddenModels")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    models.retain(|row| row.custom || !hidden.contains(row.slug));
    let order: HashMap<_, _> = rows(preferences, "modelOrder")
        .iter()
        .enumerate()
        .filter_map(|(i, slug)| slug.as_str().map(|slug| (slug, i)))
        .collect();
    // Stable sort leaves unlisted rows in provider order. Favorites are
    // grouped afterwards by Catalog::results, not folded into preferences.
    if !order.is_empty() {
        models.sort_by_key(|m| order.get(m.slug).copied().unwrap_or(usize::MAX));
    }
    models
}

pub(crate) fn visible<'a>(config: &'a Value, provider: &'a Value) -> Vec<OptionRow<'a>> {
    ordered(preferences(config, provider), all(config, provider))
}

// Legacy persisted identifiers from the pinned contracts/model.ts, not
// additional model choices or aliases applied to user-owned custom slugs.
fn legacy<'a>(driver: &str, value: &'a str) -> &'a str {
    match (driver, value) {
        ("codex", "gpt-5-codex" | "5.4") => "gpt-5.4",
        ("codex", "5.3" | "gpt-5.3") => "gpt-5.3-codex",
        ("codex", "5.3-spark" | "gpt-5.3-spark") => "gpt-5.3-codex-spark",
        ("cursor", "composer") => "composer-2.5",
        ("cursor", "composer-1") => "composer-1.5",
        ("cursor", "opus-4.6-thinking" | "opus-4.6") => "claude-opus-4-6",
        ("cursor", "sonnet-4.6-thinking" | "sonnet-4.6") => "claude-sonnet-4-6",
        ("cursor", "opus-4.5-thinking" | "opus-4.5") => "claude-opus-4-5",
        _ => value,
    }
}

fn resolve<'a>(models: &[OptionRow<'a>], driver: &str, key: &str) -> Option<&'a str> {
    let lower = key.to_lowercase();
    models
        .iter()
        .find(|m| m.slug == key)
        .or_else(|| models.iter().find(|m| m.name.to_lowercase() == lower))
        .or_else(|| {
            models.iter().find(|m| {
                rows(m.raw, "aliases")
                    .iter()
                    .any(|v| v.as_str().is_some_and(|name| name.to_lowercase() == lower))
            })
        })
        .or_else(|| models.iter().find(|m| m.slug == legacy(driver, key)))
        .map(|m| m.slug)
}

/// Reconcile a hidden selection without changing providers or editing host
/// defaults. Preserve temporarily absent runtime catalog rows, but clear
/// options if falling back from a hidden model or a removed custom model.
pub fn reconcile(config: &Value, previous: Option<&Value>, selection: &mut Value) {
    let Some(id) = selection["instanceId"].as_str() else {
        return;
    };
    let Some(key) = selection["model"]
        .as_str()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    else {
        return;
    };
    let Some(provider) = rows(config, "providers")
        .iter()
        .find(|p| p["instanceId"] == id)
    else {
        return;
    };
    let prefs = preferences(config, provider);
    let driver = s(provider, "driver");
    let models = all(config, provider);
    let original = resolve(&models, driver, key);
    let visible = ordered(prefs, models);
    if let Some(slug) = resolve(&visible, driver, key) {
        if selection["model"] != slug {
            if original.is_some_and(|value| value != slug) {
                *selection = json!({"instanceId":id,"model":slug});
            } else {
                selection["model"] = json!(slug);
            }
        }
        return;
    }
    let hidden = rows(prefs, "hiddenModels")
        .iter()
        .any(|name| name == key || name == legacy(driver, key));
    let removed = rows(provider, "models")
        .iter()
        .any(|m| m["isCustom"] == true && m["slug"] == key)
        || previous.is_some_and(|old| custom(old, id).any(|m| m.slug == key));
    // Only runtime catalogs may briefly lose a genuine selection while
    // discovering available models. A session-default marker isn't a slug.
    let dynamic = matches!(
        driver,
        "codex" | "opencode" | "antigravity" | "cursor" | "pi" | "acpRegistry"
    );
    let marker = matches!(
        (driver, key),
        ("antigravity", "antigravity-default") | ("acpRegistry", "default")
    );
    if dynamic
        && !marker
        && original.is_none()
        && !hidden
        && !removed
        && key.encode_utf16().count() <= 256
    {
        return;
    }
    let mut choices = visible
        .iter()
        .filter(|m| crate::model_picker::eligible(provider, m.raw));
    let fallback = choices
        .clone()
        .find(|m| m.raw["isDefault"] == true)
        .or_else(|| choices.next());
    *selection = json!({"instanceId":id,"model":fallback.map(|m|m.slug)});
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_picker::Catalog;

    fn fixture() -> Value {
        let base = json!({"instanceId":"a","driver":"codex","enabled":true,"installed":true,"models":[
            {"slug":"one","name":"First","aliases":["former"]},
            {"slug":"two","name":"Second","isDefault":true},
            {"slug":"three","name":"Third"},
            {"slug":"four","name":"Fourth"},
            {"slug":"removed","name":"Removed","isCustom":true}
        ]});
        let mut other = base.clone();
        other["instanceId"] = json!("b");
        json!({"providers":[base,other],"settings":{
            "providers":{"codex":{"customModels":["not-instance-owned"]}},
            "providerInstances":{"a":{"config":{"customModels":[{"slug":" custom ","name":" My model "},"custom","one","",{},null]}}},
            "providerModelPreferences":{"a":{"hiddenModels":["one","custom"],"modelOrder":["four","custom","two"]}},
            "favorites":[{"provider":"a","model":"former"},{"provider":"a","model":"custom"}]
        }})
    }

    #[test]
    fn builtins_are_filtered_per_instance_then_ordered_before_star_grouping() {
        let c = fixture();
        let p = &c["providers"][0];
        assert_eq!(
            visible(&c, p).iter().map(|x| x.slug).collect::<Vec<_>>(),
            ["four", "custom", "two", "three"]
        );
        let catalog = Catalog::load(&c, "");
        assert_eq!(
            catalog
                .models
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            [
                "Fourth", "My model", "Second", "Third", "First", "Second", "Third", "Fourth"
            ]
        );
        assert_eq!(catalog.results(None, ""), [1]);
        assert_eq!(catalog.results(Some(0), ""), [1, 0, 2, 3]);
        assert_eq!(catalog.results(None, "First"), [4]);
    }

    #[test]
    fn hidden_selection_drops_options_and_never_crosses_to_another_instance() {
        let mut c = fixture();
        let mut choice = json!({"instanceId":"a","model":"FORMER","options":[{"id":"old"}]});
        reconcile(&c, None, &mut choice);
        assert_eq!(choice, json!({"instanceId":"a","model":"two"}));
        c["settings"]["providerModelPreferences"]["a"]["hiddenModels"] = json!(["one", "two"]);
        reconcile(&c, None, &mut choice);
        assert_eq!(choice, json!({"instanceId":"a","model":"four"}));
        c["settings"]["providerInstances"]["a"]["config"]["customModels"] = json!([]);
        c["settings"]["providerModelPreferences"]["a"]["hiddenModels"] =
            json!(["one", "two", "three", "four"]);
        reconcile(&c, None, &mut choice);
        assert_eq!(choice, json!({"instanceId":"a","model":null}));
    }

    #[test]
    fn settings_only_custom_model_removal_is_not_confused_with_a_late_catalog() {
        let c = fixture();
        let mut next = c.clone();
        next["settings"]["providerInstances"] = Value::Null;
        let mut choice = json!({"instanceId":"a","model":"custom"});
        reconcile(&next, Some(&c), &mut choice);
        assert_eq!(choice["model"], "two");
        choice["model"] = json!("temporarily-missing");
        reconcile(&next, Some(&c), &mut choice);
        assert_eq!(choice["model"], "temporarily-missing");
        choice["model"] = json!("removed");
        reconcile(&next, None, &mut choice);
        assert_eq!(choice["model"], "two");
    }

    #[test]
    fn a_foreign_static_custom_model_and_runtime_default_markers_are_not_missing_slugs() {
        let mut c = fixture();
        for (driver, slug) in [
            ("claudeAgent", "custom"),
            ("acpRegistry", "default"),
            ("antigravity", "antigravity-default"),
        ] {
            c["providers"][1]["driver"] = json!(driver);
            let mut choice = json!({"instanceId":"b","model":slug,"options":["old"]});
            reconcile(&c, None, &mut choice);
            assert_eq!(choice, json!({"instanceId":"b","model":"two"}));
        }
        c["providers"][1]["models"][0] = json!({"slug":"antigravity-default"});
        c["providers"][1]["models"][2]["aliases"] = json!(["antigravity-default"]);
        let mut choice = json!({"instanceId":"b","model":"antigravity-default"});
        reconcile(&c, None, &mut choice);
        assert_eq!(choice["model"], "three");
    }

    #[test]
    fn custom_identifiers_are_literal_and_capped_in_utf16() {
        let mut c = fixture();
        c["settings"]["providerInstances"]["a"]["config"]["customModels"] =
            json!(["5.4", "😀".repeat(128), "😀".repeat(129), "two"]);
        c["providers"][0]["models"][0] = json!({"slug":"gpt-5.4","aliases":["5.4"]});
        let mut choice = json!({"instanceId":"a","model":"5.4"});
        reconcile(&c, None, &mut choice);
        assert_eq!(choice["model"], "5.4");
        assert_eq!(visible(&c, &c["providers"][0]).len(), 6);
        c["providers"][0]["driver"] = json!("antigravity");
        assert_eq!(visible(&c, &c["providers"][0]).len(), 4);
    }
}
