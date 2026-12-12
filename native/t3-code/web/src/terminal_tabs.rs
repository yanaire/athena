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
}
