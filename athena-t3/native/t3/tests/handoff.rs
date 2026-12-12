use anyhow::{Result, ensure};
use athena_panel::host::{ResearchSession, Response};
use athena_t3_native::{Action, ToolCall, results_panel};
use serde_json::{Value, json};
use t3_server::{NativeHost, Options};

fn call(action: Action, input: Value) -> ToolCall {
    ToolCall { action, input }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_protocol_and_native_session_share_research_but_do_not_share_turns() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().canonicalize()?;
    let state = project.join("native");
    let home = project.join("athena");
    let opts = Options::new(project, state);
    let host = NativeHost::start(opts.clone()).await?;
    let ws = host.workspace();
    let thread = ws.initial()["bootstrapThreadId"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::create_dir_all(home.join("userdata"))?;
    let request = |action: &str, input: Value| {
        athena_panel::chat_tool(
            home.join("userdata").display().to_string(),
            json!({"thread":thread,"action":action,"input":input}).to_string(),
            String::new(),
        )
    };
    assert_eq!(
        request("begin", json!({"goal":"저역 통과 필터를 설계해 줘"})).await["status"],
        "running"
    );
    assert_eq!(request("pause", json!({})).await["status"], "paused");
    let view = athena_native_host::bind(ws.clone(), &home, &thread).await?;
    assert!(
        athena_native_host::bind(ws.clone(), &home, "another-thread")
            .await
            .is_err()
    );
    assert_eq!(view.outputs().await?.study.unwrap().status, "paused");
    assert!(
        view.dispatch("ended", call(Action::Resume, json!({})))
            .await
            .is_err()
    );

    let session = ResearchSession::from_t3_home(&home, &thread)?;
    assert!(matches!(
        session.request(call(Action::Resume, json!({}))).await?,
        Response::Result(_)
    ));
    let rc = || call(Action::Rc, json!({"targetHz":1000.0}));
    let Response::Approval(cancelled) = session.request(rc()).await? else {
        panic!("missing prompt")
    };
    drop(cancelled);
    assert!(view.outputs().await?.outputs.is_empty());
    let Response::Approval(accepted) = session.request(rc()).await? else {
        panic!("missing prompt")
    };
    assert_eq!(accepted.thread(), thread);
    assert_eq!(accepted.accept().await?["measurements"]["verified"], true);
    let index = view.outputs().await?;
    let first = index.outputs.first().unwrap();
    let bytes = view.open(first).await?.bytes;
    assert!(!bytes.is_empty());
    let mut wrong = first.clone();
    wrong.sha256.clear();
    assert!(view.open(&wrong).await.is_err());
    let ctx = egui::Context::default();
    let rendered = ctx.run(Default::default(), |cx| {
        egui::CentralPanel::default().show(cx, |ui| assert!(results_panel(ui, &index).is_none()));
    });
    ensure!(!rendered.shapes.is_empty());
    drop(view);
    drop(ws);
    host.stop().await?;
    let restarted = NativeHost::start(opts).await?;
    let view = athena_native_host::bind(restarted.workspace(), &home, &thread).await?;
    assert_eq!(view.outputs().await?, index);
    assert_eq!(view.open(first).await?.bytes, bytes);
    assert_eq!(request("status", json!({})).await["experiments"], 1);
    drop(view);
    restarted.stop().await?;
    Ok(())
}
