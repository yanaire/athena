//! Offline click and keyboard recorders only. Even an allowed star returns
//! data, never a write, provider invocation, or model-selection ticket.
use super::*;

fn driver() -> Driver {
    let mut d = Driver::new(true);
    d.allow_favorites = true;
    d.render();
    d
}

fn star(d: &Driver, instance: &str) -> (Id, Pos2) {
    let picker = &d.commands.picker;
    let index = picker.points.iter().position(|p| p.0 == instance).unwrap();
    let (id, rect) = picker.stars[index];
    assert!(rect.is_positive());
    (id, rect.center())
}

fn desired(provider: &str, favorite: bool) -> FavoriteIntent {
    FavoriteIntent {
        provider: provider.to_owned(),
        model: "shared".to_owned(),
        favorite,
    }
}

fn untouched(d: &Driver) {
    assert!(d.sent.is_empty());
    assert!(d.starred.is_empty());
}

#[test]
fn stars_are_read_only_without_a_grant_and_clicks_are_not_model_choices() {
    let mut d = Driver::new(false);
    let before = d.config.clone();
    let (_, p) = star(&d, "expected");
    d.click(p);
    d.render();
    untouched(&d);
    assert!(d.commands.picker.open());
    d.allow_favorites = true;
    d.render();
    d.click(star(&d, "expected").1);
    d.render();
    assert_eq!(d.starred, [desired("expected", true)]);
    assert_eq!(before, d.config);
    assert!(d.sent.is_empty() && d.commands.picker.open());

    d.config["settings"]["favorites"] = json!([{"provider":"expected","model":"shared"}]);
    d.render();
    d.click(star(&d, "other").1);
    d.render();
    d.click(star(&d, "expected").1);
    d.render();
    assert_eq!(
        d.starred,
        [
            desired("expected", true),
            desired("other", true),
            desired("expected", false)
        ]
    );
    assert!(d.sent.is_empty() && d.commands.picker.open());
    d.click(d.expected());
    assert_eq!(d.sent, [("expected".into(), "shared".into())]);
    assert_eq!(d.starred.len(), 3);
}

#[test]
fn focused_star_owns_its_activation_and_does_not_forward_to_the_highlight() {
    for k in [Key::Space, Key::Enter] {
        let mut d = driver();
        let (id, _) = star(&d, "expected");
        for _ in 0..12 {
            d.press(Key::Tab);
            if d.ctx.memory(|m| m.has_focus(id)) {
                break;
            }
        }
        assert!(d.ctx.memory(|m| m.has_focus(id)));
        let mut modified = key(k);
        if let Event::Key { modifiers, .. } = &mut modified {
            *modifiers = Modifiers::SHIFT;
        }
        d.frame(vec![modified]);
        d.frame(vec![key(k)]); // held
        let mut up = key(k);
        if let Event::Key { pressed, .. } = &mut up {
            *pressed = false;
        }
        d.frame(vec![up]);
        d.frame(vec![Event::Ime(ImeEvent::Commit("한".into())), key(k)]);
        d.frame(vec![Event::Key {
            key: k,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        untouched(&d);
        d.frame(vec![key(k)]);
        assert!(!d.ctx.input(|i| i.key_pressed(k)));
        assert_eq!(d.starred, [desired("expected", true)]);
        assert!(d.sent.is_empty() && d.commands.picker.open());
    }
}

#[test]
fn held_star_cannot_cross_an_unavailable_row_permission_visit_or_saved_state() {
    for case in [
        "permit",
        "locked",
        "duplicate",
        "duplicate-slug",
        "hidden",
        "malformed",
        "profile",
        "reordered",
        "environment",
        "other-env",
        "generation",
        "access",
        "approval",
        "secret",
        "departing",
        "already-saved",
        "removed",
        "settings",
        "resize",
    ] {
        let mut d = driver();
        let (_, p) = star(&d, "expected");
        let before = d.config.clone();
        d.mouse(p, true);
        match case {
            "permit" => d.allow_favorites = false,
            "locked" => {
                d.config["managedPolicy"] =
                    json!({"organization":"demo","lockedSettings":["favorites.0"]})
            }
            "duplicate" => d.config["providers"][2] = d.config["providers"][1].clone(),
            "duplicate-slug" => {
                d.config["providers"][1]["models"] = json!([{"slug":"shared"},{"slug":"shared"}])
            }
            "hidden" => {
                d.config["settings"]["providerModelPreferences"]["expected"]["hiddenModels"] =
                    json!(["shared"])
            }
            "malformed" => d.config["settings"]["favorites"] = json!({"invalid":true}),
            "profile" => {
                d.config["settings"]["providerInstances"]["expected"]["config"] =
                    json!({"changed":true})
            }
            "reordered" => d.reverse(),
            "environment" => d.config["environment"]["environmentId"] = json!("other"),
            "other-env" => d.config["providers"][1]["environmentId"] = json!("other"),
            "generation" => d.generation += 1,
            "access" => d.clock.1 += 1,
            "approval" => {
                d.detail["runtimeRequests"] = json!([{"kind":"approval","status":"pending"}])
            }
            "secret" => d.detail["turnItems"] = json!([{"secretStatus":"pending"}]),
            "departing" => d.detail["thread"]["handoff"]["state"] = json!("departing"),
            "already-saved" => {
                d.config["settings"]["favorites"] =
                    json!([{"provider":"expected","model":"shared"}])
            }
            "removed" => {
                d.config["providers"].as_array_mut().unwrap().remove(1);
            }
            "settings" => d.settings.visible = true,
            "resize" => d.screen = vec2(460., 284.),
            _ => unreachable!(),
        }
        d.render();
        if !matches!(case, "reordered" | "resize") {
            // A→B→A during a held click must not restore its authority.
            d.config = before;
            d.allow_favorites = true;
            d.render();
        }
        d.mouse(p, false);
        d.render();
        assert!(d.starred.is_empty() && d.sent.is_empty(), "{case}");
    }
}

#[test]
fn direct_confirmation_rechecks_the_live_grant_and_the_exact_account() {
    let mut d = driver();
    let item = items(&d.config, "p")
        .into_iter()
        .find(|i| i.key.instance == "expected")
        .unwrap();
    let key = item.key;
    let epoch = d.commands.picker.epoch;
    let finish = |d: &Driver, permit| {
        d.commands.picker.checked_favorite(
            d.visit(),
            &d.config,
            &d.detail,
            permit,
            star::Request {
                choice: Ticket(epoch, key.clone()),
                favorite: true,
            },
        )
    };
    assert_eq!(finish(&d, true), Some(desired("expected", true)));
    assert!(finish(&d, false).is_none());
    d.config["managedPolicy"] = json!({"organization":"demo","lockedSettings":["favorites"]});
    assert!(finish(&d, true).is_none());
    d.config.as_object_mut().unwrap().remove("managedPolicy");
    d.config["settings"]["favorites"] = json!([{"provider":"expected","model":"shared"}]);
    assert!(finish(&d, true).is_none());
    d.config["settings"]["favorites"] = json!([]);
    d.config["providers"][1]["auth"] = json!({"status":"authenticated","changed":true});
    assert!(finish(&d, true).is_none());
    untouched(&d);
}

#[test]
fn held_click_between_star_and_name_never_activates_the_other_control() {
    for width in [460., 1024.] {
        let mut d = driver();
        d.screen = vec2(width, 440.);
        d.render();
        let (_, star_pos) = star(&d, "expected");
        let body = d.expected();
        assert!(star_pos.x > body.x && star_pos.x < width);
        d.mouse(star_pos, true);
        d.mouse(body, false);
        d.mouse(body, true);
        d.mouse(star_pos, false);
        untouched(&d);
        d.click(star_pos);
        assert_eq!(d.starred, [desired("expected", true)]);
        assert!(d.sent.is_empty());
    }
}

#[test]
fn an_existing_chat_with_a_provider_barrier_prevents_starring_another_account() {
    let mut d = driver();
    d.detail = json!({"thread":{"id":"thread-a","projectId":"p","providerInstanceId":"codex","activeProviderThreadId":null,
        "modelSelection":{"instanceId":"codex","model":"first","options":{}}},
        "runs":[{"id":"r","threadId":"thread-a","providerInstanceId":"codex","status":"completed","providerThreadId":null}],
        "providerThreads":[],"providerSessions":[]});
    d.shell["threads"][0] = d.detail["thread"].clone();
    d.shell["threads"][0]["activeRunId"] = Value::Null;
    d.shell["threads"][0]["latestRunId"] = json!("r");
    d.shell["threads"][0]["status"] = json!("completed");
    d.render();
    d.commands.picker.start();
    d.render();
    assert!(
        d.visit()
            .unwrap()
            .entries(&d.config)
            .iter()
            .any(|row| row.key.instance == "expected" && row.barrier == Barrier::Instance)
    );
    d.click(star(&d, "expected").1);
    untouched(&d);
}

#[test]
fn mixed_enter_and_star_release_do_not_pick_a_model_or_create_a_double_action() {
    for allow in [true, false] {
        let mut d = driver();
        d.allow_favorites = allow;
        d.render();
        let (_, pos) = star(&d, "expected");
        d.mouse(pos, true);
        d.frame(vec![
            key(Key::Enter),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]);
        assert!(!d.ctx.input(|i| i.key_pressed(Key::Enter)));
        d.render();
        untouched(&d);
        assert!(d.commands.picker.open());
    }
}
