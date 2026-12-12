//! PTY output belongs to (thread, terminal), not to a mounted viewer.
//! Mirrors v0.1.15 Manager.test.ts "resumed attaches leave exited ... stopped".
use super::*;
use crate::{Options, Workspace, auth, rpc, server};
use time::{Duration, OffsetDateTime};

fn fixture(permission: &str) -> Result<auth::Session> {
    let issued = OffsetDateTime::now_utc();
    Ok(serde_json::from_value(json!({
        "id":id(), "method":"browser-session-cookie", "subject":"fixture",
        "permissions":[permission], "issued":issued, "expires":issued+Duration::hours(1), "client":{}
    }))?)
}

async fn attach(host: &Shared, input: &Value) -> Result<Value> {
    // Dropping the stream after its first chunk simulates hiding the panel.
    let event = rpc::first_test_chunk(
        host.clone(),
        &fixture("terminal:operate")?,
        "terminal.attach",
        input.clone(),
    )
    .await?;
    assert_eq!(event["type"], "snapshot");
    Ok(event["snapshot"].clone())
}

async fn wait_for(host: &Shared, input: &Value, until: impl Fn(&Value) -> bool) -> Result<Value> {
    let mut changed = host.terminals.output.subscribe();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            changed.borrow_and_update();
            let snap = host.observe_terminal(input)?;
            if until(&snap) {
                return Ok(snap);
            }
            changed.changed().await?;
        }
    })
    .await?
}

#[tokio::test]
async fn resuming_a_hidden_terminal_preserves_its_exit_and_output() -> Result<()> {
    // Never inherit a developer's login shell, dotfiles or credentials. Keep
    // this override local to a child, as other tests open workspaces in parallel.
    const CHILD: &str = "T3_TEST_TERMINAL_RESUME";
    if env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir()?;
        let output = std::process::Command::new(env::current_exe()?)
            .args([
                "--exact",
                "terminal::resume_tests::resuming_a_hidden_terminal_preserves_its_exit_and_output",
                "--nocapture",
            ])
            .current_dir(home.path())
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("SHELL", "/bin/sh")
            .env("PATH", "/usr/bin:/bin")
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }
    assert_eq!(env::var("SHELL")?, "/bin/sh");
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let ui = Workspace(server::open_control(
        Options::new(project.clone(), root.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?);
    let host = &ui.0;
    let thread = ui.initial()["bootstrapThreadId"].clone();
    let launch =
        json!({"threadId":thread,"terminalId":"term-1","cwd":project,"restartIfNotRunning":true});
    let mut other = launch.clone();
    other["threadId"] = json!("thread-b");
    let opened = attach(host, &launch).await?;
    let second = attach(host, &other).await?;
    assert_ne!(opened["pid"], second["pid"]);

    let mut resume = launch.clone();
    resume["resume"] = json!(true);
    resume["afterSequence"] = opened["sequence"].clone();
    resume["sessionGeneration"] = opened["sessionGeneration"].clone();
    assert_eq!(attach(host, &resume).await?["pid"], opened["pid"]);

    // Neither the literal marker nor the exit status can come from input echo.
    let write = json!({"threadId":thread,"terminalId":"term-1","expectedPid":opened["pid"],
        "data":"printf 'hidden:%d\\n' 47; exit 7\r"});
    ui.call("terminal.write", write.clone()).await?;
    let stopped = wait_for(host, &launch, |s| s["status"] == "exited").await?;
    assert_eq!(stopped["exitCode"], 7);
    let contains_output = |snap: &Value| {
        snap["history"]
            .as_str()
            .is_some_and(|h| h.contains("hidden:47"))
    };
    assert!(contains_output(&stopped));
    let readonly = fixture("terminal:read")?;
    let denied = rpc::first_test_chunk(host.clone(), &readonly, "terminal.attach", resume.clone())
        .await
        .unwrap_err();
    assert!(denied.to_string().contains("terminal:operate"));
    let observed =
        rpc::first_test_chunk(host.clone(), &readonly, "terminal.observe", launch.clone()).await?;
    assert_eq!(observed["snapshot"], stopped);

    let resumed = attach(host, &resume).await?;
    assert_eq!(resumed["status"], "exited");
    assert_eq!(resumed["exitCode"], 7);
    assert_eq!(resumed["sessionGeneration"], opened["sessionGeneration"]);
    assert!(contains_output(&resumed));
    assert!(ui.call("terminal.write", write).await.is_err());

    // An old viewer cannot affect a different thread using the same terminal ID.
    let still_running = attach(host, &other).await?;
    assert_eq!(still_running["pid"], second["pid"]);
    assert!(!contains_output(&still_running));

    // A fresh, explicit launch still creates a clean shell.
    let fresh = attach(host, &launch).await?;
    assert_eq!(fresh["status"], "running");
    assert_ne!(fresh["sessionGeneration"], opened["sessionGeneration"]);
    assert!(!contains_output(&fresh));
    for target in [launch, other] {
        ui.call("terminal.close", target).await?;
    }
    Ok(())
}
