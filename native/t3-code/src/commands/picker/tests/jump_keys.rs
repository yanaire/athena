use super::*;

// These are the actual desktop predicates used by the checked-in model
// jump rules. Inactive thread rules share the very same physical chords.
pub(super) fn applies(node: &Value) -> bool {
    match s(node, "type") {
        "not" => !applies(&node["node"]),
        "and" => applies(&node["left"]) && applies(&node["right"]),
        _ => node.is_null() || matches!(s(node, "name"), "modelPickerOpen" | "isDesktop"),
    }
}

fn load_bindings(d: &mut Driver) {
    d.config["keybindings"] = serde_json::from_str(include_str!(
        "../../../../server/contracts/keybindings.json"
    ))
    .unwrap();
    d.render();
}

fn chord(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers {
            command: true,
            ctrl: !cfg!(target_os = "macos"),
            mac_cmd: cfg!(target_os = "macos"),
            ..Default::default()
        },
    }
}

fn pick(d: &mut Driver, key: Key, instance: &str, slug: &str) {
    d.frame(vec![chord(key, true)]);
    assert_eq!(d.sent, [(instance.into(), slug.into())]);
    assert!(!d.commands.picker.open());
    assert!(d.starred.is_empty());
}

#[test]
fn jumps_address_filtered_enabled_order_with_account_identity() {
    for toolbar in [true, false] {
        let mut d = Driver::new(!toolbar);
        load_bindings(&mut d);
        d.query("shared");
        assert_eq!(d.matches(), ["expected", "other"]);
        pick(&mut d, Key::Num2, "other", "shared");
    }
    let mut d = long_palette();
    load_bindings(&mut d);
    pick(&mut d, Key::Num9, "codex", "m8");
}

#[test]
fn jumps_follow_rebinding_unassignment_and_exact_last_match() {
    let mut d = Driver::new(true);
    load_bindings(&mut d);
    let bindings = d.config["keybindings"].as_array_mut().unwrap();
    let mut rule = bindings
        .iter()
        .find(|x| x["command"] == "modelPicker.jump.2")
        .unwrap()
        .clone();
    let mut removed = rule.clone();
    removed["whenAst"] = json!({"type":"identifier","name":"false"});
    bindings.push(removed);
    rule["shortcut"]["key"] = json!("j");
    bindings.push(rule.clone());
    let mut other = rule.clone();
    other["command"] = json!("thread.jump.3");
    bindings.push(other);
    for k in [Key::Num2, Key::J, Key::Num9] {
        d.frame(vec![chord(k, true)]);
        d.frame(vec![chord(k, false)]);
        assert!(d.sent.is_empty() && d.commands.picker.open());
    }
    d.config["keybindings"].as_array_mut().unwrap().push(rule);
    d.render();
    pick(&mut d, Key::J, "expected", "shared");
}

#[test]
fn stale_order_repeat_mixed_frame_and_composition_never_activate_a_neighbor() {
    let mut d = Driver::new(true);
    load_bindings(&mut d);
    d.config["providers"].as_array_mut().unwrap().swap(1, 2);
    d.frame(vec![chord(Key::Num2, true)]);
    d.frame(vec![chord(Key::Num2, true)]);
    assert!(d.sent.is_empty());
    d.frame(vec![chord(Key::Num2, false)]);
    d.render();
    pick(&mut d, Key::Num2, "other", "shared");
    for extra in [
        Event::Paste("shared".into()),
        Event::Copy,
        Event::Ime(ImeEvent::Preedit("ㄷ".into())),
        chord(Key::Num1, true),
    ] {
        let mut d = Driver::new(true);
        load_bindings(&mut d);
        d.frame(vec![chord(Key::Num2, true), extra]);
        assert!(d.sent.is_empty() && d.starred.is_empty());
    }
    let mut d = Driver::new(true);
    load_bindings(&mut d);
    d.generation += 1;
    d.frame(vec![chord(Key::Num2, true)]);
    assert!(d.sent.is_empty() && !d.commands.picker.open());
}
