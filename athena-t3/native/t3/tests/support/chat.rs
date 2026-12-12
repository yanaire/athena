//! Protocol helpers shared by the empty-profile and post-import turn tests.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use t3_server::Workspace;

pub async fn send(ui: &Workspace, thread: &str, mut data: Value) -> Result<()> {
    data["threadId"] = json!(thread);
    data["commandId"] = json!(uuid::Uuid::new_v4().to_string());
    ui.call("orchestration.dispatchCommand", data).await?;
    Ok(())
}
pub async fn until(ui: &Workspace, thread: &str, ordinal: usize, status: &str) -> Result<Value> {
    let mut revisions = ui.revisions();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            revisions.borrow_and_update();
            let p = ui
                .call(
                    "orchestration.getThreadProjection",
                    json!({"threadId":thread}),
                )
                .await?;
            let run = &p["runs"][ordinal];
            if run["status"] == status {
                return Ok(p);
            }
            ensure!(
                !matches!(
                    run["status"].as_str(),
                    Some("failed" | "cancelled" | "completed")
                ),
                "Unexpected state {} at {ordinal}. Items {}",
                run["status"],
                p["turnItems"]
                    .as_array()
                    .and_then(|arr| arr.last())
                    .unwrap_or(&Value::Null)
            );
            revisions.changed().await?;
        }
    })
    .await?
}

pub async fn offline(ui: &Workspace, path: &std::path::Path) -> Result<()> {
    ensure!(path.is_file(), "Missing offline provider");
    ui.call(
        "server.updateSettings",
        json!({"patch":{},"providerInstanceMutation":{
            "operation":"create","instanceId":"local-fixture","instance":{"driver":"codex",
                "environment":[],"config":{"binaryPath":path,"customModels":["test-model"]}}
        }}),
    )
    .await?;
    Ok(())
}
