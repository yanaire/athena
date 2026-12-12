//! Web composer catalog. Search is global, browsing stays on one instance,
//! and a model slug is never treated as unique across accounts.
use crate::{managed_ui::Policy, model_favorites::Favorites, rows, s};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub duplicate: bool,
}

#[derive(Debug, PartialEq)]
pub struct Model {
    pub provider: usize,
    pub slug: String,
    pub name: String,
    pub sub: String,
    short: String,
    fields: Vec<String>,
}

#[derive(Debug, PartialEq, Default)]
pub struct Catalog {
    pub providers: Vec<Instance>,
    pub models: Vec<Model>,
    pub favorites: Favorites,
}

fn normalized(s: &str) -> String {
    let value = s.trim().to_lowercase();
    // The browser's Unicode tables also handle decomposed Korean and accents.
    #[cfg(target_arch = "wasm32")]
    let value: String = js_sys::JsString::from(value).normalize("NFC").into();
    value
}

// Match v0.1.15 modelSearch / searchRanking: an exact name wins. Each typed
// token must then match at least one field, with position-independent scores.
fn score(field: &str, token: &str) -> Option<usize> {
    if field == token {
        return Some(0);
    }
    if field.starts_with(token) {
        return Some(2);
    }
    if field
        .match_indices(token)
        .any(|(i, _)| field[..i].ends_with([' ', '-', '_', '/']))
    {
        return Some(4);
    }
    if field.contains(token) {
        return Some(6);
    }
    if token.encode_utf16().count() < 3 {
        return None;
    }
    let mut chars = field.chars();
    let mut gaps = 0;
    for (i, wanted) in token.chars().enumerate() {
        loop {
            let c = chars.next()?;
            if c == wanted {
                break;
            }
            if i != 0 {
                gaps += c.len_utf16();
            }
        }
    }
    Some(100 + 4 * gaps)
}

impl Model {
    fn rank(&self, query: &str) -> Option<usize> {
        if self.fields[0]
            .split_whitespace()
            .eq(query.split_whitespace())
            || (!self.short.is_empty()
                && self.short.split_whitespace().eq(query.split_whitespace()))
        {
            return Some(0);
        }
        query.split_whitespace().try_fold(1usize, |total, token| {
            let best = self
                .fields
                .iter()
                .enumerate()
                .filter_map(|(index, field)| score(field, token).map(|s| index * 10 + s))
                .min()?;
            Some(total.saturating_add(best))
        })
    }
}

fn eligible(provider: &Value, model: &Value) -> bool {
    if model["isUnavailable"] == true
        || model["unavailableReason"].is_string()
        || provider["driver"] == "antigravity" && model["slug"] == "antigravity-default"
    {
        return false;
    }
    let sub = provider["subProviders"].as_array();
    if let Some(entries) = sub
        && model["subProvider"].is_string()
        && !entries
            .iter()
            .any(|s| s["name"] == model["subProvider"] && s["unavailableReason"].is_null())
    {
        return false;
    }
    match s(provider, "status") {
        "ready" | "" => true,
        "disabled" => false,
        "warning" if sub.is_some() => model["subProvider"].is_string(),
        "warning" if provider["auth"]["status"] == "authenticated" => true,
        _ => sub.is_none() && provider["modelsRetained"] == true,
    }
}

impl Catalog {
    pub fn load(config: &Value, runtime: &str) -> Self {
        let policy = Policy::from_config(config);
        let mut catalog = Self {
            favorites: Favorites::load(config),
            ..Self::default()
        };
        let mut instances = HashSet::new();
        for p in rows(config, "providers") {
            let id = s(p, "instanceId");
            let driver = s(p, "driver");
            let modes = rows(p, "supportedRuntimeModes");
            if id.trim().is_empty()
                || !instances.insert(id)
                || p["enabled"] != true
                || p["installed"] != true
                || p["availability"] == "unavailable"
                || policy.driver_denied(driver)
                || (!runtime.is_empty() && !modes.is_empty() && !modes.iter().any(|m| m == runtime))
            {
                continue;
            }
            let label = p["displayName"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(id);
            let provider = catalog.providers.len();
            let before = catalog.models.len();
            let mut slugs = HashSet::new();
            for model in rows(p, "models") {
                let slug = s(model, "slug");
                if slug.trim().is_empty() || !eligible(p, model) || !slugs.insert(slug) {
                    continue;
                }
                let name = model["name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(slug);
                let short = s(model, "shortName");
                let sub = s(model, "subProvider");
                let mut fields = vec![normalized(name)];
                for value in [short, sub, driver, label] {
                    if !value.is_empty() {
                        fields.push(normalized(value));
                    }
                }
                let full = fields.join(" ");
                fields.push(full);
                fields.push(normalized(slug));
                catalog.models.push(Model {
                    provider,
                    slug: slug.into(),
                    name: name.into(),
                    sub: sub.into(),
                    short: normalized(short),
                    fields,
                });
            }
            if catalog.models.len() > before {
                catalog.providers.push(Instance {
                    id: id.into(),
                    name: label.into(),
                    duplicate: false,
                });
            }
        }
        // A label can be shared by multiple signed-in instances. Surface an
        // identifier only in that case, including in cross-provider results.
        let mut seen = std::collections::HashMap::new();
        for i in 0..catalog.providers.len() {
            if let Some(previous) = seen.insert(catalog.providers[i].name.clone(), i) {
                catalog.providers[i].duplicate = true;
                catalog.providers[previous].duplicate = true;
            }
        }
        catalog
    }

    pub fn starred(&self, index: usize) -> bool {
        let model = &self.models[index];
        self.favorites
            .contains(&self.providers[model.provider].id, &model.slug)
    }

    /// None means the Favorites tab. A nonempty search always spans every
    /// available instance, with the original 24-point favorite boost.
    pub fn results(&self, provider: Option<usize>, input: &str) -> Vec<usize> {
        let query = normalized(input);
        let mut ranked = Vec::new();
        for (i, m) in self.models.iter().enumerate() {
            let star = self.starred(i);
            if query.is_empty() {
                if provider.map_or(star, |p| m.provider == p) {
                    ranked.push((0, !star, i));
                }
            } else if let Some(rank) = m.rank(&query) {
                let score = if rank == 0 {
                    -1000
                } else {
                    i64::try_from(rank - 1).unwrap_or(i64::MAX) - if star { 24 } else { 0 }
                };
                ranked.push((score, !star, i));
            }
        }
        ranked.sort_unstable();
        ranked.into_iter().map(|(_, _, i)| i).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider(instance: &str, driver: &str, models: Value) -> Value {
        json!({"instanceId":instance,"displayName":instance,"driver":driver,"models":models,
            "enabled":true,"installed":true,"status":"ready"})
    }

    #[test]
    fn searches_name_slug_subprovider_driver_and_fuzzy_terms_across_instances() {
        let a = provider(
            "Primary",
            "codex",
            json!([
            {"name":"GPT-6.1 Sol","slug":"sol-new"},
            {"name":"GPT-6 Sol","slug":"stable","shortName":"Sol"},
            {"name":"GPT-6 Luna","slug":"night"}]),
        );
        let b = provider(
            "연구팀",
            "opencode",
            json!([
            {"name":"Claude Opus 4.7","slug":"stable","subProvider":"GitHub Copilot"},
            {"name":"Claude Opus 4.6","slug":"opus","subProvider":"GitHub Copilot"}]),
        );
        let c = Catalog::load(&json!({"providers":[a,b]}), "");
        assert_eq!(c.results(Some(0), ""), vec![0, 1, 2]);
        assert_eq!(c.results(Some(1), "\t"), vec![3, 4]);
        assert_eq!(c.results(Some(1), " gpt-6   SoL "), vec![1, 0]);
        assert_eq!(&c.results(Some(1), "Sol")[..2], &[1, 0]);
        assert_eq!(c.results(Some(0), "연구팀 coplt op"), vec![3, 4]);
        assert_eq!(c.results(Some(1), "CODEX NIGHT"), vec![2]);
        assert_eq!(c.results(Some(0), "stable"), vec![1, 3]);
        assert_eq!(c.results(Some(0), "copilot zzz"), Vec::<usize>::new());
        assert!(score("copilot", "copilot") < score("copilot", "coplt"));
        assert_eq!(score("copilot", "ct"), None);
    }

    #[test]
    fn favorites_keep_catalog_order_and_boost_global_matches_below_exact_names() {
        let a = provider(
            "one",
            "codex",
            json!([
            {"name":"GPT-6", "slug":"a"},{"name":"GPT-6 Sol","slug":"b"},
            {"name":"GPT-6 Hidden","slug":"c","isUnavailable":true}]),
        );
        let b = provider(
            "two",
            "codex",
            json!([{"name":"GPT-6 Sol","slug":"b"},{"name":"GPT-6 Astra","slug":"d"}]),
        );
        let c = Catalog::load(
            &json!({"providers":[a,b],"settings":{"favorites":[
            {"provider":"two","model":"d"},{"provider":"one","model":"c"},{"provider":"one","model":"b"}]}}),
            "",
        );
        assert_eq!(c.results(None, ""), vec![1, 3]);
        assert_eq!(c.results(Some(0), ""), vec![1, 0]);
        assert_eq!(c.results(None, "GPT-6"), vec![0, 1, 3, 2]);
        assert_eq!(c.results(Some(1), "gpt"), vec![1, 3, 0, 2]);
        assert_eq!(c.results(None, "GPT-6 Sol"), vec![1, 2]);
    }

    #[test]
    fn skips_unavailable_and_duplicate_rows_without_merging_distinct_accounts() {
        let a = provider(
            "one",
            "codex",
            json!([{"slug":"m"},{"slug":"m"},{"slug":"hidden","isUnavailable":true},{"slug":" "},{}]),
        );
        let mut b = a.clone();
        b["instanceId"] = json!("two");
        let mut off = a.clone();
        off["instanceId"] = json!("off");
        off["enabled"] = json!(false);
        let mut absent = a.clone();
        absent["instanceId"] = json!("absent");
        absent["installed"] = json!(false);
        let mut wrong = a.clone();
        wrong["instanceId"] = json!("wrong");
        wrong["supportedRuntimeModes"] = json!(["auto"]);
        let denied = provider("denied", "pi", json!([{"slug":"m"}]));
        let c = Catalog::load(
            &json!({"providers":[a,a,b,off,absent,wrong,denied],
            "managedPolicy":{"limits":{"providers":{"allowedDrivers":["codex"]}}}}),
            "approval-required",
        );
        assert_eq!(c.providers.len(), 2);
        assert_eq!(c.providers[1].id, "two");
        assert!(c.providers.iter().all(|p| p.duplicate));
        assert_eq!(c.results(Some(0), "m"), vec![0, 1]);
        assert_eq!(c.models.len(), 2);
    }

    #[test]
    fn warning_requires_a_usable_subprovider_authenticated_catalog_or_retained_rows() {
        let mut p = provider(
            "external",
            "opencode",
            json!([
            {"slug":"first","subProvider":"Ok"},{"slug":"blocked","subProvider":"No"},{"slug":"plain"}]),
        );
        p["status"] = json!("warning");
        assert!(
            Catalog::load(&json!({"providers":[p]}), "")
                .models
                .is_empty()
        );
        p["auth"] = json!({"status":"authenticated"});
        assert_eq!(Catalog::load(&json!({"providers":[p]}), "").models.len(), 3);
        p["subProviders"] = json!([{"name":"Ok"},{"name":"No","unavailableReason":"offline"}]);
        let available = Catalog::load(&json!({"providers":[p]}), "");
        assert_eq!(available.models.len(), 1);
        assert_eq!(available.models[0].slug, "first");
        p["status"] = json!("error");
        p["modelsRetained"] = json!(true);
        assert!(
            Catalog::load(&json!({"providers":[p]}), "")
                .models
                .is_empty()
        );
        p.as_object_mut().unwrap().remove("subProviders");
        assert_eq!(Catalog::load(&json!({"providers":[p]}), "").models.len(), 3);
    }
}
