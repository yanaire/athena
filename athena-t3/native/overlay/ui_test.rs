//! Headless frames through the actual T3 window, including selection with the
//! keyboard. No graphics server, real desktop profile or provider is used.
use super::*;
use egui::{FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use serde_json::json;
use t3_server::{NativeHost, Options};

fn frame(app: &mut App, ctx: &Context, events: Vec<egui::Event>) -> FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1140., 740.))),
        events,
        ..Default::default()
    };
    ctx.run(input, |ctx| {
        app.side_panel(ctx);
        if !app.commands.maximized {
            egui::CentralPanel::default().show(ctx, |ui| app.chat(ui));
        }
    })
}

fn locate(rendered: &FullOutput, expected: &str) -> Result<Pos2> {
    for part in &rendered.shapes {
        if let egui::Shape::Text(text) = &part.shape
            && text.galley.text().contains(expected)
        {
            let rect = text
                .galley
                .rect
                .translate(text.pos.to_vec2())
                .intersect(part.clip_rect);
            if rect.is_positive() {
                return Ok(pos2(rect.center().x, rect.center().y));
            }
        }
    }
    anyhow::bail!("Expected a visible {expected} control")
}

fn click(app: &mut App, ctx: &Context, pos: Pos2) -> FullOutput {
    let pointer = |pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        app,
        ctx,
        vec![egui::Event::PointerMoved(pos), pointer(true)],
    );
    frame(app, ctx, vec![pointer(false)])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn select_a_passage_from_the_project_shelf_into_a_preserved_draft() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("test");
    let project = NativeHost::default_project(&state)?;
    let host = NativeHost::start(Options::new(project, state)).await?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, host.workspace(), tokio::runtime::Handle::current());
    app.provider = "test".into();
    app.config = json!({"providers":[{"instanceId":"test","driver":"codex","enabled":true,"installed":true}]});
    app.detail = host
        .workspace()
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":app.thread}),
        )
        .await?;
    app.draft.text = "기존 질문".into();
    app.focus = false;
    app.tools.panel = Panel::Research;
    let session = t3_server::athena::connect_research(host.workspace(), &app.thread).await?;
    app.tools.research.index = Some(session.outputs().await?);
    frame(&mut app, &ctx, vec![]);
    let initial = frame(&mut app, &ctx, vec![]);
    locate(&initial, "무엇을 연구할까요")?;
    locate(&initial, "예시를 입력창에 넣기")?;
    let tab = locate(&initial, "프로젝트 서재")?;
    let shelf = app.project_shelf()?;
    let body = "실험에서 관측한 결과";
    let paper = shelf.store(Paper::load("측정 기록.md", body.as_bytes().to_vec())?)?;
    click(&mut app, &ctx, tab);
    assert!(app.tools.research.in_shelf);
    let shelf_frame = frame(&mut app, &ctx, vec![]);
    let title = locate(&shelf_frame, "측정 기록")?;
    click(&mut app, &ctx, title);
    wait_for(&mut app.tools.research.open)?;
    app.poll_research(&ctx);
    assert!(
        shelf
            .open(&paper.reading().sha256)?
            .reading()
            .opened_at
            .is_some()
    );
    app.commands.maximized = true;
    frame(&mut app, &ctx, vec![]);
    let page = frame(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, locate(&page, body)?);
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
    );
    let selection = frame(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, locate(&selection, "선택한 문장 인용")?);
    assert!(!app.commands.maximized && app.sending.is_none());
    assert!(app.draft.text.starts_with("기존 질문\n\n"));
    assert!(app.draft.text.contains("측정 기록.md” · 1쪽"));
    assert!(app.draft.text.ends_with(body));
    let draft = app.draft.text.clone();
    let thread = app.thread.clone();
    app.switch(app.project.clone(), "another-thread".to_owned());
    assert!(app.tools.research.file.is_none() && app.draft.text.is_empty());
    assert_eq!(app.drafts[&thread].text, draft);
    drop(session);
    drop(app);
    host.stop().await?;
    Ok(())
}

fn wait_for<T>(rx: &mut Pending<T>) -> Result<()> {
    // Wait for the actual loader without racing the frame loop.
    let pending = rx.take().context("No pending request")?;
    let value = pending.recv_timeout(std::time::Duration::from_secs(5))??;
    let (tx, ready) = mpsc::channel();
    tx.send(Ok(value))
        .ok()
        .context("Could not queue the response")?;
    *rx = Some(ready);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rc_result_opens_a_chart_and_pins_the_exact_csv_for_a_follow_up() -> Result<()> {
    use athena_panel::host::{Action, ResearchSession, Response, ToolCall};
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("profile");
    let project = NativeHost::default_project(&state)?;
    let host = NativeHost::start(Options::new(project, state.clone())).await?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, host.workspace(), tokio::runtime::Handle::current());
    app.detail = host
        .workspace()
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":app.thread}),
        )
        .await?;
    app.tools.panel = Panel::Research;
    app.tools.research.index = Some(OutputIndex::default());
    app.detail["runtimeRequests"] = json!([{"status":"pending","kind":"athena"}]);
    frame(&mut app, &ctx, vec![]);
    let pending = frame(&mut app, &ctx, vec![]);
    locate(&pending, "승인 대기")?;
    app.detail["runtimeRequests"] = json!([]);
    app.tools.panel = Panel::None;
    let view = t3_server::athena::connect_research(host.workspace(), &app.thread).await?;
    let session = ResearchSession::from_t3_home(&state, &app.thread)?;
    let call = |action, input| ToolCall { action, input };
    let Response::Approval(approve) = session
        .request(call(Action::Rc, json!({"targetHz":1000.})))
        .await?
    else {
        anyhow::bail!("missing approval")
    };
    approve.accept().await?;
    app.refresh_research();
    app.poll_research(&ctx);
    wait_for(&mut app.tools.research.read)?;
    app.poll_research(&ctx);
    assert!(app.tools.panel == Panel::Research);
    let before = view.outputs().await?;
    let csv = before
        .outputs
        .iter()
        .find(|r| r.name == "rc_response.csv")
        .context("response file")?;
    frame(&mut app, &ctx, vec![]);
    let results = frame(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, locate(&results, "주파수 응답")?);
    wait_for(&mut app.tools.research.open)?;
    app.poll_research(&ctx);
    let frame = frame(&mut app, &ctx, vec![]);
    locate(&frame, "유효 17")?;
    click(&mut app, &ctx, locate(&frame, "사본 저장 후 대화에 연결")?);
    wait_for(&mut app.tools.research.attachment)?;
    app.poll_research(&ctx);
    let reference = AttachmentType::Csv.reference(&csv.sha256)?;
    assert!(app.draft.text.contains("rc_response.csv” · v1"));
    assert!(app.draft.text.ends_with(&reference));
    assert!(app.sending.is_none());
    let Response::Approval(statistics) = session
        .request(call(Action::AnalyzeCsv, json!({"source":reference})))
        .await?
    else {
        anyhow::bail!("missing fresh approval")
    };
    assert!(statistics.message.contains(&csv.sha256));
    assert_eq!(view.outputs().await?, before);
    drop(statistics);
    drop(app);
    drop(view);
    host.stop().await?;
    Ok(())
}
