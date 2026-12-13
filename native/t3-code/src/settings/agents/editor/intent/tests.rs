use super::*;

fn row() -> Value {
    json!({"enabled":true, "transport":{"type":"http", "url":""}})
}

fn editor(scope: Scope) -> Editor {
    let mut edit = Editor::new(Some("old"), Some(row()));
    edit.intent.owner = Some(Owner {
        scope,
        opened: 1,
        generation: 7,
        environment: "test".into(),
        project: "p".into(),
    });
    edit
}

#[test]
fn deleted_replaced_or_ambiguous_server_cannot_be_reactivated_by_a_late_snapshot() {
    let settings = json!({"mcpServers":{"old":row()}});
    let list = json!({"mcpServers":[{"name":"old","definedBy":"settings"}]});
    for next in [
        json!({}),
        json!({"mcpServers":false}),
        json!({"mcpServers":{"old":{"enabled":false}}}),
        json!({"mcpServers":{"old":{"transport":{"type":"stdio"}}}}),
    ] {
        let mut edit = editor(Scope::All);
        edit.remove = true;
        edit.intent.pressed = Some(egui::Id::new(1));
        edit.observe(&settings, &next, &list);
        edit.observe(&next, &settings, &list);
        assert!(edit.stale());
        assert!(!edit.remove && edit.intent.pressed.is_none());
    }
    let duplicate = json!({"mcpServers":[{"name":"old","definedBy":"settings"},{"name":"old","definedBy":"settings"}]});
    assert!(!editor(Scope::All).original_present(&duplicate, &settings));
}

#[test]
fn project_flag_cannot_authorize_an_inherited_transport_but_override_is_editable() {
    let settings = json!({"mcpServers":{"old":row()},"projectSettingsOverrides":{"p":{"mcpServers":{"old":{"enabled":false}}}}});
    let mut edit = editor(Scope::Project);
    let list = json!({"mcpServers":[{"name":"old","definedBy":"project"}]});
    assert!(!edit.original_present(&list, &settings));
    let mut current = settings;
    current["projectSettingsOverrides"]["p"]["mcpServers"]["old"] = row();
    assert!(edit.original_present(&list, &current));
    assert!(!edit.original_present(
        &json!({"mcpServers":[{"name":"old","definedBy":"settings"}]}),
        &current
    ));
    edit.remove = true;
    let mut fresh = current.clone();
    fresh["projectSettingsOverrides"]["p"]["mcpServers"]["sibling"] = row();
    edit.observe(&current, &fresh, &list);
    assert!(!edit.stale() && !edit.remove);
}

#[test]
fn rename_checks_source_and_destination_but_removal_only_its_source() {
    let mut edit = editor(Scope::All);
    edit.name = " new ".into();
    for (key, save, remove) in [
        ("mcpServers", true, true),
        ("mcpServers.old", true, true),
        ("mcpServers.new.transport", true, false),
        ("mcpServers.other", false, false),
    ] {
        let config = json!({"managedPolicy":{"lockedSettings":[key]}});
        let policy = Policy::from_config(&config);
        assert_eq!(edit.lock(policy, true).is_some(), save);
        assert_eq!(edit.lock(policy, false).is_some(), remove);
    }
    // A stale "confirming" flag alone can no longer turn Save into Remove.
    edit.remove = true;
    let patch = edit.patch(&Value::Null).unwrap();
    assert!(patch["mcpServers"]["new"].is_object());
}
#[test]
fn mixed_or_refreshed_activation_is_not_consent() {
    use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput};
    for key in [Some(Key::Enter), Some(Key::Space), None] {
        let ctx = Context::default();
        let mut edit = editor(Scope::All);
        let mut pos = Pos2::ZERO;
        for i in 0..4 {
            let mut events = vec![];
            if i >= 2 {
                events.push(Event::PointerMoved(pos));
                events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: i == 2,
                    modifiers: Modifiers::NONE,
                });
            }
            if i == 3 {
                if let Some(key) = key {
                    events.push(Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    });
                } else {
                    edit.retire();
                }
            }
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        edit.begin(ui, (1, 2), true);
                        let save = ui.button("Save");
                        if i == 2 {
                            save.request_focus();
                        }
                        assert!(!edit.intent.clicked(save));
                        let remove = ui.button("Remove");
                        pos = remove.rect.center();
                        assert!(!edit.intent.clicked(remove));
                    });
                },
            );
        }
    }
}
