//! Suggestions are transient, identified by the exact run that produced
//! them. They never enter the message log, history or a subsequent prompt.
use super::*;
use crate::rpc::Stream;
use std::collections::VecDeque;
use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Suggestions {
    pending: std::sync::Mutex<VecDeque<(String, Value)>>,
    changed: watch::Sender<u64>,
}
fn eligible(thread: &Value) -> bool {
    thread["archivedAt"].is_null()
        && thread["deletedAt"].is_null()
        && thread["delegatedFrom"].is_null()
        && thread["lineage"]["relationshipToParent"] != "subagent"
        && thread["lineage"]["workflowStep"] != true
        && !crate::mcp::remote::fenced(thread)
}
// Match announcedRun/latestExecutedRun: only an unstarted cancellation
// permits looking back. Rank actual executions before checking success;
// a newer failure, interruption or active run must hide any old prediction.
fn suggestion_run(p: &Projection) -> Option<&Value> {
    let thread = &p.0["thread"];
    if !eligible(thread) {
        return None;
    }
    let runs = p.rows("runs");
    let latest = runs.last()?;
    let skipped =
        |r: &Value| r["status"] == "cancelled" && r.get("startedAt") == Some(&Value::Null);
    let run = if skipped(latest) {
        // Held items may finish in a different order than they were queued.
        runs.iter()
            .filter(|r| r["status"] != "queued" && !skipped(r))
            .max_by_key(|r| {
                (
                    r["completedAt"].is_null(),
                    r["completedAt"]
                        .as_str()
                        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                        .map(|v| v.timestamp_millis()),
                    r["ordinal"].as_u64(),
                )
            })?
    } else {
        latest
    };
    (run["threadId"] == thread["id"]).then_some(run)
}
fn cleaned(message: &Value, suggestion: &str) -> Option<String> {
    let text = suggestion.trim();
    if text.is_empty()
        || text.len() > 2048
        || text.starts_with("Delegated task")
        || text
            .chars()
            .any(|v| v.is_control() && !matches!(v, '\n' | '\t'))
    {
        return None;
    }
    let source = message["text"].as_str().unwrap_or_default();
    let inline = message["inlineContextLength"].as_u64().unwrap_or_default() as usize;
    let stripped = source.chars().skip(inline).collect::<String>();
    if message["attachments"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
        && text.to_lowercase() == stripped.trim().to_lowercase()
    {
        return None;
    }
    Some(text.into())
}
impl Turn {
    fn accepts_prediction(&self, db: &Connection) -> Result<bool> {
        if self.external.is_some()
            || !self.intent["continuation"].is_null()
            || crate::db::Database::settings_from(db)?["promptSuggestionsEnabled"] != true
        {
            return Ok(false);
        }
        let p = Projection::load(db, &self.thread)?;
        Ok(suggestion_run(&p).is_some_and(|r| {
            r["id"] == self.run && matches!(r["status"].as_str(), Some("running" | "completed"))
        }))
    }
    pub(super) fn suggestions_enabled(&self) -> bool {
        self.host
            .database
            .read(|db| self.accepts_prediction(db))
            .unwrap_or(false)
    }
    pub(super) fn suggest(&self, suggestion: &str) {
        let Some(text) = cleaned(&self.message, suggestion) else {
            return;
        };
        // Recheck the exact run and settings under one lock before storing
        // a late provider result. A disabled or superseded turn is discarded.
        let _ = self.host.database.read(|db| {
            if self.accepts_prediction(db)? {
                self.host
                    .suggestions
                    .store(&self.thread, Some(json!({"runId":self.run,"text":text})));
            }
            Ok(())
        });
    }
}
impl Suggestions {
    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }
    pub(crate) fn lookup(&self, thread: &str, run: &str) -> Option<Value> {
        self.pending
            .lock()
            .unwrap()
            .iter()
            .find(|(key, v)| key == thread && v["runId"] == run)
            .map(|(_, v)| v.clone())
    }
    pub(crate) fn clear(&self) {
        self.pending.lock().unwrap().clear();
        self.changed.send_modify(|n| *n += 1);
    }
    pub(super) fn store(&self, thread: &str, value: Option<Value>) {
        let mut entries = self.pending.lock().unwrap();
        let n = entries.len();
        entries.retain(|(key, _)| key != thread);
        if let Some(value) = value {
            entries.push_back((thread.into(), value));
            if entries.len() > 128 {
                entries.pop_front();
            }
        } else if entries.len() == n {
            return;
        }
        drop(entries);
        self.changed.send_modify(|n| *n += 1);
    }
    pub(crate) async fn stream(&self, host: &Host, thread: &str, sink: &Stream) -> Result<()> {
        let mut update = self.subscribe();
        let mut changes = host.database.changes.subscribe();
        let mut config = host.database.config_changes.subscribe();
        let mut previous = None;
        loop {
            changes.borrow_and_update();
            update.borrow_and_update();
            config.borrow_and_update();
            let value = host.database.read(|db| {
                let p = Projection::load(db, thread)?;
                if crate::db::Database::settings_from(db)?["promptSuggestionsEnabled"] != true {
                    return Ok(Value::Null);
                }
                let Some(run) = suggestion_run(&p).filter(|r| r["status"] == "completed") else {
                    return Ok(Value::Null);
                };
                Ok(self
                    .lookup(thread, required(run, "id")?)
                    .unwrap_or_default())
            })?;
            if previous.as_ref() != Some(&value) {
                sink.one(value.clone()).await?;
                previous = Some(value);
            }
            tokio::select! {v=update.changed()=>v?,v=changes.changed()=>v?,v=config.changed()=>v?}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestion_never_replays_an_attachment_or_wake() {
        assert!(
            cleaned(
                &json!({"text":"look at THIS","attachments":[{}]}),
                " Look at this "
            )
            .is_none()
        );
        assert!(cleaned(&json!({}), "Delegated task #14 finished").is_none());
        assert_eq!(
            cleaned(&json!({}), " \n 다음 테스트를 실행해 줘 \n").as_deref(),
            Some("다음 테스트를 실행해 줘")
        );
    }
    #[test]
    fn ephemeral_and_keyed_to_the_turn() {
        let store = Suggestions::default();
        store.store("chat", Some(json!({"runId":"old","text":"old suggestion"})));
        assert!(store.lookup("chat", "next").is_none());
        store.store(
            "chat",
            Some(json!({"runId":"next","text":"new suggestion"})),
        );
        assert!(store.lookup("chat", "old").is_none());
        store.clear();
        assert!(store.lookup("chat", "next").is_none());
    }
}

#[cfg(test)]
mod queue_tests;
