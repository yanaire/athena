use super::*;
use serde_json::json;

const TEXT: &str = "  첫 답변 **A**\n ";
const AT: &str = "2026-03-18T03:12:00Z";

// Projection::assistant: only messages has attachments, and the turn item
// has no attemptId. Its providerTurnId is null even after a normal finish.
fn sample(texts: &[&str]) -> Value {
    let mut detail = json!({
        "thread":{"id":"t","projectId":"p","providerInstanceId":"alt","activeProviderThreadId":"pt",
            "modelSelection":{"instanceId":"alt","model":"m"}},
        "runs":[{"id":"r","threadId":"t","rootNodeId":"n","activeAttemptId":"a",
            "providerThreadId":"pt","providerInstanceId":"alt","status":"completed","completedAt":AT,
            "modelSelection":{"instanceId":"alt","model":"m"}}],
        "nodes":[{"id":"n","rootNodeId":"n","runId":"r","threadId":"t","kind":"root_turn",
            "providerThreadId":"pt","providerTurnId":"v","status":"completed","completedAt":AT}],
        "attempts":[{"id":"a","runId":"r","attemptOrdinal":1,"rootNodeId":"n","reason":"initial",
            "providerInstanceId":"alt","providerThreadId":"pt","providerTurnId":"v","status":"completed","completedAt":AT}],
        "providerSessions":[{"id":"a","driver":"codex","status":"stopped","providerInstanceId":"alt"}],
        "messages":[], "turnItems":[]
    });
    for (i, text) in texts.iter().enumerate() {
        let mid = format!("message-{i}");
        detail["messages"].as_array_mut().unwrap().push(json!({
            "id":mid,"role":"assistant","threadId":"t","runId":"r","nodeId":"n",
            "createdBy":"agent","creationSource":"provider","text":text,"streaming":false,
            "attachments":[],"updatedAt":AT
        }));
        detail["turnItems"].as_array_mut().unwrap().push(json!({
            "id":format!("turn-item:message:{mid}"),"ordinal":1_000_002+i,"messageId":mid,
            "type":"assistant_message","runId":"r","threadId":"t","nodeId":"n","status":"completed",
            "providerThreadId":"pt","providerTurnId":null,"completedAt":AT,"updatedAt":AT,
            "text":text,"streaming":false
        }));
    }
    detail
}

fn visible(d: &Value) -> Vec<usize> {
    targets(d, "env", "t", 1)
        .iter()
        .enumerate()
        .filter_map(|(i, id)| id.map(|_| i))
        .collect()
}

#[test]
fn only_the_real_final_body_before_a_proven_empty_suffix_regains_copy() {
    for suffix in ["", " \n", "\t\r\n"] {
        let v = sample(&[TEXT, suffix]);
        assert_eq!(visible(&v), [0]);
        assert_eq!(visible(&sample(&["earlier", TEXT, suffix, ""])), [1]);
        assert!(visible(&sample(&["", suffix])).is_empty());
        assert_eq!(visible(&sample(&[TEXT, suffix, "later"])), [2]);
    }
}

#[test]
fn incomplete_or_unrelated_sources_are_not_skipped() {
    let v = sample(&[TEXT, " "]);
    for (path, changed) in [
        ("/thread/providerInstanceId", json!("other")),
        ("/thread/activeProviderThreadId", json!("other")),
        ("/thread/modelSelection/instanceId", json!("other")),
        ("/runs/0/threadId", json!("other")),
        ("/runs/0/status", json!("interrupted")),
        ("/runs/0/activeAttemptId", json!("other")),
        ("/runs/0/completedAt", Value::Null),
        ("/nodes/0/providerTurnId", json!("other")),
        ("/nodes/0/status", json!("running")),
        ("/attempts/0/status", json!("failed")),
        ("/attempts/0/attemptOrdinal", json!(2)),
        ("/attempts/0/rootNodeId", json!("other")),
        ("/providerSessions/0/providerInstanceId", json!("other")),
        ("/providerSessions/0/status", json!("running")),
        ("/turnItems/1/threadId", json!("other")),
        ("/turnItems/0/providerThreadId", json!("other")),
        ("/turnItems/0/nodeId", json!("other")),
        ("/turnItems/0/status", json!("interrupted")),
        ("/turnItems/0/streaming", json!(true)),
        ("/turnItems/1/streaming", json!(true)),
        ("/turnItems/1/completedAt", Value::Null),
        ("/turnItems/1/text", Value::Null),
        ("/turnItems/1/ordinal", json!(1_000_005)),
        ("/turnItems/1/messageId", json!("message-0")),
        ("/messages/0/text", json!("other")),
        ("/messages/1/attachments", json!([{}])),
        ("/messages/0/attachments", Value::Null),
        ("/messages/1/role", json!("user")),
        ("/messages/0/streaming", json!(true)),
        ("/messages/1/runId", json!("other")),
    ] {
        let mut changed_detail = v.clone();
        *changed_detail.pointer_mut(path).unwrap() = changed;
        assert!(visible(&changed_detail).is_empty(), "{path}");
    }
    for (key, value) in [
        ("environmentId", json!("other")),
        ("projectId", json!("elsewhere")),
        ("sourceThreadId", json!("other")),
        ("context", json!({"guest":{}})),
        ("attemptId", json!("other")),
        ("attachments", json!([{}])),
        ("truncated", json!(true)),
        ("phase", json!("commentary")),
    ] {
        let mut d = v.clone();
        d["turnItems"][0][key] = value;
        assert!(visible(&d).is_empty(), "{key}");
    }
    let mut missing = v;
    missing["messages"].as_array_mut().unwrap().pop();
    assert!(visible(&missing).is_empty());
}

#[test]
fn another_attempt_or_duplicate_identity_is_not_recovered() {
    for field in [
        "runs",
        "attempts",
        "providerSessions",
        "nodes",
        "turnItems",
        "messages",
    ] {
        let mut d = sample(&[TEXT, ""]);
        let extra = d[field][0].clone();
        d[field].as_array_mut().unwrap().push(extra);
        // A repeated nonblank terminal item is already ineligible by row ID.
        if field == "turnItems" {
            d[field].as_array_mut().unwrap().swap(1, 2);
        }
        assert!(visible(&d).is_empty(), "{field}");
    }
    let mut d = sample(&[TEXT, ""]);
    d["attempts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"second","runId":"r"}));
    assert!(visible(&d).is_empty());
    let mut d = sample(&[TEXT, ""]);
    d["runs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"another","status":"running"}));
    assert!(visible(&d).is_empty());
}

#[test]
fn fallback_identity_includes_the_tail_and_visit_but_not_the_normal_copy_id() {
    let mut d = sample(&[TEXT, ""]);
    let target = targets(&d, "env", "t", 1)[0].unwrap();
    assert_ne!(Some(target), targets(&d, "env", "t", 2)[0]);
    assert_ne!(Some(target), targets(&d, "other", "t", 1)[0]);
    assert_ne!(Some(target), targets(&sample(&[TEXT]), "env", "t", 1)[0]);
    d["turnItems"][1]["updatedAt"] = json!("2026-03-18T03:13:00Z");
    assert_ne!(Some(target), targets(&d, "env", "t", 1)[0]);
    d["turnItems"][1]["delivery"] = json!("async");
    assert_eq!(
        targets(&d, "env", "t", 1)[0],
        targets(&sample(&[TEXT]), "env", "t", 1)[0]
    );
    let mut single = sample(&[TEXT]);
    single["runs"][0]["status"] = json!("interrupted");
    single["attempts"] = Value::Null;
    assert_eq!(visible(&single), [0]);
}

// Native dispatch creates a user item *before* the provider binds. The old
// session stays stopped; a resumed provider thread points at a second session.
fn direct_sample(body: &str) -> Value {
    let mut d = sample(&[body, " \n", ""]);
    d["runs"][0]["ordinal"] = json!(1);
    d["runs"][0]["userMessageId"] = json!("first");
    let at = "2026-03-18T03:13:00Z";
    for (field, row) in [
        (
            "runs",
            json!({"id":"next","ordinal":2,"threadId":"t","rootNodeId":"n2","activeAttemptId":"a2",
        "providerThreadId":"pt","providerInstanceId":"alt","userMessageId":"next-msg","requestedAt":at,
        "status":"running","startedAt":at,"completedAt":null,"queueHeld":false,"freshContext":false,
        "modelSelection":{"instanceId":"alt","model":"m"}}),
        ),
        (
            "nodes",
            json!({"id":"n2","rootNodeId":"n2","runId":"next","threadId":"t","kind":"root_turn",
        "providerThreadId":"pt","providerTurnId":"v2","status":"running","startedAt":at,"completedAt":null}),
        ),
        (
            "attempts",
            json!({"id":"a2","runId":"next","attemptOrdinal":1,"rootNodeId":"n2","reason":"initial",
        "providerInstanceId":"alt","providerThreadId":"pt","providerTurnId":"v2","status":"running","startedAt":at,"completedAt":null}),
        ),
        (
            "providerSessions",
            json!({"id":"a2","driver":"codex","providerInstanceId":"alt","status":"running"}),
        ),
        (
            "messages",
            json!({"id":"next-msg","role":"user","threadId":"t","runId":"next","nodeId":"n2",
        "createdBy":"user","creationSource":"web","text":"question","streaming":false,"attachments":[],
        "createdAt":at,"updatedAt":at}),
        ),
        (
            "turnItems",
            json!({"id":"turn-item:message:next-msg","messageId":"next-msg","ordinal":2_000_001,
        "type":"user_message","createdBy":"user","creationSource":"web","inputIntent":"turn_start",
        "freshContext":false,"attachments":[],"text":"question","threadId":"t","runId":"next","nodeId":"n2",
        "status":"completed","providerThreadId":null,"completedAt":at,"updatedAt":at}),
        ),
    ] {
        d[field].as_array_mut().unwrap().push(row);
    }
    d["providerThreads"] = json!([{"id":"pt","appThreadId":"t","providerInstanceId":"alt",
        "providerSessionId":"a2","driver":"codex","status":"active","lastRunOrdinal":2}]);
    d["providerTurns"] = json!([{"id":"v2","nodeId":"n2","providerThreadId":"pt",
        "runAttemptId":"a2","ordinal":2,"startedAt":at,"completedAt":null,"status":"running"}]);
    d
}

#[test]
fn confirmed_prior_body_keeps_the_idle_id_while_the_next_user_turn_streams() {
    let mut d = direct_sample(TEXT);
    let idle = targets(&sample(&[TEXT, " \n", ""]), "env", "t", 1)[0];
    assert!(idle.is_some());
    assert_eq!(targets(&d, "env", "t", 1), [idle, None, None, None]);
    d["turnItems"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"during","type":"assistant_message",
        "threadId":"t","runId":"next","nodeId":"n2","streaming":true,"text":"partial"}));
    assert_eq!(targets(&d, "env", "t", 1), [idle, None, None, None, None]);
    assert_ne!(targets(&d, "env", "t", 2)[0], idle);
    assert_ne!(targets(&d, "other", "t", 1)[0], idle);
    d["turnItems"][2]["updatedAt"] = json!("2026-03-18T03:12:03Z");
    assert_ne!(targets(&d, "env", "t", 1)[0], idle);
}

#[test]
fn only_an_unambiguous_local_direct_followup_can_keep_an_empty_tail_target() {
    let d = direct_sample(TEXT);
    for (path, value) in [
        ("/thread/activeProviderThreadId", json!("other")),
        ("/thread/guestShare", json!({})),
        ("/runs/0/status", json!("interrupted")),
        ("/runs/1/status", json!("waiting")),
        ("/runs/1/status", json!("starting")),
        ("/runs/1/ordinal", json!(3)),
        ("/runs/1/threadId", json!("other")),
        ("/runs/1/providerInstanceId", json!("alt2")),
        ("/runs/1/modelSelection/instanceId", json!("alt2")),
        ("/runs/1/userMessageId", json!("other")),
        ("/runs/1/queueHeld", json!(true)),
        ("/nodes/1/runtimeRequestId", json!("pending")),
        ("/attempts/1/reason", json!("retry")),
        ("/attempts/1/attemptOrdinal", json!(2)),
        ("/providerThreads/0/providerSessionId", json!("a")),
        ("/providerSessions/1/driver", json!("other")),
        ("/providerTurns/0/status", json!("interrupted")),
        ("/turnItems/3/type", json!("notification")),
        ("/turnItems/3/inputIntent", json!("steer")),
        ("/turnItems/3/inputIntent", json!("queued_turn")),
        ("/turnItems/3/inputIntent", Value::Null),
        ("/turnItems/3/context", json!({"guest":{}})),
        ("/turnItems/3/messageId", json!("wrong")),
        ("/turnItems/3/createdBy", json!("system")),
        ("/turnItems/3/creationSource", json!("mcp")),
        ("/turnItems/3/environmentId", json!("other")),
        ("/turnItems/3/nodeId", json!("n")),
        ("/turnItems/1/generation", json!(99)),
        ("/messages/0/generation", json!(99)),
        ("/messages/3/createdBy", json!("agent")),
        ("/messages/3/context", json!({"guest":{}})),
        ("/turnItems/3/watchEvent", json!(true)),
        ("/turnItems/3/role", json!("agent")),
        ("/turnItems/3/attachments", json!([{}])),
        ("/turnItems/3/ordinal", json!(2000002)),
        ("/messages/3/scheduledTaskId", json!("job")),
        ("/messages/3/text", json!("changed")),
        ("/messages/3/generation", json!(2)),
        ("/messages/3/runId", json!("r")),
        ("/messages/1/attachments", json!([{}])),
    ] {
        let mut other = d.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        other.pointer_mut(parent).unwrap()[key] = value;
        assert!(visible(&other).is_empty(), "{path}");
    }
    for field in [
        "nodes",
        "runs",
        "providerThreads",
        "providerTurns",
        "providerSessions",
        "attempts",
        "turnItems",
        "messages",
    ] {
        let mut other = d.clone();
        let list = other[field].as_array_mut().unwrap();
        list.push(list.last().unwrap().clone());
        assert!(visible(&other).is_empty(), "{field}");
    }
    for row in [
        json!({"id":"extra","type":"notification"}),
        json!({"id":"extra","runId":"next","type":"user_message","inputIntent":"steer"}),
    ] {
        let mut other = d.clone();
        other["turnItems"].as_array_mut().unwrap().push(row);
        assert!(visible(&other).is_empty());
    }
}
