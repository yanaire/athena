//! Model favorites belong to the current server environment. Do not seed
//! them from the browser's global storage or key them by a display name.
use crate::{managed_ui::Policy, rows, s};
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn can_edit(config: &Value, auth: &Value) -> bool {
    auth["authenticated"] == true
        && !s(auth, "sessionId").trim().is_empty()
        && !s(&config["environment"], "environmentId").trim().is_empty()
        && rows(auth, "permissions")
            .iter()
            .any(|p| p == "settings:write")
        && config["settings"].is_object()
        && (config["settings"]["favorites"].is_array() || config["settings"]["favorites"].is_null())
        && !Policy::from_config(config).locked("favorites")
}

/// Index saved names by (instance, canonical slug). A real slug always
/// beats an alias, even if that slug belongs to an unavailable catalog row.
/// Keep *only* saved aliases, so removing a star never writes unrelated names.
#[derive(Debug, Default, PartialEq)]
pub struct Favorites(HashMap<String, HashMap<String, Vec<String>>>);

impl Favorites {
    pub fn load(config: &Value) -> Self {
        Self::resolve(config, &config["settings"])
    }

    fn resolve(config: &Value, settings: &Value) -> Self {
        let mut names = Self::default();
        if rows(settings, "favorites").is_empty() {
            return names;
        }
        let mut catalogs = HashMap::new();
        for provider in rows(config, "providers") {
            let id = s(provider, "instanceId");
            if id.is_empty() || catalogs.contains_key(id) {
                continue;
            }
            let mut slugs = HashMap::new();
            for entry in crate::model_preferences::all(config, provider) {
                let (model, slug) = (entry.raw, entry.slug);
                if !slug.is_empty() {
                    for name in rows(model, "aliases").iter().filter_map(Value::as_str) {
                        slugs.entry(name).or_insert(slug);
                    }
                    slugs.insert(slug, slug);
                }
            }
            catalogs.insert(id, slugs);
        }
        for row in rows(settings, "favorites") {
            let provider = s(row, "provider");
            let model = s(row, "model");
            let Some(slug) = catalogs
                .get(provider)
                .and_then(|catalog| catalog.get(model))
            else {
                continue;
            };
            if !model.trim().is_empty() {
                let aliases = names
                    .0
                    .entry(provider.into())
                    .or_default()
                    .entry((*slug).into())
                    .or_default();
                if !aliases.iter().any(|v| v == model) {
                    aliases.push(model.to_owned());
                }
            }
        }
        names
    }

    fn names(&self, provider: &str, slug: &str) -> &[String] {
        self.0
            .get(provider)
            .and_then(|v| v.get(slug))
            .map_or(&[], Vec::as_slice)
    }

    pub fn contains(&self, provider: &str, slug: &str) -> bool {
        !self.names(provider, slug).is_empty()
    }
}

struct Edit {
    id: u64,
    provider: String,
    model: String,
    want: bool,
    confirmed: bool,
    reverse: bool,
}

pub type Write = (u64, Value);
#[derive(Debug, PartialEq)]
pub enum Completion {
    Done,
    Failed,
    Send(Write),
}

/// One queue per connected workspace, retained across thread changes. The
/// host can run independent WS requests concurrently. Send at most one write
/// per (provider, model) until its reply; only the final reversal matters.
#[derive(Default)]
pub struct Edits {
    nonce: u64,
    changes: Vec<Edit>,
}

impl Edits {
    pub fn clear(&mut self) {
        // Do not reuse IDs: an old environment may still have an in-flight RPC.
        self.changes.clear();
    }

    pub fn start(&mut self, stars: &Favorites, provider: &str, model: &str) -> Option<Write> {
        let want = if let Some(i) = self
            .changes
            .iter()
            .position(|e| e.provider == provider && e.model == model)
        {
            if !self.changes[i].confirmed {
                self.changes[i].reverse = !self.changes[i].reverse;
                return None;
            }
            // Confirmed server state can precede the config push.
            !self.changes.swap_remove(i).want
        } else {
            !stars.contains(provider, model)
        };
        Some(self.write(stars, provider, model, want))
    }

    fn write(&mut self, stars: &Favorites, provider: &str, model: &str, want: bool) -> Write {
        self.nonce += 1;
        self.changes.push(Edit {
            id: self.nonce,
            provider: provider.into(),
            model: model.into(),
            want,
            confirmed: false,
            reverse: false,
        });
        let change = |name: &str| json!({"provider":provider,"model":name,"favorite":want});
        let mut patch = vec![change(model)];
        if !want {
            patch.extend(
                stars
                    .names(provider, model)
                    .iter()
                    .filter(|name| *name != model)
                    .map(|alias| change(alias)),
            );
        }
        (self.nonce, json!({"patch":{"setModelFavorites":patch}}))
    }

    pub fn sync(&mut self, config: &Value) {
        if self.changes.is_empty() {
            return;
        }
        let stars = Favorites::load(config);
        self.changes
            .retain(|e| !e.confirmed || stars.contains(&e.provider, &e.model) != e.want);
    }

    pub fn finish(
        &mut self,
        id: u64,
        config: &Value,
        result: &Value,
        still_allowed: impl FnOnce(&str, &str) -> bool,
    ) -> Completion {
        let Some(index) = self.changes.iter().position(|e| e.id == id && !e.confirmed) else {
            return Completion::Done;
        };
        let mut edit = self.changes.swap_remove(index);
        let saved = Favorites::resolve(config, result);
        if !result["favorites"].is_array()
            || saved.contains(&edit.provider, &edit.model) != edit.want
        {
            // A rejected or ambiguous request is not permission to retry.
            return Completion::Failed;
        }
        if edit.reverse {
            if !still_allowed(&edit.provider, &edit.model) {
                return Completion::Failed;
            }
            return Completion::Send(self.write(&saved, &edit.provider, &edit.model, !edit.want));
        }
        edit.confirmed = true;
        self.changes.push(edit);
        self.sync(config);
        Completion::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Value {
        json!({"environment":{"environmentId":"test"},"providers":[
            {"instanceId":"a:b","models":[{"slug":"c","aliases":["old","other"]},{"slug":"other","isUnavailable":true}]},
            {"instanceId":"a","models":[{"slug":"b:c","aliases":["old"]}]}
        ],"settings":{"favorites":[{"provider":"a:b","model":"old"},{"provider":"a:b","model":"old"},
            {"provider":"a:b","model":"c"},{"provider":"a:b","model":"other"}]}})
    }

    #[test]
    fn exact_slugs_win_and_alias_removal_only_names_this_instance() {
        let stars = Favorites::load(&config());
        assert!(stars.contains("a:b", "c"));
        assert!(!stars.contains("a", "b:c"));
        assert!(stars.contains("a:b", "other"));
        let mut edits = Edits::default();
        let (_, patch) = edits.start(&stars, "a:b", "c").unwrap();
        assert_eq!(
            patch,
            json!({"patch":{"setModelFavorites":[
                {"provider":"a:b","model":"c","favorite":false},
                {"provider":"a:b","model":"old","favorite":false}
            ]}})
        );
        let (_, patch) = edits.start(&stars, "a", "b:c").unwrap();
        assert_eq!(
            patch,
            json!({"patch":{"setModelFavorites":[
                {"provider":"a","model":"b:c","favorite":true}
            ]}})
        );
    }

    #[test]
    fn same_row_serializes_but_other_instances_can_progress() {
        let config = config();
        let stars = Favorites::load(&config);
        let mut edits = Edits::default();
        let (first, _) = edits.start(&stars, "a", "b:c").unwrap();
        assert!(edits.start(&stars, "a", "b:c").is_none());
        assert!(edits.start(&stars, "a:b", "c").is_some());
        let saved = json!({"favorites":[{"provider":"a","model":"b:c"}]});
        let Completion::Send((second, patch)) = edits.finish(first, &config, &saved, |_, _| true)
        else {
            panic!("missing reversal")
        };
        assert_eq!(patch["patch"]["setModelFavorites"][0]["favorite"], false);
        assert_eq!(
            edits.finish(first, &config, &Value::Null, |_, _| true),
            Completion::Done
        );
        assert_eq!(
            edits.finish(second, &config, &json!({"favorites":[]}), |_, _| true),
            Completion::Done
        );
        assert_eq!(edits.changes.len(), 1);
    }

    #[test]
    fn coalesces_to_last_choice_and_respects_revocation_and_environment_turnover() {
        let config = config();
        let stars = Favorites::load(&config);
        let saved = json!({"favorites":[{"provider":"a","model":"b:c"}]});
        let mut edits = Edits::default();
        let (first, _) = edits.start(&stars, "a", "b:c").unwrap();
        for _ in 0..2 {
            assert!(edits.start(&stars, "a", "b:c").is_none());
        }
        assert_eq!(
            edits.finish(first, &config, &saved, |_, _| true),
            Completion::Done
        );
        let (remove, change) = edits.start(&stars, "a", "b:c").unwrap();
        assert_eq!(change["patch"]["setModelFavorites"][0]["favorite"], false);
        assert!(edits.start(&stars, "a", "b:c").is_none());
        assert_eq!(
            edits.finish(remove, &config, &json!({"favorites":[]}), |_, _| false),
            Completion::Failed
        );
        assert!(edits.changes.is_empty());
        let (old, _) = edits.start(&stars, "a", "b:c").unwrap();
        assert!(edits.start(&stars, "a", "b:c").is_none());
        edits.clear();
        let (new, _) = edits.start(&stars, "a", "b:c").unwrap();
        assert_ne!(old, new);
        assert_eq!(
            edits.finish(old, &config, &saved, |_, _| true),
            Completion::Done
        );
        assert_eq!(
            edits.finish(new, &config, &Value::Null, |_, _| true),
            Completion::Failed
        );
        assert!(edits.changes.is_empty());
    }

    #[test]
    fn writes_need_an_authenticated_environment_and_unlocked_setting() {
        let mut config = config();
        let auth = json!({"authenticated":true,"sessionId":"s","permissions":["settings:write"]});
        assert!(can_edit(&config, &auth));
        for key in ["sessionId", "authenticated", "permissions"] {
            let mut invalid = auth.clone();
            invalid[key] = Value::Null;
            assert!(!can_edit(&config, &invalid));
        }
        config["managedPolicy"] = json!({"lockedSettings":["favorites.0"]});
        assert!(!can_edit(&config, &auth));
        config["managedPolicy"] = Value::Null;
        config["environment"] = Value::Null;
        assert!(!can_edit(&config, &auth));
    }
}
