//! Distinct host/CLI processes. The CLI must never seize a live profile.
use serde_json::{Value, json};
use std::path::Path;
use t3_server::{NativeHost, Options};
use tokio::process::Command;

async fn t3(profile: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_t3"))
        .arg("--base-dir")
        .arg(profile)
        .args(args)
        .arg("--json")
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test]
async fn separate_client_can_steer_an_active_profile() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("data");
    let project = NativeHost::default_project(&profile).unwrap();
    let host = NativeHost::start(Options::new(project.clone(), profile.clone()))
        .await
        .unwrap();
    let ui = host.workspace();
    ui.call(
        "server.updateSettings",
        json!({"patch":{"workflowsEnabled":true}}),
    )
    .await
    .unwrap();
    ui.call("workflows.saveDefinition",json!({"name":"test.ts",
        "source":"T3.workflow('say',{version:1,payload:Schema.String},Effect.fn(function* (v){return v}));"})).await.unwrap();
    let mut focus = ui.focus_requests();
    assert_eq!(t3(&profile, &["status"]).await["native"], true);
    t3(&profile, &["app", project.to_str().unwrap()]).await;
    assert_eq!(
        focus.borrow_and_update().as_deref(),
        ui.initial()["bootstrapThreadId"].as_str()
    );
    let added = dir.path().join("space project");
    std::fs::create_dir(&added).unwrap();
    let p = t3(
        &profile,
        &[
            "project",
            "add",
            added.to_str().unwrap(),
            "--title",
            "project",
        ],
    )
    .await;
    let key = p["projectId"].as_str().unwrap();
    let rename = t3(&profile, &["project", "rename", key, "renamed"]).await;
    assert_eq!(rename["title"], "renamed");
    assert_eq!(
        t3(&profile, &["thread", "list", "--project", key]).await,
        json!([])
    );
    t3(&profile, &["project", "remove", key]).await;
    assert_eq!(
        t3(&profile, &["project", "list"])
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let request = [
        "workflow",
        "start",
        "say",
        "--input",
        "\"hello\"",
        "--key",
        "once",
    ];
    let run = t3(&profile, &request).await;
    assert_eq!(run, t3(&profile, &request).await);
    let status = t3(
        &profile,
        &["workflow", "show", run["runId"].as_str().unwrap()],
    )
    .await;
    assert_eq!(status["run"]["result"], "hello");
    t3(&profile, &["workflow", "store", "set", "counter", "3"]).await;
    assert_eq!(
        t3(&profile, &["workflow", "store", "list"]).await["counter"],
        3
    );
    host.stop().await.unwrap();
    assert!(!profile.join("local-control.json").exists());
}
