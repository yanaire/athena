//! Offline stream controls. No runtime, recorder, device or filesystem is attached.
use super::*;
use crate::locale::{Language::*, activate};

fn labels(ctx: &egui::Context, view: &mut View, width: f32) -> Vec<String> {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 560.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| view.paint(ui));
        },
    )
    .shapes
    .into_iter()
    .filter_map(|clip| match clip.shape {
        egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
        _ => None,
    })
    .collect()
}

fn offline_view() -> (View, mpsc::Receiver<Value>, mpsc::Sender<String>) {
    let (input, received) = mpsc::channel(1);
    let (_frames, frames) = watch::channel(None);
    let (fail, results) = mpsc::channel(1);
    let (paused, _state) = watch::channel(false);
    let view = View {
        session: json!({"platform":"android"}),
        input,
        frames,
        results,
        texture: None,
        latest: None,
        gesture: None,
        text: String::new(),
        intent: TextIntent::default(),
        error: Some(Failure::Busy),
        paused,
    };
    (view, received, fail)
}

#[test]
fn stream_controls_retranslate_only_local_notices_and_never_send_input_on_redraw() {
    let ctx = egui::Context::default();
    let (mut view, mut received, fail) = offline_view();
    let korean = "기기에서 이전 동작을 처리하고 있습니다.";
    for width in [340., 460.] {
        for (lang, required) in [
            (
                English,
                [
                    "Pause",
                    "Copy image",
                    "Save PNG",
                    "Home",
                    "Back",
                    "Delete",
                    "The device is still processing a previous action.",
                ],
            ),
            (
                Korean,
                [
                    "일시 정지",
                    "화면 복사",
                    "PNG 저장",
                    "홈",
                    "뒤로",
                    "삭제",
                    korean,
                ],
            ),
        ] {
            activate(lang);
            let seen = labels(&ctx, &mut view, width);
            for word in required {
                assert!(seen.iter().any(|s| s == word), "{word}: {seen:?}");
            }
        }
    }
    view.session["platform"] = json!("ios");
    view.text = "입력 전용".to_owned();
    activate(English);
    fail.try_send(korean.into()).unwrap();
    view.paused.send_replace(true);
    let seen = labels(&ctx, &mut view, 460.);
    assert!(seen.iter().any(|s| s == korean));
    assert!(seen.iter().any(|s| s == "Resume"));
    assert!(
        !seen
            .iter()
            .any(|s| matches!(s.as_str(), "Back" | "Enter" | "Delete"))
    );
    assert_eq!(view.text, "입력 전용");
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

fn active_editor(ctx: &Context) -> (View, mpsc::Receiver<Value>) {
    let (mut view, rx, _) = offline_view();
    view.error = None;
    view.texture = Some(ctx.load_texture(
        "test",
        ColorImage::filled([1, 1], egui::Color32::GRAY),
        TextureOptions::NEAREST,
    ));
    let id = frame(ctx, &mut view, vec![]);
    ctx.memory_mut(|m| m.request_focus(id));
    frame(ctx, &mut view, vec![]);
    (view, rx)
}

fn frame(ctx: &Context, view: &mut View, events: Vec<egui::Event>) -> egui::Id {
    let mut id = egui::Id::NULL;
    let _ = ctx.run(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    view.text_controls(ui);
                    id = ui.make_persistent_id(("device-text", view.intent.first_pass.unwrap()));
                })
            });
        },
    );
    id
}

fn enter(pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn composition_repeat_and_blur_cannot_submit_device_text() {
    use egui::{Event::Ime, ImeEvent::*};
    let ctx = Context::default();
    for reverse in [false, true] {
        let (mut view, mut rx) = active_editor(&ctx);
        let id = frame(
            &ctx,
            &mut view,
            vec![Ime(Enabled), Ime(Preedit("ㅎ".into()))],
        );
        let mut events = vec![Ime(Commit("한".into())), enter(true)];
        if reverse {
            events.reverse();
        }
        frame(&ctx, &mut view, events);
        frame(&ctx, &mut view, vec![enter(true)]);
        frame(&ctx, &mut view, vec![enter(false)]);
        assert_eq!(view.text, "한");
        assert!(rx.try_recv().is_err());
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("other")));
        frame(&ctx, &mut view, vec![enter(true)]);
        assert_eq!(view.text, "한");
        assert!(rx.try_recv().is_err());
        ctx.memory_mut(|m| m.request_focus(id));
        frame(&ctx, &mut view, vec![enter(false)]);
        frame(&ctx, &mut view, vec![enter(true)]);
        assert_eq!(rx.try_recv().unwrap(), json!({"type":"text","text":"한"}));
        frame(&ctx, &mut view, vec![enter(false)]);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn busy_device_retains_draft_only_in_this_view_until_explicit_retry() {
    let ctx = Context::default();
    let (mut view, mut rx) = active_editor(&ctx);
    let id = frame(&ctx, &mut view, vec![egui::Event::Text("abc".into())]);
    view.input.try_send(Value::Null).unwrap();
    frame(&ctx, &mut view, vec![enter(true)]);
    assert_eq!(rx.try_recv().unwrap(), Value::Null);
    assert!(matches!(view.error, Some(Failure::Busy)));
    activate(Korean);
    frame(&ctx, &mut view, vec![enter(false)]);
    frame(&ctx, &mut view, vec![egui::Event::Text("한".into())]);
    assert_eq!(view.text, "abc한");
    assert!(rx.try_recv().is_err());
    frame(&ctx, &mut view, vec![enter(true)]);
    assert_eq!(
        rx.try_recv().unwrap(),
        json!({"type":"text","text":"abc한"})
    );
    assert!(view.text.is_empty());
    let (mut next, mut next_rx) = active_editor(&ctx);
    let next_id = frame(&ctx, &mut next, vec![enter(false)]);
    assert_ne!(id, next_id);
    next_rx.close();
    frame(&ctx, &mut next, vec![egui::Event::Text("only here".into())]);
    frame(&ctx, &mut next, vec![enter(true)]);
    assert_eq!(next.text, "only here");
    assert!(matches!(next.error, Some(Failure::Busy)));
}
