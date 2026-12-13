use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

#[test]
fn raw_thresholds_match_utf16_and_all_three_line_endings() {
    let text = "🙂".repeat(450);
    assert!(!long(&text));
    assert!(long(&(text + "가")));
    for separator in ["\r", "\n", "\r\n"] {
        assert!(!long(&["줄"; 20].join(separator)));
        assert!(long(&["줄"; 21].join(separator)));
    }
}

#[test]
fn soft_breaks_count_but_blanks_do_not_and_complex_tails_never_become_plain() {
    let body = ["한국어🙂"; 10].join("\n\n");
    let longer = format!("{body}\n\nlater");
    let (visible, end) = plain(&longer).unwrap();
    assert_eq!(&visible[..end], ["한국어🙂"; 10].join("\n"));
    assert_eq!(plain("plain\r\ntext").unwrap().0, "plain text");
    for tail in [
        "~~~sh\n# fake title\n~~~",
        "**bold**",
        "## Heading",
        "<i>HTML</i>",
        "<!-- a -->",
        "[file](src/lib.rs)",
        "[link](https://example.invalid)",
        "www.example.invalid",
        "http://example.invalid",
        "a  \nb",
        "    code",
        "- list",
    ] {
        assert!(plain(&format!("{body}\n\n{tail}")).is_none(), "{tail}");
    }
}

fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn the_toggle_changes_only_this_visit_and_only_on_a_clean_release() {
    for locale in [Language::English, Language::Korean] {
        activate(locale);
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        let body = ["visible"; 10].join("\n\n") + "\n\nhidden";
        let source = format!("# Plan\n{body}");
        let draw = |events, owner, interactive| {
            let frame = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 900.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        assert!(
                            show(
                                ui,
                                &source,
                                &body,
                                Id::new(owner),
                                Mark::default(),
                                false,
                                interactive
                            )
                            .is_none()
                        );
                    });
                },
            );
            assert!(frame.platform_output.commands.is_empty());
            let find = |label: &str| {
                frame.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
            };
            let expanded = find("hidden").is_some();
            let hint = if expanded {
                tr("Collapse plan", "계획 접기")
            } else {
                tr("Expand plan", "계획 펼치기")
            };
            (expanded, find(hint).unwrap())
        };
        let idle = || draw(vec![], 1, true);
        let (expanded, button) = idle();
        assert!(!expanded);
        idle();
        for (owner, interactive) in [(2, true), (1, false)] {
            draw(pointer(button, true), 1, true);
            draw(vec![], owner, interactive);
            draw(pointer(button, false), 1, true);
            assert!(!idle().0);
        }
        draw(pointer(button, true), 1, true);
        let mut events = pointer(button, false);
        events.push(Event::Ime(egui::ImeEvent::Enabled));
        draw(events, 1, true);
        assert!(!idle().0);
        draw(pointer(button, true), 1, true);
        draw(pointer(button, false), 1, true);
        let (expanded, collapse) = idle();
        assert!(expanded);
        draw(pointer(collapse, true), 1, true);
        draw(pointer(collapse, false), 1, true);
        assert!(!idle().0);
    }
}
