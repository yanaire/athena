use super::*;

fn chord(k: Key, pressed: bool) -> Event {
    Event::Key {
        key: k,
        physical_key: Some(k),
        pressed,
        repeat: false,
        modifiers: Modifiers {
            shift: true,
            command: true,
            ctrl: !cfg!(target_os = "macos"),
            mac_cmd: cfg!(target_os = "macos"),
            ..Default::default()
        },
    }
}

impl Driver {
    fn cycling() -> Self {
        let mut d = Self::new(true);
        d.config["keybindings"] = serde_json::from_str(include_str!(
            "../../../../server/contracts/keybindings.json"
        ))
        .unwrap();
        d
    }
    fn step(&mut self, key: Key) {
        self.frame(vec![chord(key, true)]);
        self.frame(vec![chord(key, false)]);
        self.render();
        assert!(self.sent.is_empty());
    }
    fn scope(&self) -> &str {
        let s = self.commands.picker.search.as_ref().expect("open");
        match &s.scope {
            Scope::All => "all",
            Scope::Favorites => "favorites",
            Scope::Instance(id, _) => id,
        }
    }
}

#[test]
fn cycles_eligible_instances_once_in_rail_order_and_wraps_from_either_entry() {
    for pointer in [false, true] {
        let mut d = Driver::cycling();
        d.config["providers"][0]["models"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"slug":"extra","name":"Extra"}));
        if pointer {
            d.trigger();
        }
        let before = d.config.clone();
        assert_eq!(d.scope(), if pointer { "codex" } else { "all" });
        d.step(if pointer {
            Key::ArrowUp
        } else {
            Key::ArrowDown
        });
        assert_eq!(d.scope(), "favorites");
        assert!(d.matches().is_empty());
        for next in ["codex", "expected", "other", "favorites"] {
            d.step(Key::ArrowDown);
            assert_eq!(d.scope(), next);
            if next == "codex" {
                assert_eq!(d.highlight(), ("first", true));
            }
        }
        d.browse(tr("All", "전체"));
        for previous in ["other", "expected", "codex", "favorites", "other"] {
            d.step(Key::ArrowUp);
            assert_eq!(d.scope(), previous);
        }
        assert_eq!(d.config, before);
        assert!(d.sent.is_empty());
    }
}

#[test]
fn resets_search_and_returns_focus_without_committing_any_neighbor() {
    let mut d = Driver::cycling();
    d.trigger();
    let field = d.ctx.memory(|m| m.focused()).unwrap();
    d.query("other");
    assert_eq!(d.matches(), ["other"]);
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "expected");
    assert_eq!(d.matches(), ["expected"]);
    assert!(d.commands.picker.search.as_ref().unwrap().query.is_empty());
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.press(Key::ArrowLeft);
    assert_ne!(d.ctx.memory(|m| m.focused()), Some(field));
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "other");
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.query("does-not-exist");
    assert!(d.matches().is_empty());
    d.step(Key::ArrowUp);
    assert_eq!(d.matches(), ["expected"]);
    assert!(d.sent.is_empty());
    // A later independent Enter still targets exactly the displayed pair.
    d.press(Key::Enter);
    assert_eq!(d.sent, [("expected".into(), "shared".into())]);
}

#[test]
fn last_applicable_binding_wins_without_hardcoded_keys() {
    let mut d = Driver::cycling();
    d.trigger();
    let rules = d.config["keybindings"].as_array_mut().unwrap();
    let mut replacement = rules
        .iter()
        .find(|v| v["command"] == "modelPicker.nextProvider")
        .unwrap()
        .clone();
    replacement["shortcut"]["key"] = json!("pagedown");
    rules.push(replacement);
    let mut blocker = rules
        .iter()
        .find(|v| v["command"] == "modelPicker.nextProvider")
        .unwrap()
        .clone();
    blocker["command"] = json!("thread.pin");
    blocker["whenAst"]["name"] = json!("terminalFocus");
    rules.push(blocker);
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "expected");
    d.config["keybindings"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap()["whenAst"]["name"] = json!("modelPickerOpen");
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "expected");
    d.step(Key::PageDown);
    assert_eq!(d.scope(), "other");
    d.config["keybindings"] = json!([]);
    d.step(Key::PageDown);
    d.step(Key::ArrowUp);
    assert_eq!(d.scope(), "other");
}

#[test]
fn keyboard_repeats_composition_and_mixed_events_are_not_provider_commands() {
    let mut d = Driver::cycling();
    d.trigger();
    let down = || chord(Key::ArrowDown, true);
    let up = || chord(Key::ArrowDown, false);
    d.frame(vec![down()]);
    assert_eq!(d.scope(), "expected");
    d.frame(vec![down()]);
    d.frame(vec![up()]);
    assert_eq!(d.scope(), "expected");
    d.frame(vec![down(), key(Key::Enter)]);
    d.frame(vec![up()]);
    assert_eq!(d.scope(), "expected");
    assert!(d.sent.is_empty());
    d.frame(vec![Event::Text("oth".into()), down()]);
    d.frame(vec![up()]);
    assert_eq!(d.scope(), "expected");
    assert_eq!(d.matches(), ["other"]);
    d.frame(vec![Event::Ime(ImeEvent::Preedit("연".into())), down()]);
    d.frame(vec![up()]);
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "expected");
    d.frame(vec![down(), Event::Ime(ImeEvent::Commit("연".into()))]);
    d.frame(vec![up()]);
    assert_eq!(d.scope(), "expected");
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "other");
}

#[test]
fn unfocused_window_foreign_control_and_closed_picker_do_not_claim_the_chord() {
    let mut d = Driver::cycling();
    d.trigger();
    d.frame_with_focus(vec![chord(Key::ArrowDown, true)], false);
    d.frame(vec![chord(Key::ArrowDown, false)]);
    assert_eq!(d.scope(), "codex");
    d.ctx
        .memory_mut(|m| m.request_focus(Id::new("another modal")));
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "codex");
    d.press(Key::Escape);
    d.render();
    assert!(!d.commands.picker.open());
    d.frame(vec![chord(Key::ArrowDown, true)]);
    assert!(d.ctx.input(|i| i.key_pressed(Key::ArrowDown)));
    assert!(!d.commands.picker.open());
    assert!(d.sent.is_empty());
}

#[test]
fn cycling_uses_only_visible_eligible_accounts_and_never_bypasses_a_stale_visit() {
    for reason in [
        "disabled",
        "unavailable",
        "hidden",
        "unauthenticated",
        "project",
    ] {
        let mut d = Driver::cycling();
        match reason {
            "disabled" => d.config["providers"][1]["enabled"] = json!(false),
            "unavailable" => d.config["providers"][1]["models"][0]["isUnavailable"] = json!(true),
            "hidden" => {
                d.config["settings"]["providerModelPreferences"]["expected"]["hiddenModels"] =
                    json!(["shared"])
            }
            "unauthenticated" => {
                d.config["providers"][1]["auth"]["status"] = json!("unauthenticated")
            }
            _ => {
                d.config["settings"]["projectSettingsOverrides"]["p"]["providerInstances"]["expected"]
                    ["enabled"] = json!(false)
            }
        }
        d.trigger();
        d.step(Key::ArrowDown);
        assert_eq!(d.scope(), "other", "{reason}");
    }
    for reason in [
        "generation",
        "catalog",
        "permission",
        "profile",
        "active",
        "policy",
        "deleted",
    ] {
        let mut d = Driver::cycling();
        d.trigger();
        d.step(Key::ArrowDown);
        assert_eq!(d.scope(), "expected");
        d.query("other");
        match reason {
            "generation" => d.generation += 1,
            "catalog" => d.clock.0 += 1,
            "permission" => d.clock.1 += 1,
            "profile" => {
                d.config["providers"][1]["auth"] =
                    json!({"status":"authenticated","source":"changed"})
            }
            "active" => d.config["providers"][0]["enabled"] = json!(false),
            "policy" => {
                d.config["managedPolicy"] = json!({"organization":"Lab","lockedSettings":[],"limits":{"clients":["remote"]}})
            }
            _ => d.config["providers"][2]["enabled"] = json!(false),
        }
        d.step(Key::ArrowUp);
        assert!(!d.commands.picker.open(), "{reason}");
    }
}

mod transfer_cases;
