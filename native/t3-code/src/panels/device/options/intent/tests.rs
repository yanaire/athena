use super::*;

fn row(label: &str) -> Value {
    json!({"id":"demo","label":label,"kind":"ssh"})
}
fn existing() -> Editor {
    Editor::new(Some(&row("before")), "ssh")
}

#[test]
fn removal_cannot_follow_a_deleted_replaced_or_reused_id() {
    let before = json!({"deviceHosts":[row("before")]});
    for next in [
        json!({"deviceHosts":[]}),
        json!({"deviceHosts":[row("after")]}),
        json!({"deviceHosts":[row("before"),row("before")]}),
        json!({"deviceHosts":[row("before")],"easDeviceHosts":[{"id":"demo","kind":"eas"}]}),
        json!({"deviceHosts":"bad"}),
    ] {
        let mut editor = existing();
        editor.remove = true;
        editor.intent.pressed = Some(egui::Id::new(1));
        editor.observe(&before, &next);
        editor.observe(&next, &before);
        assert!(editor.intent.stale);
        assert!(!editor.remove);
        assert!(editor.intent.pressed.is_none());
    }
}

#[test]
fn reorder_cancels_confirmation_but_preserves_the_current_edit_and_latest_neighbors() {
    let before = json!({"deviceHosts":[row("before"),{"id":"demo2","label":"old"}]});
    let next = json!({"deviceHosts":[{"id":"demo2","label":"updated"},row("before")]});
    let mut editor = existing();
    editor.host["label"] = json!("edited");
    editor.remove = true;
    editor.observe(&before, &next);
    assert!(!editor.intent.stale);
    assert!(!editor.remove);
    assert_eq!(
        editor.patch(&next),
        json!({"deviceHosts":[{"id":"demo2","label":"updated"},row("edited")]})
    );
}

#[test]
fn same_config_refresh_drops_pointer_even_if_the_same_button_is_still_visible() {
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput};

    let ctx = Context::default();
    let mut editor = existing();
    let config = json!({"settings":{"deviceHosts":[row("before")]}});
    let mut center = Pos2::ZERO;
    let mut draw = |editor: &mut Editor, pressed: Option<bool>| {
        let events = pressed
            .map(|pressed| {
                vec![
                    Event::PointerMoved(center),
                    Event::PointerButton {
                        pos: center,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]
            })
            .unwrap_or_default();
        let mut accepted = false;
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.begin(ui, &config, 0, (3, 4), true);
                    let response = ui.button("Save");
                    center = response.rect.center();
                    accepted |= editor.clicked(response);
                });
            },
        );
        accepted
    };
    assert!(!draw(&mut editor, None));
    assert!(!draw(&mut editor, Some(true)));
    editor.observe(&config["settings"], &config["settings"]);
    assert!(!draw(&mut editor, None));
    assert!(!draw(&mut editor, Some(false)));
    assert!(!draw(&mut editor, Some(true)));
    assert!(draw(&mut editor, Some(false)));
}
#[test]
fn a_pointer_action_and_a_different_focused_button_cannot_authorize_each_other() {
    use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput};
    for key in [Key::Enter, Key::Space] {
        let ctx = Context::default();
        let mut editor = existing();
        let config = json!({"settings":{"deviceHosts":[row("before")]}});
        let mut remove = Pos2::ZERO;
        for pass in 0..3 {
            let events = if pass == 0 {
                vec![]
            } else {
                let mut events = vec![
                    Event::PointerMoved(remove),
                    Event::PointerButton {
                        pos: remove,
                        button: PointerButton::Primary,
                        pressed: pass == 1,
                        modifiers: Modifiers::NONE,
                    },
                ];
                if pass == 2 {
                    events.push(Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    });
                }
                events
            };
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        editor.begin(ui, &config, 0, (3, 4), true);
                        let save = ui.button("Save");
                        if pass == 1 {
                            save.request_focus();
                        }
                        assert!(!editor.clicked(save));
                        let delete = ui.button("Remove");
                        remove = delete.rect.center();
                        assert!(!editor.clicked(delete));
                    });
                },
            );
        }
    }
}
