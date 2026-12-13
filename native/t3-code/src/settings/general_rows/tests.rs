use super::*;
use crate::theme;
use egui::{Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Shape};

fn text(out: &FullOutput, label: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|s| {
            let Shape::Text(t) = &s.shape else {
                return None;
            };
            let rect = Rect::from_min_size(t.pos, t.galley.size());
            (t.galley.text() == label && s.clip_rect.expand(0.5).contains_rect(rect))
                .then_some(rect)
        })
        .unwrap_or_else(|| panic!("missing or clipped {label}"))
}

fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn switch_reports_one_change_and_a_late_lock_or_hidden_release_reports_none() {
    let ctx = Context::default();
    theme::apply(&ctx, false, [61, 91, 203]);
    let mut value = false;
    let mut frame = |events, lock: bool, shift: f32| {
        let mut changed = false;
        let out = ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 240.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add_space(shift);
                    section(ui, "Chat", |rows| {
                        changed |= rows.toggle(
                            "test",
                            "Suggestions",
                            "Additional usage",
                            &mut value,
                            lock.then(|| "Locked".into()),
                        );
                    });
                });
            },
        );
        (out, changed, value)
    };
    let p = text(&frame(vec![], false, 0.).0, "Suggestions").center();
    frame(vec![Event::PointerMoved(p)], false, 0.);
    for (lock, shift) in [(true, 0.), (false, 300.)] {
        frame(vec![], false, 0.);
        assert!(!frame(pointer(p, true), false, 0.).1);
        let (_, changed, selected) = frame(pointer(p, false), lock, shift);
        assert!(!changed && !selected);
    }
    frame(vec![], false, 0.);
    assert!(!frame(pointer(p, true), false, 0.).1);
    let (out, changed, selected) = frame(pointer(p, false), false, 0.);
    assert!(changed && selected);
    assert!(out.platform_output.events.iter().any(|event| {
        let info = event.widget_info();
        info.label.as_deref() == Some("Suggestions") && info.selected == Some(true)
    }));
    assert!(!frame(vec![], false, 0.).1);
}

#[test]
fn choices_wrap_below_the_label_and_reject_a_now_disabled_option() {
    let ctx = Context::default();
    theme::apply(&ctx, true, [61, 91, 203]);
    let mut mode = "ask";
    let mut frame = |events, width, allowed| {
        let out = ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 250.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    section(ui, "Chat", |rows| {
                        rows.block(|ui| {
                            choices(
                                ui,
                                "Permissions",
                                "",
                                &mut mode,
                                &[
                                    ("ask", "Ask for approval", true),
                                    ("allow", "Allow edits", true),
                                    ("auto", "Auto review", true),
                                    ("all", "Full access", allowed),
                                ],
                            );
                        })
                    });
                });
            },
        );
        (out, mode)
    };
    let out = frame(vec![], 360., true).0;
    assert!(text(&out, "Ask for approval").top() > text(&out, "Permissions").bottom());
    text(&out, "Full access");
    let out = frame(vec![], 746., true).0;
    assert!(text(&out, "Ask for approval").left() > text(&out, "Permissions").right());
    let pos = text(&out, "Full access").center();
    frame(vec![Event::PointerMoved(pos)], 746., true);
    frame(pointer(pos, true), 746., true);
    assert_eq!(frame(pointer(pos, false), 746., false).1, "ask");
    frame(vec![], 746., true);
    frame(pointer(pos, true), 746., true);
    assert_eq!(frame(pointer(pos, false), 746., true).1, "all");
}
