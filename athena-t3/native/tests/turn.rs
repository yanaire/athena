use anyhow::Result;
use athena_t3_native::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[derive(Clone)]
struct Window(Arc<Mutex<ThreadState>>);
impl ThreadLookup for Window {
    fn lookup<'a>(&'a self, _: &'a str) -> Projection<'a> {
        let current = self.0.lock().unwrap().clone();
        Box::pin(async move { Ok(current) })
    }
}
fn tool(action: Action, input: Value) -> ToolCall {
    ToolCall { action, input }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_is_bound_to_the_turn_and_immutable_input() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    std::fs::create_dir_all(tmp.path().join("userdata"))?;
    let window = Window(Arc::new(Mutex::new(ThreadState {
        id: "one".into(),
        normal_mode: true,
        active_runs: vec!["turn".into()],
        ..Default::default()
    })));
    let session = ThreadResearch::bind(window.clone(), tmp.path(), "one").await?;
    let rc = || tool(Action::Rc, json!({"targetHz":1000}));
    assert!(session.dispatch("other", rc()).await.is_err());
    let ToolResponse::AwaitingUser(request) = session.dispatch("turn", rc()).await? else {
        panic!()
    };
    assert_eq!(request.thread(), "one");
    window.0.lock().unwrap().active_runs.clear();
    assert!(request.approve().await.is_err());
    assert!(session.outputs().await?.outputs.is_empty());
    window.0.lock().unwrap().active_runs.push("new".into());
    let ToolResponse::AwaitingUser(denied) = session.dispatch("new", rc()).await? else {
        panic!()
    };
    let context = egui::Context::default();
    let rendered = context.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| assert_eq!(approval_panel(ui, &denied), None));
    });
    assert!(!rendered.shapes.is_empty());
    denied.decline();
    assert!(session.outputs().await?.outputs.is_empty());
    let ToolResponse::AwaitingUser(stale) = session.dispatch("new", rc()).await? else {
        panic!()
    };
    session
        .dispatch(
            "new",
            tool(Action::Begin, json!({"goal":"Design a filter."})),
        )
        .await?;
    assert!(stale.approve().await.is_err());
    let ToolResponse::AwaitingUser(approved) = session.dispatch("new", rc()).await? else {
        panic!()
    };
    assert_eq!(approved.approve().await?["measurements"]["verified"], true);
    assert!(!session.outputs().await?.outputs.is_empty());
    window.0.lock().unwrap().archived = true;
    assert!(session.dispatch("new", rc()).await.is_err());
    assert!(!session.outputs().await?.outputs.is_empty());
    window.0.lock().unwrap().deleted = true;
    assert!(session.outputs().await.is_err());
    Ok(())
}
