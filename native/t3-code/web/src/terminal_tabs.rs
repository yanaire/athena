//! A terminal choice is a UI hint, never a request to start or restart a shell.
//! Unlike v0.1.15 terminalUiStateStore's profile-wide localStorage, the Rust
//! web client remembers only a tab ID and manager within sessionStorage. It
//! survives a reload of that tab, not a fresh independent browser session.
use crate::s;
use serde_json::{Value, json};

pub const PREFIX: &str = "t3/terminal/v1/";

pub fn key(auth: &Value, environment: &str, project: &str, thread: &str) -> Option<String> {
    let session = s(auth, "sessionId");
    if auth["authenticated"] != true
        || auth["sessionMethod"] != "browser-session-cookie"
        || [session, environment, project, thread]
            .iter()
            .any(|id| id.trim().is_empty())
    {
        return None;
    }
    Some(format!(
        "{PREFIX}{}",
        json!([session, environment, project, thread])
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cycle {
    Previous,
    Next,
}

/// Pin the two default terminal bindings, not the global browser tab keys.
/// Shift changes a US bracket to a brace on macOS. Retain physical bracket
/// codes for that case, but do not turn other printable symbols into commands.
pub fn cycle_shortcut(
    platform: &str,
    key: &str,
    code: &str,
    ctrl: bool,
    alt: bool,
    meta: bool,
    shift: bool,
) -> Option<Cycle> {
    let platform = platform.to_ascii_lowercase();
    let mac = ["mac", "iphone", "ipad", "ipod"]
        .iter()
        .any(|name| platform.contains(name));
    let matches = if mac {
        meta && shift && !ctrl && !alt
    } else {
        ctrl && alt && !meta && !shift
    };
    if !matches {
        return None;
    }
    match (key, code) {
        ("[", _) => Some(Cycle::Previous),
        ("]", _) => Some(Cycle::Next),
        ("{", "BracketLeft") if mac => Some(Cycle::Previous),
        ("}", "BracketRight") if mac => Some(Cycle::Next),
        _ => None,
    }
}

#[derive(Default)]
pub struct Tabs {
    pub manager: String,
    pub ids: Vec<String>,
}

impl Tabs {
    /// Neither a partial packet nor a malformed list is an instruction to
    /// forget an existing choice or implicitly create the default shell.
    pub fn snapshot(data: &Value, environment: &str, thread: &str) -> Option<Self> {
        if (!data["type"].is_null() && data["type"] != "snapshot")
            || (!data["environmentId"].is_null() && data["environmentId"] != environment)
            || (!data["managerId"].is_null() && !data["managerId"].is_string())
            || thread.is_empty()
        {
            return None;
        }
        let mut ids = Vec::new();
        for row in data["terminals"].as_array()? {
            let owner = row["threadId"].as_str()?;
            let id = row["terminalId"].as_str()?;
            if owner.trim().is_empty() || id.trim().is_empty() {
                return None;
            }
            if owner == thread
                && (row["environmentId"].is_null() || row["environmentId"] == environment)
            {
                ids.push(id.to_owned());
            }
        }
        ids.sort();
        ids.dedup();
        Some(Self {
            manager: s(data, "managerId").to_owned(),
            ids,
        })
    }

    pub fn has(&self, id: &str) -> bool {
        self.ids.iter().any(|entry| entry == id)
    }

    pub fn adjacent(&self, active: &str, direction: Cycle) -> Option<String> {
        let count = self.ids.len();
        if count < 2 {
            return None;
        }
        let position = self.ids.iter().position(|id| id == active)?;
        let index = match direction {
            Cycle::Previous => (position + count - 1) % count,
            Cycle::Next => (position + 1) % count,
        };
        Some(self.ids[index].clone())
    }

    pub fn encode(&self, id: &str) -> Option<String> {
        self.has(id).then(|| json!([self.manager, id]).to_string())
    }

    pub fn restore(&self, value: &str) -> Option<String> {
        let (manager, id): (String, String) = serde_json::from_str(value).ok()?;
        (manager == self.manager && self.has(&id)).then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_scope_requires_a_confirmed_browser_identity_and_unambiguous_route() {
        let mut auth =
            json!({"authenticated":true,"sessionId":"s","sessionMethod":"browser-session-cookie"});
        let original = key(&auth, "a:b", "c", "t").unwrap();
        assert!(original.starts_with(PREFIX));
        assert_ne!(key(&auth, "a", "b:c", "t").unwrap(), original);
        assert_ne!(key(&auth, "a:b", "c", "other").unwrap(), original);
        assert!(key(&auth, "", "c", "t").is_none());
        auth["sessionId"] = "other".into();
        assert_ne!(key(&auth, "a:b", "c", "t").unwrap(), original);
        auth["sessionMethod"] = "bearer-access-token".into();
        assert!(key(&auth, "a:b", "c", "t").is_none());
    }

    #[test]
    fn restores_only_an_id_in_the_same_manager_and_current_thread() {
        let data = json!({"type":"snapshot","managerId":"one","terminals":[
            {"threadId":"t","terminalId":"omega","pid":42,"cwd":"not-in-browser"},
            {"threadId":"t","terminalId":"alpha"},
            {"threadId":"t","terminalId":"alpha"},
            {"threadId":"other","terminalId":"other"},
            {"threadId":"t","terminalId":"foreign","environmentId":"elsewhere"}
        ]});
        let mut tabs = Tabs::snapshot(&data, "env", "t").unwrap();
        assert_eq!(tabs.ids, ["alpha", "omega"]);
        let saved = tabs.encode("omega").unwrap();
        assert_eq!(saved, r#"["one","omega"]"#);
        assert_eq!(tabs.restore(&saved).as_deref(), Some("omega"));
        assert!(tabs.encode("other").is_none());
        assert!(tabs.restore(r#"["one","foreign"]"#).is_none());
        assert!(tabs.restore("malformed").is_none());
        tabs.manager = "two".into();
        assert!(tabs.restore(&saved).is_none());
        tabs.manager = "one".into();
        tabs.ids.pop();
        assert!(tabs.restore(&saved).is_none());
    }

    #[test]
    fn a_missing_or_partial_list_is_not_an_empty_snapshot() {
        for data in [
            json!({}),
            json!({"terminals":null}),
            json!({"terminals":[{"terminalId":"omega"}]}),
            json!({"terminals":[{"threadId":"t","terminalId":" "}]}),
            json!({"environmentId":"other","terminals":[]}),
            json!({"type":"loading","terminals":[]}),
        ] {
            assert!(Tabs::snapshot(&data, "env", "t").is_none());
        }
        assert!(
            Tabs::snapshot(&json!({"terminals":[]}), "env", "t")
                .unwrap()
                .ids
                .is_empty()
        );
    }

    #[test]
    fn shortcuts_use_exact_platform_modifiers_and_keep_ordinary_brackets() {
        for platform in ["MacIntel", "iPad", "Win32", "Linux x86_64"] {
            for mask in 0..16 {
                let ctrl = mask & 1 != 0;
                let alt = mask & 2 != 0;
                let meta = mask & 4 != 0;
                let shift = mask & 8 != 0;
                let mac = matches!(platform, "MacIntel" | "iPad");
                let chord = |key, code| cycle_shortcut(platform, key, code, ctrl, alt, meta, shift);
                let valid = mask == if mac { 12 } else { 3 };
                assert_eq!(chord("[", ""), valid.then_some(Cycle::Previous));
                assert_eq!(chord("]", ""), valid.then_some(Cycle::Next));
                assert_eq!(
                    chord("{", "BracketLeft"),
                    (valid && mac).then_some(Cycle::Previous)
                );
                assert_eq!(
                    chord("}", "BracketRight"),
                    (valid && mac).then_some(Cycle::Next)
                );
                assert_eq!(chord("}", "KeyH"), None);
                assert_eq!(chord("ㄴ", "BracketLeft"), None);
            }
        }
    }

    #[test]
    fn cycles_in_display_order_excluding_missing_or_single_tabs() {
        let mut tabs = Tabs::default();
        assert_eq!(tabs.adjacent("a", Cycle::Previous), None);
        tabs.ids.push("a".to_owned());
        assert_eq!(tabs.adjacent("a", Cycle::Next), None);
        tabs.ids.extend(["c".into(), "b".into()]);
        assert_eq!(tabs.adjacent("missing", Cycle::Next), None);
        for (active, prev, next) in [("a", "b", "c"), ("c", "a", "b"), ("b", "c", "a")] {
            assert_eq!(
                tabs.adjacent(active, Cycle::Previous).as_deref(),
                Some(prev)
            );
            assert_eq!(tabs.adjacent(active, Cycle::Next).as_deref(), Some(next));
        }
    }
}

/// Only a confirmed close of the last listed terminal can hide the panel.
/// The RPC and the inventory stream run independently. A terminal's own
/// "closed" or "exited" event is not evidence that the inventory is empty.
#[derive(Default)]
pub struct LastClose {
    sequence: u64,
    pending: Option<Attempt>,
}

struct Attempt {
    manager: String,
    target: String,
    acknowledged: bool,
    empty: bool,
}

impl LastClose {
    pub fn start(&mut self, tabs: &Tabs, active: &str) -> Option<u64> {
        if self.pending.is_some()
            || active.is_empty()
            || tabs.manager.trim().is_empty()
            || tabs.ids.len() != 1
            || !tabs.has(active)
        {
            return None;
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.pending = Some(Attempt {
            manager: tabs.manager.clone(),
            target: active.to_owned(),
            acknowledged: false,
            empty: false,
        });
        Some(self.sequence)
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn current(&self, id: u64) -> bool {
        self.pending() && self.sequence == id
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn acknowledge(&mut self, id: u64) -> bool {
        if self.current(id)
            && let Some(request) = &mut self.pending
        {
            request.acknowledged = true;
            return self.finish();
        }
        false
    }

    pub fn observe(&mut self, tabs: &Tabs) -> bool {
        let Some(request) = &mut self.pending else {
            return false;
        };
        // Another terminal, manager rollover or ID reuse after removal
        // supersedes the previous close. Do not close the new surface.
        if request.manager != tabs.manager
            || (!tabs.ids.is_empty()
                && (request.empty || tabs.ids.len() != 1 || !tabs.has(&request.target)))
        {
            self.cancel();
            return false;
        }
        request.empty = tabs.ids.is_empty();
        self.finish()
    }

    fn finish(&mut self) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|r| r.acknowledged && r.empty)
        {
            self.cancel();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod last_close_tests {
    use super::*;

    fn list(manager: &str, ids: &[&str]) -> Tabs {
        Tabs {
            manager: manager.to_owned(),
            ids: ids.iter().map(|id| id.to_string()).collect(),
        }
    }

    #[test]
    fn requires_empty_inventory_and_matching_ack_in_either_order_exactly_once() {
        let mut close = LastClose::default();
        let one = list("one", &["t"]);
        let empty = list("one", &[]);
        assert!(!close.observe(&empty));
        let id = close.start(&one, "t").unwrap();
        assert!(close.start(&one, "t").is_none());
        assert!(!close.acknowledge(id));
        assert!(!close.observe(&one));
        assert!(close.observe(&empty));
        assert!(!close.observe(&empty));
        let next = close.start(&one, "t").unwrap();
        assert!(!close.observe(&empty));
        assert!(!close.acknowledge(id));
        assert!(close.acknowledge(next));
        assert!(!close.acknowledge(next));
    }

    #[test]
    fn changed_managers_siblings_reused_ids_and_cancelled_requests_never_hide_the_drawer() {
        let one = list("one", &["t"]);
        let empty = list("one", &[]);
        let mut close = LastClose::default();
        for invalid in [
            list("", &["t"]),
            list("one", &["u"]),
            list("one", &["t", "u"]),
            list("one", &[]),
        ] {
            assert!(close.start(&invalid, "t").is_none());
        }
        for changed in [
            list("other", &[]),
            list("one", &["t", "u"]),
            list("one", &["u"]),
        ] {
            let id = close.start(&one, "t").unwrap();
            assert!(!close.observe(&changed));
            assert!(!close.observe(&empty));
            assert!(!close.acknowledge(id));
        }
        let reuse = close.start(&one, "t").unwrap();
        assert!(!close.observe(&empty));
        assert!(!close.observe(&one));
        assert!(!close.acknowledge(reuse));
        let rejected = close.start(&one, "t").unwrap();
        close.cancel();
        assert!(!close.current(rejected));
        assert!(!close.observe(&empty));
    }
}

/// The active tab can disappear in the session stream before its inventory
/// is refreshed. Preserve the *visible* order from just before that event.
/// The hint never authorizes an attach by itself.
pub struct Departure {
    manager: String,
    order: Vec<String>,
    index: usize,
}

impl Tabs {
    pub fn departure(&self, active: &str) -> Option<Departure> {
        if self.manager.trim().is_empty() {
            return None;
        }
        let index = self.ids.iter().position(|id| id == active)?;
        Some(Departure {
            manager: self.manager.clone(),
            order: self.ids.clone(),
            index,
        })
    }
}

impl Departure {
    pub fn stale(&self, current: &Tabs) -> bool {
        self.manager == current.manager && current.has(&self.order[self.index])
    }

    /// v0.1.15 terminalUiStateStore closes other missing IDs first, with
    /// newly observed IDs appended to the survivors. No split groups here.
    pub fn successor(&self, current: &Tabs) -> Option<String> {
        if current.manager != self.manager || self.stale(current) {
            return None;
        }
        let live: std::collections::BTreeSet<_> = current.ids.iter().collect();
        let prior: std::collections::BTreeSet<_> = self.order.iter().collect();
        self.order[self.index + 1..]
            .iter()
            .find(|id| live.contains(id))
            .or_else(|| current.ids.iter().find(|id| !prior.contains(id)))
            .or_else(|| {
                self.order[..self.index]
                    .iter()
                    .rev()
                    .find(|id| live.contains(id))
            })
            .cloned()
    }
}

#[cfg(test)]
mod neighbor_tests {
    use super::*;

    fn tabs(ids: &[&str]) -> Tabs {
        Tabs {
            manager: "manager".into(),
            ids: ids.iter().map(|id| id.to_string()).collect(),
        }
    }

    #[test]
    fn only_selects_a_live_successor_in_the_previously_visible_order() {
        let original = tabs(&["a", "b", "c", "d"]);
        for (active, survivors, expected) in [
            ("a", vec!["b", "c", "d"], Some("b")),
            ("b", vec!["a", "c", "d"], Some("c")),
            ("d", vec!["a", "b", "c"], Some("c")),
            ("b", vec!["a", "d"], Some("d")),
            ("d", vec!["a", "c", "e"], Some("e")),
            ("c", vec!["a", "b"], Some("b")),
            ("b", vec!["a", "b", "d"], None),
            ("d", vec![], None),
        ] {
            let removed = original.departure(active).unwrap();
            let latest = tabs(&survivors);
            assert_eq!(removed.successor(&latest).as_deref(), expected);
        }
    }

    #[test]
    fn stale_inventory_or_replacement_manager_cannot_revive_an_old_hint() {
        let mut old = tabs(&["a", "b", "c"]);
        assert!(old.departure("missing").is_none());
        let gone = old.departure("b").unwrap();
        old.ids.retain(|id| id != "b");
        assert!(gone.stale(&tabs(&["a", "b", "c"])));
        assert_eq!(gone.successor(&old).as_deref(), Some("c"));
        old.manager = "new".into();
        assert!(!gone.stale(&old));
        assert_eq!(gone.successor(&old), None);
        old.manager.clear();
        assert!(old.departure("a").is_none());
    }
}
