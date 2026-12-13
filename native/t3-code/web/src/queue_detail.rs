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
    version: Version,
    status: String,
    held: bool,
    position: Option<u64>,
}

// A missing-row lookup must match the entire snapshot. For a visible
// message a sibling run can keep streaming while the owner types; guard
// the author and attachment identities instead of resetting on each token.
#[derive(Clone, PartialEq)]
enum Version {
    Missing(i64, Option<String>),
    Visible {
        edited: Option<String>,
        source: String,
        files: Vec<FileIdentity>,
    },
}

// Match the five fields validated by db::queue::validate_message. Neither
// download URLs nor access grants belong in an edit or in the rendered UI.
#[derive(Clone, PartialEq)]
struct FileIdentity {
    id: String,
    name: String,
    size: u64,
    kind: Option<String>,
    mime: Option<String>,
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

/// v0.1.15 threadWorkflows + QueuedRunsControl: filter automatic
/// completions before sorting, but check authorship *after* picking the
/// last row. Never skip a guest or a missing row to edit an older prompt.
pub fn latest(projection: &Value) -> Option<&Value> {
    let messages = rows(projection, "messages");
    rows(projection, "runs")
        .iter()
        .filter(|r| r["status"] == "queued" && r["completedAt"].is_null())
        .filter(|r| {
            !messages.iter().any(|m| {
                m["id"] == r["userMessageId"]
                    && (!m["notification"].is_null() || !m["delegatedCompletion"].is_null())
            })
        })
        .max_by_key(|r| {
            let ordinal = r["ordinal"].as_u64().unwrap_or_default();
            (r["queuePosition"].as_u64().unwrap_or(ordinal), ordinal)
        })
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
        if (timeline.cursor.is_none() && timeline.earlier.is_empty())
            || rows(&timeline.current, "messages")
                .iter()
                .any(|m| m["id"] == run["userMessageId"])
        {
            return None;
        }
        let version = Version::Missing(
            timeline.sequence?,
            timeline.current["thread"]["updatedAt"]
                .as_str()
                .map(str::to_owned),
        );
        Self::bound(auth, environment, project, thread, timeline, run, version)
    }

    pub fn for_visible(
        auth: &Value,
        environment: &str,
        project: &str,
        thread: &str,
        timeline: &Timeline,
        run: &Value,
    ) -> Option<Self> {
        if !run["startedAt"].is_null() || !run["activeAttemptId"].is_null() {
            return None;
        }
        let msg = unique(
            &timeline.current,
            "messages",
            run["userMessageId"].as_str()?,
        )?;
        let (_, items) = author_body(msg, thread, run["id"].as_str()?, true)?;
        let mut files = Vec::with_capacity(items.len());
        for item in items {
            let id = item["id"].as_str().filter(|id| !id.is_empty())?;
            files.push(FileIdentity {
                id: id.to_owned(),
                name: s(item, "name").to_owned(),
                size: item["sizeBytes"].as_u64()?,
                kind: item["type"].as_str().map(str::to_owned),
                mime: item["mimeType"].as_str().map(str::to_owned),
            });
        }
        let version = Version::Visible {
            edited: msg["updatedAt"].as_str().map(str::to_owned),
            source: s(msg, "creationSource").to_owned(),
            files,
        };
        Self::bound(auth, environment, project, thread, timeline, run, version)
    }

    fn bound(
        auth: &Value,
        environment: &str,
        project: &str,
        thread: &str,
        timeline: &Timeline,
        run: &Value,
        version: Version,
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
            || owner["id"] != thread
            || owner["projectId"] != project
            || (!owner["environmentId"].is_null() && owner["environmentId"] != environment)
            || !owner["archivedAt"].is_null()
            || !owner["deletedAt"].is_null()
            || run["threadId"] != thread
            || !valid_run(run)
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
            version,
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
        let bind = match self.version {
            Version::Missing(..) => Self::for_missing,
            Version::Visible { .. } => Self::for_visible,
        };
        bind(auth, environment, project, thread, timeline, run).as_ref() == Some(self)
    }

    /// Only loaded rows let the editor revalidate both text and file identity
    /// after a rejected update without another explicit detail request.
    pub fn visible(&self) -> bool {
        matches!(self.version, Version::Visible { .. })
    }

    pub fn unchanged(&self, projection: &Value, preview: &Preview) -> bool {
        match self.version {
            Version::Missing(..) => true,
            Version::Visible { .. } => unique(projection, "messages", &self.message)
                .is_some_and(|m| m["text"] == preview.text),
        }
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
            || matches!(&self.version,Version::Missing(_,updated) if owner["updatedAt"].as_str()!=updated.as_deref())
            || !owner["archivedAt"].is_null()
            || !owner["deletedAt"].is_null()
            || !valid_run(run)
            || run["threadId"] != self.thread
            || run["userMessageId"] != self.message
            || run["status"] != self.status
            || (run["queueHeld"] == true) != self.held
            || run["queuePosition"].as_u64() != self.position
        {
            return None;
        }
        let (text, items) = author_body(msg, &self.thread, &self.run, self.visible())?;
        let mut files = Vec::with_capacity(items.len());
        for item in items {
            let name = s(item, "name");
            files.push((name.to_owned(), item["sizeBytes"].as_u64()?));
        }
        Some(Preview {
            text: text.to_owned(),
            files,
        })
    }
}

fn author_body<'a>(
    msg: &'a Value,
    thread: &str,
    run: &str,
    visible: bool,
) -> Option<(&'a str, &'a [Value])> {
    if msg["threadId"] != thread
        || msg["runId"] != run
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
    if text.len() > 1_048_576 || items.len() > 32 || (text.trim().is_empty() && items.is_empty()) {
        return None;
    }
    if visible {
        // The loaded row is already in the owner's timeline. Do not treat
        // ordinary documentation containing "t3-context:" as a hidden chip.
        // Editing structured records needs an actual context-aware editor.
        let records = &msg["context"]["records"];
        if !records.is_null() && !records.as_array().is_some_and(Vec::is_empty) {
            return None;
        }
    } else if [
        // Keep the existing conservative boundary for *unloaded* text.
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
    for item in items {
        let name = item["name"].as_str()?;
        if name.trim().is_empty()
            || name.len() > 1024
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return None;
        }
        item["sizeBytes"].as_u64()?;
    }
    Some((text, items))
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

    #[test]
    fn latest_uses_position_then_ordinal_without_skipping_missing_or_guest_authors() {
        let mut p = json!({"runs":[
            {"id":"later","status":"queued","ordinal":2,"userMessageId":"m","queuePosition":5},
            {"id":"earlier","status":"queued","ordinal":3,"userMessageId":"e","queuePosition":1},
            {"id":"automatic","status":"queued","ordinal":6,"userMessageId":"n"},
            {"id":"preparing","status":"preparing","ordinal":7,"queueHeld":true},
            {"id":"running","status":"running","ordinal":8}],
            "messages":[{"id":"n","notification":{}},{"id":"e"}]});
        assert_eq!(latest(&p).unwrap()["id"], "later");
        p["messages"][0]["notification"] = Value::Null;
        p["messages"][0]["delegatedCompletion"] = json!({});
        p["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"m","context":{"guest":{}}}));
        assert_eq!(latest(&p).unwrap()["id"], "later");
        p["runs"][1]["queuePosition"] = json!(5);
        assert_eq!(latest(&p).unwrap()["id"], "earlier");
        p["runs"][1]["status"] = json!("cancelled");
        p["runs"][0]["status"] = json!("completed");
        assert!(latest(&p).is_none());
    }

    #[test]
    fn loaded_editor_distinguishes_plain_documentation_from_structured_context() {
        let (auth, mut t, detail) = sample();
        t.current = detail;
        let prompt = "문서 예시: t3-context: 또는 <terminal_context> 라는 문자열";
        let bind =
            |t: &Timeline| Target::for_visible(&auth, "e", "p", "t", t, &t.current["runs"][0]);
        t.current["messages"][0]["text"] = json!(prompt);
        t.current["messages"][0]["context"] = json!({"version":1,"records":[]});
        assert_eq!(bind(&t).unwrap().extract(&t.current).unwrap().text, prompt);
        t.current["messages"][0]["context"]["records"] = json!([{"kind":"thread","contextId":"x"}]);
        assert!(bind(&t).is_none());
        t.current["messages"][0]["context"] = Value::Null;
        t.current["messages"][0]["inlineContextLength"] = json!(15);
        assert!(bind(&t).is_none());
    }

    #[test]
    fn visible_author_survives_unrelated_streaming_not_replacement_or_start() {
        let (auth, mut t, detail) = sample();
        t.current = detail;
        t.cursor = None;
        t.current["messages"][0]["attachments"][0]["type"] = json!("file");
        t.current["messages"][0]["attachments"][0]["mimeType"] = json!("text/plain");
        let key = Target::for_visible(&auth, "e", "p", "t", &t, &t.current["runs"][0]).unwrap();
        let original = key.extract(&t.current).unwrap();
        let valid = |t: &Timeline| {
            key.matches(&auth, "e", "p", "t", t) && key.unchanged(&t.current, &original)
        };
        t.current["thread"]["updatedAt"] = json!("stream");
        t.sequence = Some(10);
        assert!(valid(&t));
        assert!(!key.matches(&auth, "new", "p", "t", &t));
        for (path, v) in [
            ("/messages/0/attachments/0/id", json!("new")),
            ("/messages/0/attachments/0/name", json!("new.txt")),
            ("/messages/0/attachments/0/sizeBytes", json!(27)),
            ("/messages/0/attachments/0/type", json!("image")),
            ("/messages/0/attachments/0/mimeType", json!("text/html")),
            ("/messages/0/creationSource", json!("mobile")),
            ("/messages/0/text", json!("elsewhere")),
            ("/messages/0/role", json!("assistant")),
            ("/messages/0/createdBy", json!("system")),
            ("/runs/0/status", json!("running")),
        ] {
            let old = t.current.pointer_mut(path).unwrap().take();
            *t.current.pointer_mut(path).unwrap() = v;
            assert!(!valid(&t), "{path}");
            *t.current.pointer_mut(path).unwrap() = old;
        }
        for field in ["startedAt", "activeAttemptId"] {
            t.current["runs"][0][field] = json!("started");
            assert!(!valid(&t));
            t.current["runs"][0][field] = Value::Null;
        }
        t.current["messages"][0]["context"] = json!({"guest":{}});
        assert!(!valid(&t));
    }
}
