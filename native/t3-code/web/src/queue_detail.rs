//! A bounded stream may keep an enqueued run but omit its author message.
//! Never infer a turn-item ID from a message ID. The existing owner detail
//! lookup returns a full projection: keep only one validated preview.
use crate::{Timeline, queue_resume, rows, s};
use serde_json::Value;

#[derive(Clone, PartialEq)]
pub struct Target {
    session: String,
    environment: String,
    project: String,
    pub thread: String,
    pub run: String,
    message: String,
    revision: i64,
    updated: Option<String>,
    status: String,
    held: bool,
    position: Option<u64>,
}

pub struct Preview {
    pub text: String,
    pub files: Vec<(String, u64)>,
}

fn unique<'a>(data: &'a Value, table: &str, id: &str) -> Option<&'a Value> {
    let mut found = rows(data, table).iter().filter(|row| row["id"] == id);
    let row = found.next()?;
    found.next().is_none().then_some(row)
}

fn local_author(row: &Value) -> bool {
    row["context"]["guest"].is_null()
        && [
            "scheduledTaskId",
            "linkedSender",
            "senderThreadId",
            "delegatedCompletion",
            "notification",
        ]
        .into_iter()
        .all(|key| row[key].is_null())
        && row["watchEvent"] != true
}

fn valid_run(r: &Value) -> bool {
    queue_resume::queued(r)
        && matches!(r["status"].as_str(), Some("queued" | "preparing"))
        && !s(r, "id").is_empty()
        && !s(r, "userMessageId").is_empty()
        && !s(r, "userMessageId").starts_with("scheduled-task-message:")
        && (r["createdBy"].is_null() || r["createdBy"] == "user")
        && local_author(r)
}

impl Target {
    pub fn for_missing(
        auth: &Value,
        environment: &str,
        project: &str,
        thread: &str,
        timeline: &Timeline,
        run: &Value,
    ) -> Option<Self> {
        let session = s(auth, "sessionId");
        let source = &timeline.current;
        let owner = &source["thread"];
        if auth["authenticated"] != true
            || auth["sessionMethod"] != "browser-session-cookie"
            || !["orchestration:read", "orchestration:operate"]
                .iter()
                .all(|scope| rows(auth, "permissions").iter().any(|p| p == scope))
            || [session, environment, project, thread]
                .iter()
                .any(|v| v.is_empty())
            || (timeline.cursor.is_none() && timeline.earlier.is_empty())
            || owner["id"] != thread
            || owner["projectId"] != project
            || (!owner["environmentId"].is_null() && owner["environmentId"] != environment)
            || !owner["archivedAt"].is_null()
            || !owner["deletedAt"].is_null()
            || run["threadId"] != thread
            || !valid_run(run)
            || rows(source, "messages")
                .iter()
                .any(|m| m["id"] == run["userMessageId"])
        {
            return None;
        }
        Some(Self {
            session: session.into(),
            environment: environment.into(),
            project: project.into(),
            thread: thread.into(),
            run: s(run, "id").into(),
            message: s(run, "userMessageId").into(),
            revision: timeline.sequence?,
            updated: owner["updatedAt"].as_str().map(str::to_owned),
            status: s(run, "status").into(),
            held: run["queueHeld"] == true,
            position: run["queuePosition"].as_u64(),
        })
    }

    pub fn matches(
        &self,
        auth: &Value,
        environment: &str,
        project: &str,
        thread: &str,
        timeline: &Timeline,
    ) -> bool {
        let Some(run) = unique(&timeline.current, "runs", &self.run) else {
            return false;
        };
        Self::for_missing(auth, environment, project, thread, timeline, run).as_ref() == Some(self)
    }

    /// getThreadProjection returns the projection itself, not a snapshot.
    /// Check both records before copying text or file labels. The caller
    /// separately checks that the subscribed revision has not changed.
    pub fn extract(&self, projection: &Value) -> Option<Preview> {
        let owner = &projection["thread"];
        let run = unique(projection, "runs", &self.run)?;
        let msg = unique(projection, "messages", &self.message)?;
        if owner["id"] != self.thread
            || owner["projectId"] != self.project
            || (!owner["environmentId"].is_null() && owner["environmentId"] != self.environment)
            || owner["updatedAt"].as_str() != self.updated.as_deref()
            || !owner["archivedAt"].is_null()
            || !owner["deletedAt"].is_null()
            || !valid_run(run)
            || run["threadId"] != self.thread
            || run["userMessageId"] != self.message
            || run["status"] != self.status
            || (run["queueHeld"] == true) != self.held
            || run["queuePosition"].as_u64() != self.position
            || msg["threadId"] != self.thread
            || msg["runId"] != self.run
            || msg["role"] != "user"
            || msg["createdBy"] != "user"
            || !local_author(msg)
            || !matches!(
                msg["creationSource"].as_str(),
                Some("web" | "desktop" | "mobile" | "cli")
            )
            || msg["streaming"] == true
            || !(msg["inlineContextLength"].is_null() || msg["inlineContextLength"] == 0)
        {
            return None;
        }
        let text = msg["text"].as_str()?;
        let items = msg["attachments"].as_array()?;
        if text.len() > 1_048_576
            || items.len() > 32
            || (text.trim().is_empty() && items.is_empty())
            || [
                "t3-context:",
                "<terminal_context",
                "<element_context",
                "<preview_annotation",
                "<review_comment",
            ]
            .iter()
            .any(|marker| text.contains(marker))
        {
            return None;
        }
        let mut files = Vec::with_capacity(items.len());
        for item in items {
            let name = item["name"].as_str()?;
            if name.trim().is_empty()
                || name.len() > 1024
                || name.contains(['/', '\\'])
                || name.chars().any(char::is_control)
            {
                return None;
            }
            files.push((name.to_owned(), item["sizeBytes"].as_u64()?));
        }
        Some(Preview {
            text: text.to_owned(),
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> (Value, Timeline, Value) {
        let auth = json!({"authenticated":true,"sessionId":"a","sessionMethod":"browser-session-cookie",
            "permissions":["orchestration:read","orchestration:operate"]});
        let mut timeline = Timeline::default();
        timeline.snapshot(&json!({"snapshotSequence":9,"historyCursor":"older","projection":{
            "thread":{"id":"t","projectId":"p","updatedAt":"now"},
            "runs":[{"id":"r","threadId":"t","status":"queued","queueHeld":false,"queuePosition":2,
                "userMessageId":"m","completedAt":null}],"messages":[]
        }}));
        let mut detail = timeline.current.clone();
        detail["messages"] = json!([{"id":"m","threadId":"t","runId":"r","role":"user",
            "createdBy":"user","creationSource":"web","text":"B edited\\n  second",
            "attachments":[{"id":"private","name":"note.txt","sizeBytes":20,"url":"private"}]}]);
        (auth, timeline, detail)
    }
    fn target(auth: &Value, t: &Timeline) -> Option<Target> {
        Target::for_missing(auth, "e", "p", "t", t, &t.current["runs"][0])
    }
    #[test]
    fn requires_the_same_authorized_browser_session_route_and_revision() {
        let (auth, mut t, _) = sample();
        let key = target(&auth, &t).unwrap();
        assert!(key.matches(&auth, "e", "p", "t", &t));
        for field in ["sessionId", "authenticated", "sessionMethod", "permissions"] {
            let mut changed = auth.clone();
            changed[field] = Value::Null;
            assert!(target(&changed, &t).is_none());
        }
        for permissions in [
            json!(["orchestration:read"]),
            json!(["orchestration:operate"]),
        ] {
            let mut changed = auth.clone();
            changed["permissions"] = permissions;
            assert!(target(&changed, &t).is_none());
        }
        let mut other = auth.clone();
        other["sessionId"] = json!("other");
        assert!(!key.matches(&other, "e", "p", "t", &t));
        assert!(!key.matches(&auth, "another", "p", "t", &t));
        assert!(!key.matches(&auth, "e", "else", "t", &t));
        assert!(!key.matches(&auth, "e", "p", "wrong", &t));
        t.sequence = Some(10);
        assert!(!key.matches(&auth, "e", "p", "t", &t));
        t.cursor = None;
        assert!(target(&auth, &t).is_none());
    }
    #[test]
    fn recovers_only_the_author_text_and_descriptors_for_the_missing_message() {
        let (auth, mut t, mut detail) = sample();
        let key = target(&auth, &t).unwrap();
        let record = key.extract(&detail).unwrap();
        assert_eq!(record.text, detail["messages"][0]["text"].as_str().unwrap());
        assert_eq!(record.files, [("note.txt".to_owned(), 20)]);
        detail["messages"][0]["text"] = json!("");
        assert!(key.extract(&detail).is_some());
        t.current["messages"] = detail["messages"].clone();
        assert!(target(&auth, &t).is_none());
        assert!(!key.matches(&auth, "e", "p", "t", &t));
    }
    #[test]
    fn rejects_wrong_row_or_queue_state_and_does_not_parse_context_as_text() {
        let (auth, t, detail) = sample();
        let key = target(&auth, &t).unwrap();
        for (path, bad) in [
            ("/thread/id", json!("x")),
            ("/thread/projectId", json!("x")),
            ("/thread/updatedAt", json!("past")),
            ("/runs/0/status", json!("running")),
            ("/runs/0/queueHeld", json!(true)),
            ("/runs/0/queuePosition", json!(4)),
            ("/runs/0/completedAt", json!("then")),
            ("/runs/0/userMessageId", json!("x")),
            ("/runs/0/id", json!("x")),
            ("/messages/0/role", json!("assistant")),
            ("/messages/0/createdBy", json!("agent")),
            ("/messages/0/creationSource", json!("mcp")),
            (
                "/messages/0/text",
                json!("see [item](t3-context://v1/thread/x)"),
            ),
            ("/messages/0/id", json!("x")),
            ("/messages/0/threadId", json!("x")),
            ("/messages/0/runId", json!("x")),
            ("/messages/0/attachments/0/name", json!("private/path.txt")),
            ("/messages/0/attachments/0/sizeBytes", json!(-1)),
        ] {
            let mut invalid = detail.clone();
            *invalid.pointer_mut(path).unwrap() = bad;
            assert!(key.extract(&invalid).is_none(), "{path}");
        }
        for field in [
            "senderThreadId",
            "scheduledTaskId",
            "delegatedCompletion",
            "notification",
            "linkedSender",
        ] {
            let mut invalid = detail.clone();
            invalid["messages"][0][field] = json!("x");
            assert!(key.extract(&invalid).is_none());
        }
        let mut guest = detail.clone();
        guest["messages"][0]["context"] = json!({"guest":{"text":"private"}});
        assert!(key.extract(&guest).is_none());
        for table in ["runs", "messages"] {
            let mut duplicate = detail.clone();
            duplicate[table]
                .as_array_mut()
                .unwrap()
                .push(detail[table][0].clone());
            assert!(key.extract(&duplicate).is_none());
        }
    }
}
