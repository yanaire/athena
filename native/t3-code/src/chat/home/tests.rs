use super::*;
use egui::{
    Context, Event, Frame, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
};
use serde_json::json;

#[test]
fn empty_state_defers_to_history_work_approvals_and_pending_transfers() {
    crate::locale::activate(crate::locale::Language::Korean);
    let base = json!({"thread":{"id":"a"}});
    assert!(idle(&base));
    assert!(!idle(&Value::Null));
    for field in [
        json!({"turnItems":[{"type":"user_message"}]}),
        json!({"visibleTurnItems":[{"visibility":"inherited"}]}),
        json!({"messages":[{"text":"still here"}]}),
        json!({"thread":{"id":"a","archivedAt":"archived"}}),
        json!({"thread":{"id":"a","lineage":{"parentThreadId":"other"}}}),
        json!({"runs":[{"status":"running","completedAt":null}]}),
        json!({"runtimeRequests":[{"status":"pending"}]}),
        json!({"contextTransfers":[{"type":"merge_back","status":"pending"}]}),
    ] {
        let mut detail = base.clone();
        detail
            .as_object_mut()
            .unwrap()
            .extend(field.as_object().unwrap().clone());
        assert!(!idle(&detail), "{detail}");
    }
}

fn text_rect(out: &egui::FullOutput, label: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label => {
                assert!(!t.galley.elided);
                Some(t.galley.rect.translate(t.pos.to_vec2()))
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn single_localized_empty_message_centers_in_the_chat_lane() {
    crate::locale::activate(crate::locale::Language::Korean);
    for dark in [false, true] {
        let ctx = Context::default();
        crate::theme::apply(&ctx, dark, [61, 91, 203]);
        for width in [176., 335., 672., 736., 1152.] {
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 389.));
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(rect),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(Frame::NONE)
                        .show(ctx, message);
                },
            );
            let msg = text_rect(&out, EMPTY);
            assert!(
                msg.center().distance(rect.center()) < 1.5,
                "{rect:?} {msg:?}"
            );
            assert!(rect.expand(0.5).contains_rect(msg));
            assert_eq!(
                out.shapes
                    .iter()
                    .filter(|p| matches!(p.shape, Shape::Text(_)))
                    .count(),
                1
            );
        }
    }
}

fn shortcuts(ctx: &Context, events: Vec<Event>) -> (egui::FullOutput, Option<Start>) {
    let mut selected = None;
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(226., 240.))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| selected = quick_start(ui));
        },
    );
    (out, selected)
}

#[test]
fn shortcuts_still_require_a_direct_pointer_or_keyboard_choice() {
    crate::locale::activate(crate::locale::Language::Korean);
    for (label, expected) in [
        (
            "프로젝트 파악",
            Start::Draft("프로젝트 구조와 주요 진입점을 설명해 주세요."),
        ),
        (
            "코드 리뷰",
            Start::Draft("현재 변경 내역에서 오류나 회귀 가능성을 찾아 주세요."),
        ),
        ("터미널 열기", Start::Terminal),
    ] {
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        let (frame, initial) = shortcuts(&ctx, vec![]);
        assert_eq!(initial, None);
        let pos = text_rect(&frame, label).center();
        let at = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        assert_eq!(shortcuts(&ctx, at(true)).1, None);
        assert_eq!(shortcuts(&ctx, at(false)).1, Some(expected));
        assert_eq!(shortcuts(&ctx, vec![]).1, None);
    }
    let ctx = Context::default();
    crate::theme::apply(&ctx, true, [61, 91, 203]);
    shortcuts(&ctx, vec![]);
    let press = |key| {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    };
    assert_eq!(shortcuts(&ctx, press(Key::Tab)).1, None);
    assert!(matches!(
        shortcuts(&ctx, press(Key::Enter)).1,
        Some(Start::Draft(_))
    ));
}

#[test]
fn empty_prompt_uses_the_regular_face_only_when_the_default_line_fits() {
    use crate::locale::{Language, activate};
    use egui::{FontDefinitions, FontFamily, FontId};
    let ctx = Context::default();
    let mut fonts = FontDefinitions::default();
    crate::theme::heading::install(&mut fonts);
    ctx.set_fonts(fonts);
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    let english = "Send a message to start the conversation.";
    for (text, width, custom) in [
        (english, 672., false),
        (english, 176., false),
        (EMPTY, 672., false),
        (english, 672., true),
    ] {
        activate(if text == EMPTY {
            Language::Korean
        } else {
            Language::English
        });
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 300.));
        let out = ctx.run(
            RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        if custom {
                            ui.style_mut().override_font_id = Some(FontId::monospace(14.));
                        }
                        message(ui);
                    });
            },
        );
        let area = text_rect(&out, text);
        let format = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => Some(&t.galley.job.sections[0].format),
                _ => None,
            })
            .unwrap();
        if text == english && !custom && width > 300. {
            assert!(matches!(format.font_id.family, FontFamily::Name(_)));
            assert_eq!(format.line_height, Some(20.));
            assert!((area.height() - 20.).abs() < 1.);
        } else {
            assert_eq!(
                format.font_id.family,
                if custom {
                    FontFamily::Monospace
                } else {
                    FontFamily::Proportional
                }
            );
        }
        assert!(rect.expand(1.).contains_rect(area));
        assert!(area.center().distance(rect.center()) < 1.5);
        assert!(out.platform_output.commands.is_empty());
    }
}
