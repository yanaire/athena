//! Discover the shortcuts that are already active. Nothing here registers,
//! consumes or dispatches a key.
use super::{App, Context, Key, Modifiers, Value, key_id, rows, s, unassigned};
use egui::KeyboardShortcut;
use std::{collections::HashMap, sync::LazyLock};

type Keys = [Option<KeyboardShortcut>; 9];

fn chord(rule: &Value) -> Option<KeyboardShortcut> {
    static KNOWN: LazyLock<HashMap<String, Key>> =
        LazyLock::new(|| Key::ALL.iter().copied().map(|k| (key_id(k), k)).collect());
    let key = *KNOWN.get(s(rule, "key"))?;
    let mac = cfg!(target_os = "macos");
    let platform = rule["modKey"] == true;
    let ctrl = rule["ctrlKey"] == true || (!mac && platform);
    let mac_cmd = rule["metaKey"] == true || (mac && platform);
    let mods = Modifiers {
        ctrl,
        mac_cmd,
        alt: rule["altKey"] == true,
        shift: rule["shiftKey"] == true,
        command: if mac { mac_cmd } else { ctrl },
    };
    // Native clipboard events are not Key presses. Settings and Open folder
    // also intercept their own keys before shortcut_binding runs.
    if (!mac && mac_cmd)
        || matches!(key, Key::Copy | Key::Cut | Key::Paste)
        || (mods.command && matches!(key, Key::C | Key::X | Key::V))
        || (cfg!(target_os = "windows")
            && (key == Key::Insert && (ctrl || mods.shift) || key == Key::Delete && mods.shift))
        || (key == Key::Comma && mods.matches_logically(Modifiers::COMMAND))
        || (key == Key::O && mods.matches_exact(Modifiers::COMMAND) && !(ctrl && mac_cmd))
    {
        return None;
    }
    Some(KeyboardShortcut::new(mods, key))
}

fn effective(
    rules: &[Value],
    held: Modifiers,
    composer: bool,
    requires_modifier: bool,
    applies: impl Fn(&Value) -> bool,
) -> Option<Keys> {
    let mut keys = Keys::default();
    let mut matches_held = false;
    // The most recent effective rule *per command* determines its label.
    // Pick labels before matching the held modifier, not the other way round.
    for rule in rules.iter().rev() {
        let Some([n @ b'1'..=b'9']) = s(rule, "command")
            .strip_prefix("thread.jump.")
            .map(str::as_bytes)
        else {
            continue;
        };
        let slot = &mut keys[usize::from(n - b'1')];
        if slot.is_some() {
            continue;
        }
        let Some(key) = chord(&rule["shortcut"]) else {
            continue;
        };
        let raw = s(&rule["shortcut"], "key");
        let decision = unassigned::resolve(rules, raw, key.modifiers, requires_modifier, &applies);
        if composer
            && key.logical_key == Key::Enter
            && decision.removed.is_some_and(|r| {
                s(r, "command").starts_with("composer.send")
                    || r["command"] == "thread.steerQueuedMessage"
            })
        {
            continue;
        }
        if decision
            .active
            .is_some_and(|winner| std::ptr::eq(winner, rule))
        {
            matches_held |= super::fits(rule, raw, held, requires_modifier);
            *slot = Some(key);
        }
    }
    matches_held.then_some(keys)
}

impl App {
    pub(crate) fn thread_jump_keys(&self, ctx: &Context, held: Modifiers) -> Option<Keys> {
        if self.commands.new_thread.is_some()
            || self.commands.permission_request.is_some()
            || !self.thread_navigation_owns_keys(ctx)
        {
            return None;
        }
        let editing = ctx.wants_keyboard_input();
        let composer = self.commands.composer_focus;
        effective(
            rows(&self.config, "keybindings"),
            held,
            composer,
            composer
                && self
                    .settings
                    .prefs
                    .send_shortcut
                    .requires_modifier(&self.draft.text),
            |condition| self.shortcut_when(condition, editing),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shortcuts_are_selected_before_modifier_matching_and_holes_do_not_shift() {
        let mut rules: Vec<Value> =
            serde_json::from_str(include_str!("../../server/contracts/keybindings.json")).unwrap();
        rules.retain(|b| {
            matches!(
                s(b, "command"),
                "thread.jump.1" | "thread.jump.2" | "thread.jump.3"
            )
        });
        let primary = chord(&rules[0]["shortcut"]).unwrap().modifiers;
        let get = |list: &[Value], m| effective(list, m, false, false, |_| true);
        let mut first = rules[0].clone();
        first["shortcut"]["key"] = json!("j");
        first["shortcut"]["shiftKey"] = json!(true);
        assert!(get(&[rules[0].clone(), first.clone()], primary).is_none());
        let mut disabled = rules[1].clone();
        disabled["whenAst"] = json!({"type":"identifier","name":"false"});
        rules.extend([first.clone(), disabled]);
        let labels = get(&rules, primary).unwrap();
        assert_eq!(
            labels[0],
            Some(KeyboardShortcut::new(primary | Modifiers::SHIFT, Key::J))
        );
        assert_eq!(labels[1], None);
        assert_eq!(labels[2], Some(KeyboardShortcut::new(primary, Key::Num3)));
        first["command"] = json!("other");
        rules.push(first);
        assert!(get(&rules, primary | Modifiers::SHIFT).is_none());
        assert_eq!(
            get(&rules, primary).unwrap()[0].unwrap().logical_key,
            Key::Num1
        );
    }
}
