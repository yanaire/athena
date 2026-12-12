//! v0.1.15 ChatView / ComposerPrimaryActions: the queue-only Resume action.
//! A manual continuation of an interrupted provider turn is a different action.
use crate::{rows, s};
use serde_json::Value;

/// Existing per-item actions also work on a deliberately deferred first turn
/// (preparing + held). It cannot by itself stand in for a held queue.
pub fn queued(run: &Value) -> bool {
    run["completedAt"].is_null() && (run["status"] == "queued" || run["queueHeld"] == true)
}

pub fn available(projection: &Value, thread: &str) -> bool {
    let owner = &projection["thread"];
    if thread.is_empty()
        || owner["id"] != thread
        || !owner["archivedAt"].is_null()
        || !owner["deletedAt"].is_null()
        || rows(projection, "runtimeRequests")
            .iter()
            .any(|r| r["status"] == "pending")
    {
        return false;
    }
    let mut held = false;
    for run in rows(projection, "runs")
        .iter()
        .filter(|r| r["completedAt"].is_null())
    {
        // Do not replace Stop, release a live steer, or target a stale route.
        if !queued(run)
            || (!run["threadId"].is_null() && run["threadId"] != thread)
            || s(run, "id").is_empty()
            || !(run["status"] == "queued" || run["status"] == "preparing")
        {
            return false;
        }
        held |= run["status"] == "queued" && run["queueHeld"] == true;
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> Value {
        json!({"thread":{"id":"a"},"runs":[
          {"id":"one","status":"completed","queueHeld":true,"completedAt":"then"},
          {"id":"two","threadId":"a","status":"queued","queueHeld":true,"completedAt":null},
          {"id":"three","threadId":"a","status":"queued","queueHeld":false}
        ]})
    }

    #[test]
    fn requires_a_live_explicitly_held_queued_run() {
        let mut p = example();
        assert!(available(&p, "a"));
        assert!(!queued(&p["runs"][0]));
        for flag in [json!(false), json!(null), json!("true")] {
            p["runs"][1]["queueHeld"] = flag;
            assert!(!available(&p, "a"));
        }
        let mut p = example();
        p["runs"][1]["status"] = json!("preparing");
        assert!(queued(&p["runs"][1]));
        assert!(!available(&p, "a"));
        p["runs"][1]["status"] = json!("queued");
        p["runs"][1]["completedAt"] = json!("now");
        assert!(!available(&p, "a"));
    }

    #[test]
    fn no_bulk_release_for_other_threads_archived_pending_or_active_turns() {
        let mut p = example();
        assert!(!available(&p, "b"));
        assert!(!available(&p, ""));
        p["thread"]["archivedAt"] = json!("now");
        assert!(!available(&p, "a"));
        p["thread"]["archivedAt"] = Value::Null;
        p["thread"]["deletedAt"] = json!("now");
        assert!(!available(&p, "a"));
        p["thread"]["deletedAt"] = Value::Null;
        p["runtimeRequests"] = json!([{"status":"pending"}]);
        assert!(!available(&p, "a"));
        p["runtimeRequests"] = json!([{"status":"answered"}]);
        assert!(available(&p, "a"));
        p["runs"][2]["threadId"] = json!("b");
        assert!(!available(&p, "a"));
        p["runs"][2]["threadId"] = json!("a");
        for status in ["preparing", "running", "waiting", "unknown"] {
            p["runs"][2]["status"] = json!(status);
            assert!(!available(&p, "a"));
        }
    }
}
