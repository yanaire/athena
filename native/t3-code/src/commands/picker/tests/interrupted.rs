//! Exercise the visible egui picker and handoff input only. Never send a command.
use super::*;

fn request(d: &mut Driver, kind: &str) {
    match kind {
        "approval" | "user_input" => {
            d.detail["runtimeRequests"] = json!([{"id":"q","kind":kind,"status":"pending"}])
        }
        "secret" => {
            d.detail["turnItems"] = json!([{"id":"q","type":"secret_request","secretStatus":"pending","completedAt":null}])
        }
        "shell" => {
            d.shell["threads"][0]["pendingRuntimeRequest"] =
                json!({"id":"q","kind":"user_input","userOnly":true})
        }
        _ => unreachable!(),
    }
    assert!(d.visit().is_none());
    d.commands.picker.displace();
    d.commands.picker.observe(d.visit());
}

fn resolve(d: &mut Driver) {
    d.settings.visible = false;
    d.detail["runtimeRequests"] = json!([{"status":"resolved"}]);
    d.detail["turnItems"] = json!([{"secretStatus":"pending","completedAt":"finished"}]);
    d.shell["threads"][0]["pendingRuntimeRequest"] = Value::Null;
    d.commands.picker.observe(d.visit());
}

fn stale_ticket(d: &Driver) -> Ticket {
    let choice = items(&d.config, "p")
        .into_iter()
        .find(|v| v.key.instance == "expected")
        .unwrap();
    Ticket(d.commands.picker.epoch, choice.key)
}

#[test]
fn arriving_request_cancels_a_held_choice_even_when_resolved_in_the_same_batch() {
    for palette in [false, true] {
        for kind in ["approval", "user_input", "secret", "shell"] {
            let mut d = Driver::new(palette);
            let pos = d.expected();
            d.mouse(pos, true);
            let held = stale_ticket(&d);
            request(&mut d, kind);
            d.commands.picker.start();
            assert!(!d.commands.picker.open());
            resolve(&mut d);
            assert!(
                d.commands
                    .picker
                    .checked(d.visit(), &d.config, &d.detail, held)
                    .is_none()
            );
            d.mouse(pos, false);
            d.render();
            assert!(d.sent.is_empty());
            assert!(!d.commands.picker.open());
            d.commands.picker.start();
            d.render();
            d.click(d.expected());
            assert_eq!(d.sent, [("expected".into(), "shared".into())]);
        }
    }
}

#[test]
fn only_live_prompt_or_visible_settings_displace_an_otherwise_valid_visit() {
    let mut d = Driver::new(true);
    d.detail["runs"] = json!([{"status":"waiting"}]);
    d.detail["runtimeRequests"] = json!([{"status":"answered"}]);
    d.detail["turnItems"] =
        json!([{"secretStatus":"declined"},{"secretStatus":"pending","completedAt":"finished"}]);
    let held = stale_ticket(&d);
    assert!(d.visit().is_some());
    d.settings.visible = true;
    assert!(d.visit().is_none());
    assert!(
        d.commands
            .picker
            .checked(d.visit(), &d.config, &d.detail, held)
            .is_none()
    );
    d.render();
    d.settings.visible = false;
    d.render();
    d.press(Key::Enter);
    assert!(d.sent.is_empty() && !d.commands.picker.open());
}

fn transition(d: &mut Driver, events: Vec<Event>, external: bool) -> (bool, bool, Vec<Event>) {
    let mut output = None;
    let _ = d.ctx.run(
        RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            if external {
                ctx.memory_mut(|m| m.request_focus(Id::new("unrelated-editor")));
            }
            let ime = d.commands.begin_keyboard_frame(ctx, d.thread);
            let shortcut = !ime && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma));
            let displaced = d
                .commands
                .picker
                .take_input_barrier(ctx, shortcut || d.settings.visible);
            output.get_or_insert_with(|| (shortcut, displaced, ctx.input(|i| i.events.clone())));
        },
    );
    output.unwrap()
}

#[test]
fn settings_shortcut_wins_without_replaying_enter_space_or_a_selection() {
    for palette in [false, true] {
        let mut d = Driver::new(palette);
        let held = stale_ticket(&d);
        let mut comma = key(Key::Comma);
        if let Event::Key { modifiers, .. } = &mut comma {
            *modifiers = Modifiers::COMMAND;
        }
        let (shortcut, barrier, events) =
            transition(&mut d, vec![comma, key(Key::Enter), key(Key::Space)], false);
        assert!(shortcut && barrier && !d.commands.picker.open());
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Key { pressed: true, .. }))
        );
        assert!(
            d.commands
                .picker
                .checked(d.visit(), &d.config, &d.detail, held)
                .is_none()
        );
        assert!(d.sent.is_empty());
        let (_, again, events) = transition(&mut d, vec![key(Key::Enter)], false);
        assert!(
            !again
                && events.iter().any(|e| matches!(
                    e,
                    Event::Key {
                        key: Key::Enter,
                        ..
                    }
                ))
        );
    }
}

#[test]
fn search_ime_does_not_cross_to_private_input_and_foreign_edits_survive() {
    for external in [false, true] {
        let mut d = Driver::new(true);
        request(&mut d, "secret");
        let edit = vec![
            Event::Ime(ImeEvent::Preedit("ㅎ".into())),
            key(Key::Enter),
            Event::Ime(ImeEvent::Commit("한".into())),
            Event::Text("글".into()),
            Event::Paste("샘플".into()),
        ];
        let (shortcut, barrier, events) = transition(&mut d, edit, external);
        assert!(!shortcut && barrier);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Key { pressed: true, .. }))
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Event::Ime(_) | Event::Text(_) | Event::Paste(_)))
                .count(),
            if external { 4 } else { 0 }
        );
        resolve(&mut d);
        d.render();
        d.press(Key::Enter);
        assert!(d.sent.is_empty() && !d.commands.picker.open());
    }
}
