//! Composer predictions are ephemeral. Each window/connection owns its own
//! dismissal set, not a draft preference shared by unrelated environments.
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept,
    Dismiss,
}

#[derive(Default, PartialEq)]
pub struct Suggestions {
    dismissed: HashMap<String, HashSet<String>>,
}

impl Suggestions {
    pub fn dismiss(&mut self, thread: &str, run: &str) {
        self.dismissed
            .entry(thread.into())
            .or_default()
            .insert(run.into());
    }

    /// Shell, detail and the prediction stream can arrive in any order. A
    /// newer shell must hide the previous offer even before detail catches up.
    pub fn offered_run<'a>(
        &self,
        thread: &str,
        shell: &Value,
        detail: &'a Value,
    ) -> Option<&'a str> {
        if thread.is_empty()
            || shell["id"] != thread
            || detail["thread"]["id"] != thread
            || !shell["archivedAt"].is_null()
            || !detail["thread"]["archivedAt"].is_null()
            || !shell["activeRunId"].is_null()
        {
            return None;
        }
        let runs = detail["runs"].as_array()?;
        let latest = runs.last()?;
        if shell["latestRunId"] != latest["id"] || shell["status"] != latest["status"] {
            return None;
        }
        // A queued prompt promoted to Steer is cancelled before it starts.
        // Only skip it if that cancellation is actually present in detail.
        let run = if latest["status"] == "cancelled" && latest["startedAt"].is_null() {
            runs.iter()
                .filter(|r| {
                    r["status"] != "queued"
                        && !(r["status"] == "cancelled" && r["startedAt"].is_null())
                })
                .max_by_key(|r| {
                    (
                        r["completedAt"].is_null(),
                        r["completedAt"]
                            .as_str()
                            .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok()),
                        r["ordinal"].as_u64(),
                    )
                })?
        } else {
            latest
        };
        let id = run["id"].as_str()?;
        (run["status"] == "completed"
            && !id.is_empty()
            && !self
                .dismissed
                .get(thread)
                .is_some_and(|set| set.contains(id)))
        .then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn latest_completed_run_only_and_dismissals_live_in_one_environment() {
        let mut state = Suggestions::default();
        let shell = json!({"id":"t","latestRunId":"one","status":"completed"});
        let detail = json!({"thread":{"id":"t"},"runs":[{"id":"one","status":"completed"}]});
        assert_eq!(state.offered_run("t", &shell, &detail), Some("one"));
        assert_eq!(state.offered_run("other", &shell, &detail), None);
        for field in ["latestRunId", "status", "activeRunId", "archivedAt"] {
            let mut newer = shell.clone();
            newer[field] = json!("changed");
            assert_eq!(state.offered_run("t", &newer, &detail), None, "{field}");
        }
        for status in ["queued", "running", "failed", "interrupted"] {
            let mut updated = detail.clone();
            updated["runs"][0]["status"] = json!(status);
            let mut summary = shell.clone();
            summary["status"] = json!(status);
            assert_eq!(state.offered_run("t", &summary, &updated), None, "{status}");
        }
        state.dismiss("t", "one");
        state.dismiss("other", "two");
        assert_eq!(state.offered_run("t", &shell, &detail), None);
        assert_eq!(
            Suggestions::default().offered_run("t", &shell, &detail),
            Some("one")
        );
        let next = json!({"id":"t","latestRunId":"two","status":"completed"});
        let updated = json!({"thread":{"id":"t"},"runs":[{"id":"two","status":"completed"}]});
        assert_eq!(state.offered_run("t", &next, &updated), Some("two"));
    }

    #[test]
    fn cancelled_queue_must_be_visible_before_looking_back_at_executed_runs() {
        let state = Suggestions::default();
        let shell = json!({"id":"t","latestRunId":"steer","status":"cancelled"});
        let mut detail = json!({"thread":{"id":"t"},"runs":[
            {"id":"held","status":"completed","completedAt":"2026-12-12T11:31:00Z"},
            {"id":"first","status":"completed","completedAt":"2026-12-12T20:30:00+09:00"}
        ]});
        assert_eq!(state.offered_run("t", &shell, &detail), None);
        detail["runs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"steer","status":"cancelled","startedAt":null}));
        assert_eq!(state.offered_run("t", &shell, &detail), Some("held"));
        detail["runs"][2]["startedAt"] = json!("2026-12-12T11:32:00Z");
        assert_eq!(state.offered_run("t", &shell, &detail), None);
    }
}
