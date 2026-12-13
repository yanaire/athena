//! Desktop ModelPickerContent: the first effective shortcut wins for each
//! command. A missing binding leaves an empty slot, not a shifted model list.
use super::*;
use std::sync::LazyLock;

pub(super) type Labels = [Option<String>; 9];

pub(super) fn index(command: &str) -> Option<usize> {
    let [n @ b'1'..=b'9'] = command.strip_prefix("modelPicker.jump.")?.as_bytes() else {
        return None;
    };
    Some((n - b'1') as usize)
}

pub(super) fn labels(config: &Value, applies: impl Fn(&Value) -> bool) -> Labels {
    static KNOWN: LazyLock<HashSet<String>> =
        LazyLock::new(|| Key::ALL.iter().copied().map(key_id).collect());
    let mut result = Labels::default();
    let rules = rows(config, "keybindings");
    let mac = cfg!(target_os = "macos");
    for rule in rules.iter().rev() {
        let command = s(rule, "command");
        let Some(slot) = index(command) else { continue };
        if result[slot].is_some() {
            continue;
        }
        let shortcut = &rule["shortcut"];
        let key = s(shortcut, "key");
        if !KNOWN.contains(key) {
            continue;
        }
        let platform = shortcut["modKey"] == true;
        let ctrl = shortcut["ctrlKey"] == true || !mac && platform;
        let mac_cmd = shortcut["metaKey"] == true || mac && platform;
        let mods = Modifiers {
            ctrl,
            mac_cmd,
            shift: shortcut["shiftKey"] == true,
            alt: shortcut["altKey"] == true,
            command: if mac { mac_cmd } else { ctrl },
        };
        if unassigned::resolve(rules, key, mods, false, &applies)
            .active
            .is_some_and(|winner| s(winner, "command") == command)
        {
            result[slot] = Some(shortcut_label(key, mods, mac));
        }
    }
    result
}

fn shortcut_label(key: &str, mods: Modifiers, mac: bool) -> String {
    let mut label = String::new();
    for (on, symbol, name) in [
        (mods.ctrl, "⌃", "Ctrl+"),
        (mods.alt, "⌥", "Alt+"),
        (mods.shift, "⇧", "Shift+"),
        (mods.mac_cmd, "⌘", "Meta+"),
    ] {
        if on {
            label.push_str(if mac { symbol } else { name });
        }
    }
    let title = match key {
        " " => "Space",
        "escape" => "Esc",
        "arrowleft" => "Left",
        "arrowright" => "Right",
        "arrowup" => "Up",
        "arrowdown" => "Down",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        _ => {
            let mut chars = key.chars();
            if let Some(first) = chars.next() {
                label.extend(first.to_uppercase());
            }
            chars.as_str()
        }
    };
    label.push_str(title);
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_chord_format_on_both_platforms() {
        let m = Modifiers {
            ctrl: true,
            alt: true,
            shift: true,
            mac_cmd: true,
            command: true,
        };
        assert_eq!(shortcut_label("j", m, true), "⌃⌥⇧⌘J");
        assert_eq!(shortcut_label("j", m, false), "Ctrl+Alt+Shift+Meta+J");
        assert_eq!(shortcut_label(" ", Modifiers::NONE, true), "Space");
        assert_eq!(shortcut_label("arrowleft", Modifiers::NONE, false), "Left");
        for id in [
            "modelPicker.jump.0",
            "modelPicker.jump.10",
            "modelPicker.jump.01",
            "thread.jump.1",
        ] {
            assert_eq!(index(id), None);
        }
    }

    #[test]
    fn removed_competing_and_reassigned_bindings_keep_their_row_numbers() {
        let mut rules: Vec<Value> =
            serde_json::from_str(include_str!("../../../server/contracts/keybindings.json"))
                .unwrap();
        let mut second = rules
            .iter()
            .find(|x| x["command"] == "modelPicker.jump.2")
            .unwrap()
            .clone();
        second["whenAst"] = json!({"type":"identifier","name":"false"});
        rules.push(second.clone());
        let active = |w: &Value| w["name"] != "false" && w["name"] != "terminalFocus";
        let initial = labels(&json!({"keybindings":rules}), active);
        let prefix = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        assert_eq!(initial[0], Some(format!("{prefix}1")));
        assert_eq!(initial[1], None);
        assert_eq!(initial[2], Some(format!("{prefix}3")));
        second["shortcut"]["key"] = json!("j");
        second["whenAst"] = Value::Null;
        rules.push(second.clone());
        let mut conflict = second.clone();
        conflict["command"] = json!("modelPicker.nextProvider");
        rules.push(conflict.clone());
        assert_eq!(labels(&json!({"keybindings":rules}), active)[1], None);
        rules.push(second);
        conflict["whenAst"] = json!({"name":"terminalFocus"});
        rules.push(conflict);
        assert_eq!(
            labels(&json!({"keybindings":rules}), active)[1],
            Some(format!("{prefix}J"))
        );
    }
}
