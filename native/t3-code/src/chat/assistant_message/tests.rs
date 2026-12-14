use super::*;
use egui::{
    Context, Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, RawInput, Rect, Shape,
};
const ANSWER: &str = "이 답변은 오프라인 예시입니다.";

fn item() -> Value {
    json!({"text":ANSWER,"id":"reply","status":"completed","streaming":false,"runId":"sample"})
}

#[test]
fn blank_fallback_is_per_finished_run_and_excludes_embedded_results() {
    crate::locale::activate(crate::locale::Language::Korean);
    let mut msg = item();
    msg["text"] = json!("  \n ");
    let mut html = json!({"type":"dynamic_tool","status":"completed","runId":"sample","output":{"structuredContent":{"htmlRender":{"attachmentId":"link"}}}});
    assert_eq!(body(&msg, &[]), "(빈 응답)");
    assert_eq!(body(&msg, std::slice::from_ref(&html)), "");
    html["runId"] = json!("other");
    assert_eq!(body(&msg, std::slice::from_ref(&html)), "(빈 응답)");
    html["runId"] = json!("sample");
    html["output"] = json!({"t3McpApp":{"attachmentId":"app"}});
    assert_eq!(body(&msg, std::slice::from_ref(&html)), "");
    html["status"] = json!("failed");
    assert_eq!(body(&msg, &[html]), "(빈 응답)");
    msg["streaming"] = json!(true);
    assert_eq!(body(&msg, &[]), "  \n ");
}

struct Scene {
    row: Rect,
    text: Vec<(String, Rect)>,
    actions: Actions,
    copied: Vec<String>,
    copy: Option<Rect>,
    opacity: f32,
}
impl Scene {
    fn find(&self, name: &str) -> Rect {
        self.text
            .iter()
            .find_map(|(s, r)| (s == name).then_some(*r))
            .unwrap_or_else(|| panic!("{name} in {:?}", self.text))
    }
}
fn frame(
    ctx: &Context,
    msg: &Value,
    width: f32,
    reading: Option<bool>,
    events: Vec<Event>,
) -> Scene {
    let id = egui::Id::new(("reply-copy", s(msg, "id"), s(msg, "runId"), s(msg, "text")));
    draw(ctx, msg, width, Some(id), reading, events)
}
fn draw(
    ctx: &Context,
    msg: &Value,
    width: f32,
    copy: Option<egui::Id>,
    reading: Option<bool>,
    events: Vec<Event>,
) -> Scene {
    let mut row = Rect::NOTHING;
    let mut actions = Actions::default();
    let mut opacity = 0.;
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 960.))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_width(ui.available_width());
                    row = ui
                        .push_id(s(msg, "id"), |ui| {
                            actions = show(
                                ui,
                                msg,
                                &[],
                                Decor {
                                    copy,
                                    mark: Default::default(),
                                    code_owner: egui::Id::new("reply-code-fixture"),
                                    fork_owner: &|| Some(egui::Id::new("reply-fork-fixture")),
                                },
                                reading,
                                true,
                                |ui| {
                                    opacity = ui.painter().opacity();
                                    ui.label("Codex");
                                },
                            );
                        })
                        .response
                        .rect;
                });
        },
    );
    let text = out
        .shapes
        .into_iter()
        .filter_map(|paint| match paint.shape {
            Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.galley.rect.translate(t.pos.to_vec2()),
            )),
            _ => None,
        })
        .collect();
    let copied = out
        .platform_output
        .commands
        .into_iter()
        .filter_map(|cmd| {
            if let OutputCommand::CopyText(s) = cmd {
                Some(s)
            } else {
                None
            }
        })
        .collect();
    Scene {
        row,
        text,
        actions,
        copied,
        copy: copy.and_then(|id| ctx.read_response(id)).map(|r| r.rect),
        opacity,
    }
}
fn button_at(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
#[test]
fn hover_and_copy_do_not_move_the_answer_or_trigger_an_action() {
    crate::locale::activate(crate::locale::Language::Korean);
    let ctx = Context::default();
    let reply = item();
    let draw = |events| frame(&ctx, &reply, 736., Some(false), events);
    let idle = draw(vec![]);
    assert_eq!(idle.opacity, 0.);
    let answer = idle.find(ANSWER);
    assert!((answer.left() - 4.).abs() < 1.);
    assert!(answer.top() < 4.);
    let hit = draw(vec![Event::PointerMoved(answer.center())]);
    assert_eq!(hit.row, idle.row);
    assert_eq!(hit.find(ANSWER), answer);
    assert_eq!(hit.opacity, 1.);
    let copy = hit.copy.unwrap();
    assert!(copy.top() > answer.bottom());
    let center = copy.center();
    let down = draw(vec![Event::PointerMoved(center), button_at(center, true)]);
    assert!(down.copied.is_empty());
    let up = draw(vec![button_at(center, false)]);
    assert_eq!(up.copied, [ANSWER]);
    assert_eq!(up.actions, Actions::default());
    assert_eq!(up.row, idle.row);
}

#[test]
fn keyboard_navigation_and_reading_keep_the_footer_visible() {
    crate::locale::activate(crate::locale::Language::Korean);
    let ctx = Context::default();
    let reply = item();
    let draw = |events| frame(&ctx, &reply, 250., Some(false), events);
    draw(vec![]);
    let key = |key: Key, pressed: bool| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let mut tab_accessible = false;
    for _ in 0..5 {
        draw(vec![key(Key::Tab, true)]);
        let focused = draw(vec![key(Key::Tab, false)]);
        if focused.opacity == 1. {
            let pressed = draw(vec![key(Key::Enter, true)]);
            if pressed.copied == [ANSWER] {
                tab_accessible = true;
                break;
            }
            draw(vec![key(Key::Enter, false)]);
        }
    }
    assert!(tab_accessible);
    let playing = frame(&Context::default(), &reply, 220., Some(true), vec![]);
    assert_eq!(playing.opacity, 1.);
    let mut interrupted = reply.clone();
    interrupted["status"] = json!("interrupted");
    let stopped = frame(&Context::default(), &interrupted, 202., Some(false), vec![]);
    assert_eq!(stopped.opacity, 1.);
    assert!(stopped.find("중단됨").top() > stopped.find(ANSWER).bottom());
    assert_eq!(stopped.actions, Actions::default());
}
#[test]
fn inline_file_actions_survive_wrap_without_leaking_tool_events() {
    crate::locale::activate(crate::locale::Language::Korean);
    let ctx = Context::default();
    let mut reply = item();
    reply["text"] = json!(format!("{}\n\n[Note](notes.md)", ANSWER.repeat(8)));
    let draw = |events| frame(&ctx, &reply, 192., None, events);
    let row = draw(vec![]);
    assert!(row.row.width() <= 192.5);
    let pos = row.find("파일 열기 · notes.md").center();
    let down = draw(vec![Event::PointerMoved(pos), button_at(pos, true)]);
    assert_eq!(down.actions, Actions::default());
    let up = draw(vec![button_at(pos, false)]);
    assert_eq!(
        up.actions,
        Actions {
            file: Some("notes.md".into()),
            ..Default::default()
        }
    );
    assert!(up.copied.is_empty());
}
#[test]
fn more_menu_survives_pointer_departure_and_activates_only_the_selected_item() {
    crate::locale::activate(crate::locale::Language::Korean);
    for (label, fork, side) in [
        ("여기서 대화 분기", true, false),
        ("사이드 채팅에서 질문", false, true),
    ] {
        let ctx = Context::default();
        let reply = item();
        let draw = |events| frame(&ctx, &reply, 700., None, events);
        let idle = draw(vec![]);
        let hover = draw(vec![Event::PointerMoved(idle.find(ANSWER).center())]);
        let spot = hover.find("⋯").center();
        draw(vec![Event::PointerMoved(spot), button_at(spot, true)]);
        let opened = draw(vec![button_at(spot, false)]);
        assert_eq!(opened.actions, Actions::default());
        draw(vec![]);
        let popup = draw(vec![]);
        let target = popup.find(label).center();
        let start = draw(vec![Event::PointerMoved(target), button_at(target, true)]);
        assert_eq!(start.opacity, 1.);
        assert_eq!(start.actions, Actions::default());
        let done = draw(vec![button_at(target, false)]);
        assert_eq!(
            done.actions,
            Actions {
                fork: fork.then_some(egui::Id::new("reply-fork-fixture")),
                side,
                ..Default::default()
            }
        );
        assert!(done.copied.is_empty());
    }
}

#[test]
fn streaming_and_voice_rows_keep_their_controls_and_never_auto_submit() {
    crate::locale::activate(crate::locale::Language::Korean);
    let mut reply = item();
    reply["streaming"] = json!(true);
    let streaming = frame(&Context::default(), &reply, 252., Some(false), vec![]);
    assert_eq!(streaming.opacity, 1.);
    assert!(streaming.text.iter().all(|(s, _)| s != "⋯"));
    assert_eq!(streaming.actions, Actions::default());
    reply["streaming"] = json!(false);
    for on in [true, false] {
        let ctx = Context::default();
        let draw = |events| frame(&ctx, &reply, 516., Some(on), events);
        let idle = draw(vec![]);
        let hover = draw(vec![Event::PointerMoved(idle.find(ANSWER).center())]);
        let center = egui::pos2(
            (hover.copy.unwrap().right() + hover.find("⋯").left()) * 0.5,
            hover.find("⋯").center().y,
        );
        assert_eq!(
            draw(vec![Event::PointerMoved(center), button_at(center, true)]).actions,
            Actions::default()
        );
        let click = draw(vec![button_at(center, false)]);
        assert_eq!(
            click.actions,
            Actions {
                listen: true,
                ..Default::default()
            }
        );
        assert!(click.copied.is_empty());
    }
}

#[test]
fn markdown_actions_follow_the_language_but_copy_only_the_code() {
    use crate::locale::{Language::*, activate};
    let ctx = Context::default();
    let mut reply = item();
    reply["text"] = json!("[Note](notes.md)\n\n~~~\n코드 복사 · 한글\n~~~");
    let draw = |events| frame(&ctx, &reply, 460., None, events);
    for (lang, file, title, copy) in [
        (English, "Open file · notes.md", "Code", "Copy code"),
        (Korean, "파일 열기 · notes.md", "코드", "코드 복사"),
        (English, "Open file · notes.md", "Code", "Copy code"),
    ] {
        activate(lang);
        let row = draw(vec![Event::PointerGone]);
        assert!(row.copied.is_empty());
        assert!(row.find(file).is_positive() && row.find(title).is_positive());
        let pos = row.find(copy).center();
        draw(vec![Event::PointerMoved(pos)]);
        let down = draw(vec![button_at(pos, true)]);
        assert!(down.copied.is_empty());
        let up = draw(vec![button_at(pos, false)]);
        assert_eq!(up.actions, Actions::default());
        assert_eq!(up.copied, ["코드 복사 · 한글"]);
    }
}

mod copy;
mod time;

#[test]
fn timeline_focus_probe_does_not_clear_an_editor_after_a_popup_click() {
    let ctx = Context::default();
    let editor = crate::commands::composer_id("a");
    let mut draft = String::from("@lib");
    let mut button = Pos2::ZERO;
    let mut picked = false;
    for step in 0..4 {
        let events = if matches!(step, 1 | 2) {
            vec![
                Event::PointerMoved(button),
                Event::PointerButton {
                    pos: button,
                    button: PointerButton::Primary,
                    pressed: step == 1,
                    modifiers: Modifiers::NONE,
                },
            ]
        } else {
            vec![]
        };
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = egui::TextEdit::multiline(&mut draft)
                        .id(editor)
                        .show(ui)
                        .response;
                    let pick = ui.button("Pick");
                    button = pick.rect.center();
                    if pick.clicked() {
                        picked = true;
                        field.request_focus();
                    }
                    let info = timeline_info(ui, editor);
                    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(info), |ui| {
                        let action = ui.button("Copy");
                        if step == 3 {
                            assert!(field.has_focus());
                            action.request_focus();
                            assert!(engaged(ui, action.rect));
                        } else if pick.clicked() {
                            assert!(field.has_focus());
                            assert!(!engaged(ui, action.rect));
                            assert!(
                                field.has_focus(),
                                "an unrelated reply must not take editor focus"
                            );
                        }
                    });
                });
            },
        );
    }
    assert!(picked);
}
