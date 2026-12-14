use super::*;
use serde_json::json;

fn sample() -> Value {
    let name = "new";
    let row = json!({"createdBy":"user","creationSource":"web","id":name,"projectId":"p","title":"New thread",
        "interactionMode":"default","lineage":{"rootThreadId":name},"providerInstanceId":"codex",
        "modelSelection":{"instanceId":"codex","model":"selected"},"runtimeMode":"approval-required",
        "pullRequests":[],"createdAt":"now","updatedAt":"now"});
    json!({"threadId":name,"sequence":12,"projection":{"thread":row,"runs":[],"attempts":[],"nodes":[],
        "subagents":[],"providerSessions":[],"providerThreads":[],"providerTurns":[],"runtimeRequests":[],
        "messages":[],"plans":[],"turnItems":[],"checkpointScopes":[],"checkpoints":[],"contextHandoffs":[],
        "contextTransfers":[],"visibleTurnItems":[]}})
}

#[test]
fn an_empty_title_never_grants_a_receipt() {
    let v = sample();
    let owner = Some(Id::new("original"));
    let (key, seq) = receipt(owner, 1, &v).unwrap();
    assert_eq!(seq, 12);
    assert_eq!(receipt(None, 1, &v), None);
    assert_ne!(receipt(owner, 2, &v).unwrap().0, key);
    assert_ne!(receipt(Some(Id::new("other")), 1, &v).unwrap().0, key);
    let mut visited = v.clone();
    visited["projection"]["thread"]["lastVisitedAt"] = json!("later");
    assert_eq!(receipt(owner, 1, &visited), Some((key, seq)));
    for field in ["sequence", "threadId"] {
        let mut old = v.clone();
        old[field] = Value::Null;
        assert_eq!(receipt(owner, 1, &old), None);
    }
    for field in [
        "title",
        "runtimeMode",
        "modelSelection",
        "createdAt",
        "updatedAt",
        "providerInstanceId",
        "lineage",
        "createdBy",
        "creationSource",
        "worktreePath",
        "branch",
        "guestShare",
        "handoff",
        "delegatedFrom",
        "pinnedAt",
        "latestRunId",
        "activeRunId",
        "latestVisibleMessage",
        "toolOverrides",
        "snoozedUntil",
        "settledAt",
        "forkedFrom",
        "activeProviderThreadId",
        "pendingRuntimeRequest",
        "pendingBackgroundTasks",
    ] {
        let mut other = v.clone();
        other["projection"]["thread"][field] = json!("changed");
        assert_ne!(receipt(owner, 1, &other), Some((key, seq)), "{field}");
    }
}

#[test]
fn active_and_incomplete_projection_lists_never_count_as_blank() {
    let v = sample();
    for (field, array) in v["projection"].as_object().unwrap() {
        if !array.is_array() {
            continue;
        }
        for content in [Value::Null, json!([{}]), json!({})] {
            let mut other = v.clone();
            other["projection"][field] = content;
            assert!(!vacant(&other["projection"]), "{field}");
        }
    }
}
