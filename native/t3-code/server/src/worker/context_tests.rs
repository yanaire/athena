//! End-to-end storage and request construction, without any provider or peer.
use super::*;
use crate::{Options, Workspace, auth, server};
use std::path::Path;

const TEXT: &str =
    "See [작업](t3-context://v1/thread/th_1) on [랩](t3-context://v1/environment/env-1).";
const INPUT: &str = r#"{
  "version":1,
  "records":[
    {"version":1,"kind":"thread","contextId":" th_1 ","label":"작업","title":"표시 제목",
     "threadId":" demo:thread ","environmentId":" demo:env ","body":"discard-extra"},
    {"version":1,"kind":"environment","contextId":"env-1","label":"랩","environmentId":" demo:env ",
     "extra":"discard-extra","title":"discard-extra"},
    {"version":1,"kind":"environment","contextId":"invalid","label":"missing environmentId"},
    {"version":1,"kind":"skill","contextId":"skill_1","label":"review","name":"review"}
  ]
}"#;
const EXPECTED: &str = r#"{
  "version":1,
  "records":[
    {"version":1,"kind":"thread","contextId":"th_1","label":"작업","title":"표시 제목",
     "threadId":"demo:thread","environmentId":"demo:env"},
    {"version":1,"kind":"environment","contextId":"env-1","label":"랩","environmentId":"demo:env"},
    {"version":1,"kind":"skill","contextId":"skill_1","label":"review","name":"review"}
  ]
}"#;

fn open(root: &Path) -> Result<Workspace> {
    let project = root.join("project");
    std::fs::create_dir_all(&project)?;
    Ok(Workspace(server::open_control(
        Options::new(project, root.join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?))
}

fn dispatch(thread: &str, text: &str, mode: &str) -> Value {
    json!({"type":"message.dispatch","threadId":thread,"commandId":id(),"messageId":id(),
        "createdBy":"user","creationSource":"web","text":text,"attachments":[],"dispatchMode":{"type":mode}})
}

#[tokio::test]
async fn identity_records_round_trip_locally_without_resolving_references() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let mut request = dispatch(&thread, TEXT, "start_immediately");
    request["context"] = serde_json::from_str(INPUT)?;
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let reply = ui
        .call("orchestration.dispatchCommand", request.clone())
        .await?;
    assert_eq!(
        ui.call("orchestration.dispatchCommand", request).await?,
        reply
    );
    ui.call(
        "orchestration.dispatchCommand",
        dispatch(&thread, "Later", "queue_after_active"),
    )
    .await?;
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, || open(root.path())).await?;
    let p = ui
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":thread}),
        )
        .await?;
    assert_eq!(p["messages"].as_array().unwrap().len(), 2);
    for row in [
        &p["messages"][0],
        &p["turnItems"][0],
        &p["visibleTurnItems"][0]["item"],
    ] {
        assert_eq!(row["text"], TEXT);
        assert_eq!(row["context"], expected);
    }
    assert!(p["messages"][1].get("context").is_none());
    let window = ui.0.database.window(&thread, 1, usize::MAX)?;
    let history =
        ui.0.database
            .history_page(&thread, required(&window, "historyCursor")?)?;
    assert_eq!(history["messages"][0]["context"], expected);
    assert_eq!(history["items"][0]["item"]["context"], expected);
    let turn =
        ui.0.claim(&thread, required(&p["runs"][0], "id")?)?
            .context("claim")?;
    let prompt = turn.prompt()?;
    assert!(prompt.starts_with(TEXT));
    assert!(prompt.ends_with(&expected["records"].to_string()));
    assert!(!prompt.contains("discard-extra"));
    Ok(())
}

#[tokio::test]
async fn queued_identity_edits_reject_duplicates_without_changing_either_copy() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let send = |value| ui.call("orchestration.dispatchCommand", value);
    send(dispatch(&thread, "First", "start_immediately")).await?;
    send(dispatch(&thread, "Queued", "queue_after_active")).await?;
    let initial = ui.0.database.detail(&thread)?;
    let run = &initial["projection"]["runs"][1]["id"];
    let edit = || json!({"type":"queued-run.edit","threadId":thread,"commandId":id(),"runId":run,"text":TEXT});
    let mut bad = edit();
    bad["context"] = serde_json::from_str(INPUT)?;
    bad["context"]["records"][1]["contextId"] = json!("th_1");
    assert!(send(bad).await.is_err());
    assert_eq!(ui.0.database.detail(&thread)?, initial);
    let mut good = edit();
    good["context"] = serde_json::from_str(INPUT)?;
    send(good).await?;
    // Older clients can change just the text without discarding records.
    let mut text_only = edit();
    text_only["text"] = json!("Updated");
    send(text_only).await?;
    let result = ui.0.database.detail(&thread)?;
    let p = &result["projection"];
    let expected: Value = serde_json::from_str(EXPECTED)?;
    for row in [
        &p["messages"][1],
        &p["turnItems"][1],
        &p["visibleTurnItems"][1]["item"],
    ] {
        assert_eq!(row["text"], "Updated");
        assert_eq!(row["context"], expected);
    }
    let mut replace = edit();
    replace["context"] = json!({"version":1,"records":[]});
    send(replace).await?;
    assert_eq!(
        ui.0.database.detail(&thread)?["projection"]["messages"][1]["context"]["records"],
        json!([])
    );
    Ok(())
}

#[tokio::test]
async fn launch_decodes_the_same_identity_chips_before_committing_the_first_message() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = id();
    let mut request = json!({"threadId":thread,"commandId":id(),"projectId":ui.initial()["bootstrapProjectId"],
        "title":"Context fixture","creationSource":"web","modelSelection":{"instanceId":"codex","model":"fixture"},
        "runtimeMode":"approval-required","interactionMode":"default","workspaceStrategy":{"type":"root"},
        "initialMessage":{"messageId":id(),"text":TEXT,"attachments":[]}});
    request["initialMessage"]["context"] = serde_json::from_str(INPUT)?;
    let mut duplicate = request.clone();
    duplicate["initialMessage"]["context"]["records"][1]["contextId"] = json!("th_1");
    assert!(
        ui.call("orchestration.launchThread", duplicate)
            .await
            .is_err()
    );
    assert!(ui.0.database.detail(&thread).is_err());
    let result = ui.call("orchestration.launchThread", request).await?;
    let message = &result["projection"]["messages"][0];
    assert_eq!(message["text"], TEXT);
    assert_eq!(message["context"], serde_json::from_str::<Value>(EXPECTED)?);
    Ok(())
}
