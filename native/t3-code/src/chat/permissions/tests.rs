use super::*;
use egui::{Context, Event, PointerButton, Pos2};

fn fixture(list: Value) -> Value {
    json!({"providers":[{"instanceId":"codex","supportedRuntimeModes":list}]})
}

#[test]
fn empty_malformed_and_duplicate_providers_never_invent_permissions() {
    for list in [
        Value::Null,
        json!([]),
        json!("full-access"),
        json!(["future"]),
    ] {
        assert!(choices(&fixture(list), "codex", true, |_| None).is_empty());
    }
    for list in [
        json!(["auto", "future"]),
        json!(["full-access", "full-access"]),
        json!(["auto", null]),
    ] {
        let menu = choices(&fixture(list), "codex", true, |_| None);
        assert_eq!(menu.len(), 1);
        assert!(menu[0].denial.is_some());
    }
    let mut data = fixture(json!(MODES));
    assert!(choices(&data, "missing", true, |_| None).is_empty());
    let other = data["providers"][0].clone();
    data["providers"].as_array_mut().unwrap().push(other);
    assert!(choices(&data, "codex", true, |_| None).is_empty());
}

#[test]
fn choice_intersects_supported_organization_and_account_limits() {
    let mut data = fixture(json!(["full-access", "auto", "approval-required"]));
    data["managedPolicy"] =
        json!({"organization":"Sample","lockedSettings":[],"limits":{"maxRuntimeMode":"auto"}});
    let denied = |m: &str| (m == "auto").then_some("account limit");
    let result = choices(&data, "codex", true, denied);
    assert_eq!(
        result.iter().map(|c| c.mode).collect::<Vec<_>>(),
        ["approval-required", "auto", "full-access"]
    );
    assert_eq!(result[0].denial, None);
    assert_eq!(result[1].denial, Some("account limit"));
    assert!(result[2].denial.is_some());
    assert!(
        choices(&data, "codex", false, denied)
            .iter()
            .all(|c| c.denial.is_some())
    );
}

fn key(key: Key, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    }
}
fn pointer(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn frame(ctx: &Context, menu: &Menu, events: Vec<Event>, opening: bool) -> Option<&'static str> {
    let mut choice = None;
    let _ = ctx.run(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                choice = menu.strip(ui, opening, true);
            });
        },
    );
    choice
}
fn menu() -> Menu {
    Menu {
        current: MODES[0].to_owned(),
        items: choices(&fixture(json!(MODES)), "codex", true, |mode| {
            (mode == MODES[1]).then_some("disabled")
        }),
        owner: Id::new("owner"),
    }
}
#[test]
fn keyboard_navigation_only_previews_until_explicit_confirmation() {
    let ctx = Context::default();
    let menu = menu();
    assert_eq!(frame(&ctx, &menu, vec![], true), None);
    assert_eq!(frame(&ctx, &menu, vec![], false), None);
    assert_eq!(
        frame(&ctx, &menu, vec![key(Key::ArrowRight, false)], false),
        None
    );
    assert_eq!(frame(&ctx, &menu, vec![], false), None);
    assert_eq!(
        frame(&ctx, &menu, vec![key(Key::Enter, false)], false),
        Some("auto")
    );
    assert_eq!(frame(&ctx, &menu, vec![key(Key::Enter, true)], false), None);
    assert_eq!(
        frame(
            &ctx,
            &menu,
            vec![Event::Ime(egui::ImeEvent::Enabled), key(Key::Space, false)],
            false
        ),
        None
    );
    assert_eq!(menu.current, MODES[0]);
}
#[test]
fn releases_never_apply_to_a_changed_owner_or_locked_choice() {
    for (x, change, expected) in [
        (237., false, Some("full-access")),
        (237., true, None),
        (110., false, None),
    ] {
        let ctx = Context::default();
        let mut menu = menu();
        let pos = egui::pos2(x, 41.);
        assert_eq!(frame(&ctx, &menu, vec![], false), None);
        assert_eq!(
            frame(
                &ctx,
                &menu,
                vec![Event::PointerMoved(pos), pointer(pos, true)],
                false
            ),
            None
        );
        if change {
            menu.owner = Id::new("other visit");
        }
        assert_eq!(
            frame(&ctx, &menu, vec![pointer(pos, false)], false),
            expected
        );
    }
}
