//! Project a shell snapshot onto the small set of states used for desktop
//! attention, browser badges and opt-in T3 Connect notifications.
use serde_json::Value;
use std::collections::HashMap;
fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    Approval,
    Input,
    Completed,
    Failed,
}
impl Phase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Approval => "waiting_for_approval",
            Self::Input => "waiting_for_input",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
    pub fn headline(self) -> &'static str {
        match self {
            Self::Starting => "Starting agent",
            Self::Running => "Agent is working",
            Self::Approval => "Approval needed",
            Self::Input => "Waiting for input",
            Self::Completed => "Agent finished",
            Self::Failed => "Agent failed",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "시작 중",
            Self::Running => "작업 중",
            Self::Approval => "승인 필요",
            Self::Input => "입력 필요",
            Self::Completed => "완료",
            Self::Failed => "실패",
        }
    }
    pub fn finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
    pub fn waiting(self) -> bool {
        matches!(self, Self::Approval | Self::Input)
    }
}

pub fn listed(thread: &Value) -> bool {
    let tree = &thread["lineage"];
    tree["relationshipToParent"] != "subagent"
        && tree["sideChat"] != true
        && tree["workflowStep"] != true
        && thread["archivedAt"].is_null()
        && thread["deletedAt"].is_null()
}

// Find the nearest listed ancestor. Its newest unanswered child card
// supersedes the parent's status, even when the parent has finished.
pub fn child_waits<'a>(threads: impl Iterator<Item = &'a Value>) -> HashMap<&'a str, &'a Value> {
    let by_id = threads.map(|t| (s(t, "id"), t)).collect::<HashMap<_, _>>();
    let mut waits: HashMap<&str, &Value> = HashMap::new();
    for child in by_id.values().copied() {
        let req = &child["pendingRuntimeRequest"];
        if req.is_null()
            || req["kind"] == "auth_refresh"
            || req["kind"] == "user_input" && req["userOnly"] != true
            || child["lineage"]["relationshipToParent"] != "subagent"
            || child["creationSource"] == "provider"
            || child["activityRunStatus"].is_null()
            || !child["archivedAt"].is_null()
            || !child["deletedAt"].is_null()
        {
            continue;
        }
        let mut t = child;
        for _ in 0..32 {
            let id = s(&t["lineage"], "parentThreadId");
            let Some(&parent) = by_id.get(id) else { break };
            if listed(parent) {
                if waits
                    .get(id)
                    .is_none_or(|prev| s(prev, "updatedAt") < s(child, "updatedAt"))
                {
                    waits.insert(id, child);
                }
                break;
            }
            if parent["lineage"]["relationshipToParent"] != "subagent" {
                break;
            }
            t = parent;
        }
    }
    waits
}

pub fn holding(thread: &Value) -> bool {
    thread["pendingBackgroundTasks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|task| {
            task["awaited"] == true || matches!(s(task, "kind"), "subagent" | "background_task")
        })
}

pub fn phase(thread: &Value, child: Option<&Value>) -> Option<Phase> {
    if !listed(thread) {
        return None;
    }
    let request = &thread["pendingRuntimeRequest"];
    match s(request, "kind") {
        "user_input" => return Some(Phase::Input),
        "" | "auth_refresh" => {}
        _ => return Some(Phase::Approval),
    }
    if let Some(card) = child {
        return Some(if card["pendingRuntimeRequest"]["kind"] == "user_input" {
            Phase::Input
        } else {
            Phase::Approval
        });
    }
    let status = thread["activityRunStatus"]
        .as_str()
        .unwrap_or_else(|| s(thread, "status"));
    match status {
        "preparing" | "starting" => Some(Phase::Starting),
        "running" | "waiting" => Some(Phase::Running),
        "completed" if holding(thread) => Some(Phase::Running),
        "completed" | "failed" if thread["settledOverride"] == "settled" => None,
        "completed"
            if thread["latestRunBackgroundWake"] == true
                && thread["pendingBackgroundTasks"]
                    .as_array()
                    .is_some_and(|tasks| {
                        tasks.iter().any(|t| {
                            t["kind"] == "monitor"
                                && !s(t, "taskId").starts_with("pull-request-watch:")
                        })
                    }) =>
        {
            Some(Phase::Running)
        }
        "completed" | "failed" if !thread["delegatedFrom"].is_null() => None,
        "completed" if thread["latestRunStopRequested"] != true => Some(Phase::Completed),
        "failed" => Some(Phase::Failed),
        _ => None,
    }
}

pub fn time(v: &Value, key: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s(v, key))
        .ok()
        .map(|t| t.timestamp_millis())
}
pub fn unread(row: &Value) -> bool {
    time(row, "latestRunCompletedAt")
        .is_some_and(|at| time(row, "lastVisitedAt").is_none_or(|last| last < at))
}

pub fn snoozed(row: &Value, now: i64) -> bool {
    if time(row, "snoozedUntil").is_none_or(|until| until <= now)
        || row["pendingGuestMessageCount"].as_u64().unwrap_or(0) > 0
    {
        return false;
    }
    let since = time(row, "snoozedAt");
    let request = &row["pendingRuntimeRequest"];
    if !request.is_null()
        && (request["kind"] != "user_input"
            || since.is_none()
            || time(request, "createdAt") > since)
    {
        return false;
    }
    row["status"] != "failed" || since.is_some() && time(row, "latestRunCompletedAt") <= since
}
pub fn settled(row: &Value) -> bool {
    row["settledOverride"] == "settled"
        && row["activityRunStatus"].is_null()
        && row["pendingRuntimeRequest"].is_null()
        && row["pendingGuestMessageCount"].as_u64().unwrap_or_default() == 0
        && !holding(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn child_questions_and_private_cards_are_distinct() {
        let parent = json!({"id":"p","status":"completed","settledOverride":"settled"});
        let mut child = json!({"id":"c","activityRunStatus":"waiting","lineage":{"relationshipToParent":"subagent","parentThreadId":"p"},
            "pendingRuntimeRequest":{"kind":"user_input","id":"k"}});
        assert!(child_waits([&parent, &child].into_iter()).is_empty());
        child["pendingRuntimeRequest"]["userOnly"] = json!(true);
        let waits = child_waits([&parent, &child].into_iter());
        assert_eq!(phase(&parent, waits.get("p").copied()), Some(Phase::Input));
        assert_eq!(phase(&child, None), None);
        child["creationSource"] = json!("provider");
        assert!(child_waits([&parent, &child].into_iter()).is_empty());
    }
    #[test]
    fn completion_respects_background_work_and_settlement() {
        let mut row = json!({"status":"completed","pendingBackgroundTasks":[{"kind":"command"}]});
        assert_eq!(phase(&row, None), Some(Phase::Completed));
        row["settledOverride"] = json!("settled");
        assert_eq!(phase(&row, None), None);
        row["pendingBackgroundTasks"][0]["awaited"] = json!(true);
        assert_eq!(phase(&row, None), Some(Phase::Running));
        row["pendingRuntimeRequest"] = json!({"kind":"command"});
        assert_eq!(phase(&row, None), Some(Phase::Approval));
        row["archivedAt"] = json!("now");
        assert_eq!(phase(&row, None), None);
    }
}
