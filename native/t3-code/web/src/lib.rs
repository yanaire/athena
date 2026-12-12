//! T3 Code browser UI, initialized by wasm-bindgen and served by the Rust host.
#![forbid(unsafe_code)]
use serde_json::Value;
#[path = "../../common/awareness.rs"]
pub mod awareness;
#[path = "../../common/managed_ui.rs"]
pub mod managed_ui;
pub mod model_favorites;
pub mod model_picker;
pub mod model_preferences;
#[path = "../../common/prompt_history.rs"]
pub mod prompt_history;
#[path = "../../common/prompt_stash.rs"]
pub mod prompt_stash;
#[path = "../../common/send_shortcut.rs"]
pub mod shortcut;
pub mod stash_store;
#[path = "../../common/prompt_suggestion.rs"]
pub mod suggestion;

#[cfg(target_arch = "wasm32")]
mod app;

pub fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

pub fn query(path: &str, fields: &[(&str, &str)]) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    format!("{path}?{query}")
}
pub fn share_path(op: &str, key: &str, extra: Option<(&str, &str)>) -> String {
    let mut fields = vec![("share", key)];
    fields.extend(extra);
    query(&format!("/api/guest/{op}"), &fields)
}
#[derive(Default)]
pub struct Invitation {
    pub key: String,
    pub token: String,
}
fn valid_segment(part: &str) -> bool {
    part.len() == 22
        && part
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || v == b'_' || v == b'-')
}
impl Invitation {
    pub fn parse(hash: &str, search: &str) -> Self {
        let raw = hash.trim_start_matches('#');
        if let Some((key, signature)) = raw.split_once('.')
            && valid_segment(key)
            && valid_segment(signature)
        {
            return Self {
                key: key.into(),
                token: raw.into(),
            };
        }
        let key = url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
            .find_map(|(k, v)| (k == "share" && valid_segment(&v)).then(|| v.into_owned()))
            .unwrap_or_default();
        Self {
            key,
            token: String::new(),
        }
    }
    pub fn url(&self, op: &str) -> String {
        share_path(op, &self.key, None)
    }
}
#[derive(Default)]
pub struct Timeline {
    pub current: Value,
    pub earlier: Vec<Value>,
    pub cursor: Option<String>,
    sequence: Option<i64>,
}
impl Timeline {
    pub fn snapshot(&mut self, data: &Value) {
        let seq = data["snapshotSequence"].as_i64();
        if self.sequence.is_some() && seq < self.sequence {
            return;
        }
        self.sequence = seq;
        let mut history = std::mem::take(&mut self.earlier);
        let previous = self.cursor.take();
        if self.current["thread"]["id"] == data["projection"]["thread"]["id"] {
            history.extend_from_slice(rows(&self.current, "visibleTurnItems"));
        } else {
            history.clear();
        }
        self.current = data["projection"].clone();
        self.cursor = data["historyCursor"].as_str().map(str::to_string);
        if self.cursor.is_some()
            && let Some(first) = rows(&self.current, "visibleTurnItems").first()
            && let Some(n) = history.iter().position(|v| {
                v["sourceItemId"] == first["sourceItemId"]
                    && v["sourceThreadId"] == first["sourceThreadId"]
            })
        {
            history.truncate(n);
            if !history.is_empty() {
                self.earlier = history;
                self.cursor = previous;
            }
        }
    }
    pub fn prepend(&mut self, request: &str, page: Value) {
        if self.cursor.as_deref() != Some(request) {
            return;
        }
        let mut older = rows(&page, "items").to_vec();
        let ids = self
            .earlier
            .iter()
            .map(|v| s(v, "sourceItemId"))
            .collect::<std::collections::HashSet<_>>();
        older.retain(|row| !ids.contains(s(row, "sourceItemId")));
        older.append(&mut self.earlier);
        self.earlier = older;
        self.cursor = page["nextCursor"].as_str().map(str::to_string);
    }
    pub fn visible_rows(&self) -> impl Iterator<Item = &Value> {
        self.earlier
            .iter()
            .chain(rows(&self.current, "visibleTurnItems"))
    }
    pub fn items(&self) -> impl Iterator<Item = &Value> {
        self.visible_rows().map(|v| &v["item"])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn invite_is_not_taken_from_query_as_a_credential() {
        let segment = "ABcdEFGHijklMNOPQRST_f";
        let token = format!("{segment}.{segment}");
        let fresh = Invitation::parse(&format!("#{token}"), "");
        assert_eq!(fresh.key, segment);
        assert_eq!(fresh.token, token);
        let resumed = Invitation::parse("", &format!("?share={segment}"));
        assert!(resumed.token.is_empty());
        assert_eq!(
            resumed.url("session"),
            format!("/api/guest/session?share={segment}")
        );
        assert!(
            Invitation::parse("", &format!("?share={token}"))
                .key
                .is_empty()
        );
    }
    #[test]
    fn stale_history_cannot_replace_newer_context() {
        let mut t = Timeline::default();
        let row =
            |key: &str| json!({"sourceItemId":key,"sourceThreadId":"thread","item":{"id":key}});
        let mut opening = json!({"snapshotSequence":9,"historyCursor":"earlier","projection":{"thread":{"id":"a"},"visibleTurnItems":[row("b")]}});
        t.snapshot(&opening);
        let page = json!({"items":[row("a")],"nextCursor":null});
        t.prepend("stale", page.clone());
        assert_eq!(t.items().count(), 1);
        t.prepend("earlier", page);
        opening["snapshotSequence"] = json!(8);
        t.snapshot(&opening);
        assert_eq!(t.items().count(), 2);
    }
}
