use super::*;

fn left(modifiers: Modifiers, pressed: bool) -> Event {
    Event::Key {
        key: Key::ArrowLeft,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

#[test]
fn empty_query_reserves_only_plain_left_for_the_provider_rail() {
    let mut d = Driver::new(false);
    d.trigger();
    let field = d.ctx.memory(|m| m.focused()).unwrap();
    for mods in [
        Modifiers::SHIFT,
        Modifiers::ALT,
        Modifiers::ALT | Modifiers::SHIFT,
        Modifiers::CTRL,
        Modifiers::CTRL | Modifiers::COMMAND,
        Modifiers::COMMAND,
        Modifiers::MAC_CMD,
        Modifiers::MAC_CMD | Modifiers::COMMAND,
    ] {
        d.frame(vec![left(mods, true)]);
        assert_eq!(d.ctx.memory(|m| m.focused()), Some(field), "{mods:?}");
        d.frame(vec![left(mods, false)]);
        assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    }
    d.frame(vec![left(Modifiers::NONE, false)]);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.press(Key::ArrowLeft);
    assert_ne!(d.ctx.memory(|m| m.focused()), Some(field));
    d.press(Key::ArrowRight);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.query("first");
    d.press(Key::ArrowLeft);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    assert_eq!(d.matches(), ["codex"]);
    assert!(d.sent.is_empty());
}

#[test]
fn mixed_left_packets_keep_modified_presses_and_every_release() {
    for modified_first in [true, false] {
        let mut d = Driver::new(true);
        let field = d.ctx.memory(|m| m.focused()).unwrap();
        let mut packet = vec![
            left(Modifiers::SHIFT, true),
            left(Modifiers::SHIFT, false),
            left(Modifiers::NONE, true),
            left(Modifiers::NONE, false),
        ];
        if !modified_first {
            packet.rotate_left(2);
        }
        let mut expected = packet.clone();
        expected.remove(if modified_first { 2 } else { 0 });
        d.frame(packet);
        assert_eq!(d.ctx.input(|i| i.events.clone()), expected);
        assert_ne!(d.ctx.memory(|m| m.focused()), Some(field));
        assert!(d.sent.is_empty());
    }
}

#[test]
fn ime_commit_modified_repeat_and_inactive_window_do_not_move_to_the_rail() {
    let mut d = Driver::new(false);
    d.trigger();
    let field = d.ctx.memory(|m| m.focused()).unwrap();
    // egui derives repeats from held keys. Begin the hold on a
    // composition frame, where the normal keyboard handler owns it.
    d.frame(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("ㄷ".into())),
        left(Modifiers::ALT, true),
    ]);
    d.frame(vec![
        Event::Ime(ImeEvent::Preedit(String::new())),
        Event::Ime(ImeEvent::Disabled),
    ]);
    assert!(d.commands.picker.search.as_ref().unwrap().query.is_empty());
    d.frame(vec![left(Modifiers::ALT, true)]);
    assert!(d.ctx.input(|i| i.events.iter().any(|event| matches!(
        event,
        Event::Key {
            key: Key::ArrowLeft,
            repeat: true,
            ..
        }
    ))));
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.frame(vec![left(Modifiers::ALT, false)]);
    d.frame(vec![
        Event::Ime(ImeEvent::Commit("다".into())),
        left(Modifiers::NONE, true),
        key(Key::Enter),
    ]);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    assert_eq!(d.commands.picker.search.as_ref().unwrap().query, "다");
    assert!(d.sent.is_empty());

    let mut inactive = Driver::new(true);
    let field = inactive.ctx.memory(|m| m.focused()).unwrap();
    inactive.frame_with_focus(vec![left(Modifiers::NONE, true)], false);
    assert_eq!(inactive.ctx.memory(|m| m.focused()), Some(field));
    assert!(inactive.sent.is_empty());
}
