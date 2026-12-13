use super::*;

fn sample() -> (Value, Value) {
    let mut row = json!({
        "id":"t","providerInstanceId":"p","modelSelection":{"instanceId":"p","model":"m"},
        "runtimeMode":"approval-required","activeProviderThreadId":"session","updatedAt":"now"
    });
    let detail = json!({"thread":row,"runs":[
        {"id":"r","status":"preparing","queueHeld":true,"threadId":"t","providerInstanceId":"p","completedAt":null},
        {"id":"q","status":"queued","queueHeld":true,"threadId":"t","providerInstanceId":"p","completedAt":null}
    ]});
    row["activeRunId"] = json!("r");
    row["latestRunId"] = json!("r");
    row["status"] = json!("preparing");
    row["activityRunStatus"] = json!("preparing");
    (row, detail)
}

#[test]
fn held_preparation_and_active_work_but_not_queue_or_child_alone() {
    let (mut row, mut detail) = sample();
    for status in [
        "preparing",
        "starting",
        "running",
        "waiting",
        "queued",
        "completed",
        "other",
    ] {
        row["activityRunStatus"] = json!(status);
        row["status"] = json!(status);
        detail["runs"][0]["status"] = json!(status);
        assert_eq!(
            consistent(&row, &detail, "r"),
            matches!(status, "preparing" | "starting" | "running" | "waiting")
        );
    }
    detail["runs"][0]["status"] = json!("queued");
    detail["subagents"] = json!([{"id":"child","completedAt":null}]);
    row["activeRunId"] = Value::Null;
    assert!(!consistent(&row, &detail, "r"));
}

#[test]
fn command_rejects_ambiguous_or_replaced_run() {
    for change in 0..12 {
        let (mut row, mut detail) = sample();
        assert!(consistent(&row, &detail, "r"));
        match change {
            0 => row["activeRunId"] = json!("new"),
            1 => row["activityRunStatus"] = json!("running"),
            2 => detail["runs"][1]["status"] = json!("waiting"),
            3 => detail["runs"][1]["id"] = json!("r"),
            4 => detail["runs"][0]["completedAt"] = json!("done"),
            5 => detail["runs"][0]["threadId"] = json!("other"),
            6 => detail["runs"][0]["providerInstanceId"] = json!("other"),
            7 => detail["thread"]["activeProviderThreadId"] = json!("replacement"),
            8 => row["latestRunId"] = json!("other"),
            9 => detail["thread"]["guestShare"] = json!({}),
            10 => detail["thread"]["handoff"] = json!({"state":"pending"}),
            _ => row["updatedAt"] = json!("late"),
        }
        assert!(!consistent(&row, &detail, "r"), "{change}");
    }
}
