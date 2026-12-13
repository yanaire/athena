use super::*;
use crate::locale::{Language, activate};
use egui::Id;

fn click(pos: Pos2, down: bool) -> Vec<Event> {
    vec![Event::PointerMoved(pos), button_at(pos, down)]
}

#[test]
fn no_icon_without_an_eligible_finished_body() {
    let id = Id::new("final-reply");
    for (owner, streaming, text) in [
        (None, json!(false), ANSWER),
        (Some(id), json!(true), ANSWER),
        (Some(id), Value::Null, ANSWER),
        (Some(id), json!(false), "  \n "),
    ] {
        let ctx = Context::default();
        let mut msg = item();
        msg["streaming"] = streaming;
        msg["text"] = json!(text);
        let out = draw(&ctx, &msg, 240., owner, None, vec![]);
        assert!(ctx.read_response(id).is_none() && out.copied.is_empty());
        assert_eq!(out.actions, Actions::default());
    }
}

#[test]
fn one_explicit_click_keeps_markdown_and_whitespace_in_both_languages() {
    let mut msg = item();
    let text = "  **참고** 🟢\n\n`x + y`  \n";
    msg["text"] = json!(text);
    for language in [Language::English, Language::Korean] {
        activate(language);
        for width in [180., 340., 736.] {
            let ctx = Context::default();
            let show = |events| frame(&ctx, &msg, width, Some(false), events);
            let idle = show(vec![]);
            let area = idle.copy.unwrap();
            let pos = area.center();
            let hot = show(vec![Event::PointerMoved(pos)]);
            assert_eq!((hot.row, hot.copy), (idle.row, idle.copy));
            assert!(hot.row.contains_rect(area) && area.width() == 24.);
            assert!(hot.text.iter().all(|(s, _)| s != "Copy" && s != "복사"));
            assert!(!area.intersects(hot.find("⋯")));
            assert!(show(click(pos, true)).copied.is_empty());
            let done = show(click(pos, false));
            assert_eq!(done.copied, [text]);
            assert_eq!(done.actions, Actions::default());
            assert!(show(vec![]).copied.is_empty());
        }
    }
}

#[test]
fn release_cannot_cross_an_owner_or_combine_with_editor_input() {
    let first = Id::new(("reply", 1));
    let second = Id::new(("reply", 2));
    let ctx = Context::default();
    let msg = item();
    let show = |owner, events| draw(&ctx, &msg, 440., owner, Some(false), events);
    let pos = show(Some(first), vec![]).copy.unwrap().center();
    for next in [None, Some(second)] {
        show(Some(first), vec![]);
        show(Some(first), click(pos, true));
        let stale = show(next, click(pos, false));
        assert!(stale.copied.is_empty());
        assert_eq!(stale.actions, Actions::default());
    }
    for extra in [
        Event::Copy,
        Event::Ime(egui::ImeEvent::Enabled),
        Event::Paste("입력".into()),
        Event::WindowFocused(false),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., 20.),
            modifiers: Modifiers::NONE,
        },
    ] {
        show(Some(first), vec![]);
        show(Some(first), click(pos, true));
        let mut events = click(pos, false);
        events.push(extra);
        let mixed = show(Some(first), events);
        assert!(mixed.copied.is_empty());
        assert_eq!(mixed.actions, Actions::default());
    }
}

fn activation(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn activation_is_plain_enter_or_space_with_at_most_one_matching_blank() {
    let msg = item();
    let id = Id::new("answer-copy");
    for (events, allowed) in [
        (vec![activation(Key::Enter, Modifiers::NONE)], true),
        (vec![activation(Key::Space, Modifiers::NONE)], true),
        (
            vec![
                activation(Key::Space, Modifiers::NONE),
                Event::Text(" ".into()),
            ],
            true,
        ),
        (
            vec![
                Event::Text(" ".into()),
                activation(Key::Space, Modifiers::NONE),
            ],
            true,
        ),
        (
            vec![
                activation(Key::Space, Modifiers::NONE),
                Event::Text(" ".into()),
                Event::Text(" ".into()),
            ],
            false,
        ),
        (
            vec![
                activation(Key::Space, Modifiers::NONE),
                Event::Text("한".into()),
            ],
            false,
        ),
        (
            vec![
                activation(Key::Enter, Modifiers::NONE),
                Event::Text(" ".into()),
            ],
            false,
        ),
        (vec![activation(Key::Enter, Modifiers::CTRL)], false),
        (vec![activation(Key::Enter, Modifiers::SHIFT)], false),
        (vec![activation(Key::Enter, Modifiers::MAC_CMD)], false),
        (vec![activation(Key::Space, Modifiers::ALT)], false),
        (vec![Event::Copy], false),
    ] {
        let ctx = Context::default();
        let show = |events| draw(&ctx, &msg, 240., Some(id), Some(false), events);
        show(vec![]);
        ctx.memory_mut(|m| m.request_focus(id));
        show(vec![]);
        let out = show(events.clone());
        assert_eq!(
            out.copied,
            if allowed { vec![ANSWER] } else { vec![] },
            "{events:?}"
        );
        assert_eq!(out.actions, Actions::default());
        if allowed {
            assert!(show(events).copied.is_empty(), "held key");
        }
    }
}

#[test]
fn mixed_pointer_never_copies_or_blocks_the_next_plain_press() {
    let msg = item();
    for mixed_down in [false, true] {
        for typed in [false, true] {
            let ctx = Context::default();
            let show = |e| frame(&ctx, &msg, 240., Some(false), e);
            let p = show(vec![]).copy.unwrap().center();
            for down in [true, false] {
                let mut events = click(p, down);
                if down == mixed_down {
                    if typed {
                        events.push(Event::Text("x".into()));
                    } else if let Event::PointerButton { modifiers, .. } = &mut events[1] {
                        *modifiers = Modifiers::CTRL;
                    }
                }
                let out = show(events);
                assert!(out.copied.is_empty());
                assert_eq!(out.actions, Actions::default());
            }
            assert!(show(click(p, true)).copied.is_empty());
            assert_eq!(show(click(p, false)).copied, [ANSWER]);
        }
    }
}
