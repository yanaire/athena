//! A secondary send must not turn an explicit Steer/Replace into the primary
//! action. This only vetoes a key; it never substitutes or issues a command.
use super::{App, Context, Key, Modifiers, rows, tr, unassigned};
use egui::Event;

#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Alternate,
    Removed,
}

fn alternate(d: &unassigned::Decision<'_>, key: Key) -> Option<Intent> {
    let matches = |r: &serde_json::Value| r["command"] == "composer.sendAlternate";
    if key == Key::Enter && d.removed.is_some_and(matches) {
        Some(Intent::Removed)
    } else {
        d.active.is_some_and(matches).then_some(Intent::Alternate)
    }
}

fn intent(
    app: &App,
    key: Key,
    mods: Modifiers,
    requires_modifier: bool,
    editable: bool,
) -> Option<Intent> {
    let d = app.shortcut_binding(key, mods, requires_modifier, editable);
    if let Some(found) = alternate(&d, key) {
        return Some(found);
    }
    // A non-Mac Ctrl+Enter can match the empty-composer queue shortcut
    // because shortcut_when only saw the text. Never promote a lower rule:
    // use the attachment-aware resolution for a veto only.
    if cfg!(target_os = "macos")
        || requires_modifier
        || key != Key::Enter
        || !mods.ctrl
        || mods.mac_cmd
        || mods.alt
        || mods.shift
        || !app.draft.text.is_empty()
        || app.draft.attachments.is_empty()
        || !d.active.or(d.removed).is_some_and(|r| {
            r["command"] == "thread.steerQueuedMessage"
                && !app.when_with_empty(&r["whenAst"], editable, false)
        })
    {
        return None;
    }
    let masked = unassigned::resolve(
        rows(&app.config, "keybindings"),
        "enter",
        mods,
        false,
        |when| app.when_with_empty(when, editable, false),
    );
    alternate(&masked, key)
}

fn consume(ctx: &Context, key: Key, mods: Modifiers) {
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(e, Event::Key { key: k, modifiers, pressed: true, .. }
                if *k == key && *modifiers == mods)
        });
    });
}

pub(super) fn guard(
    app: &mut App,
    ctx: &Context,
    events: &mut Vec<(Key, Modifiers, bool)>,
    requires_modifier: bool,
    editable: bool,
) {
    if !app.commands.composer_focus
        || !rows(&app.detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null())
    {
        return;
    }
    let targets = app.queue.targets_active();
    let count = events.len();
    let mixed = count != 1
        || ctx.input(|i| {
            !i.focused
                || i.pointer.any_down()
                || !i.raw.dropped_files.is_empty()
                || i.raw.events.iter().any(|e| {
                    !matches!(
                        e,
                        Event::Key { .. } | Event::MouseMoved(_) | Event::PointerMoved(_)
                    )
                })
        });
    if !mixed && !targets && app.draft.attachments.is_empty() {
        return;
    }
    let mut explain = false;
    events.retain(|&(key, mods, repeat)| {
        let Some(action) = intent(app, key, mods, requires_modifier, editable) else {
            return true;
        };
        if !mixed && !targets && action == Intent::Alternate {
            return true;
        }
        explain |= action == Intent::Alternate && targets && !mixed && !repeat;
        consume(ctx, key, mods);
        false
    });
    // One unsafe shortcut paired with an otherwise unbound primary Enter
    // in the same pass must not still trigger the action through TextEdit.
    if targets
        && count == 2
        && !requires_modifier
        && let [(Key::Enter, mods, _)] = events.as_slice()
        && *mods == Modifiers::NONE
        && app
            .shortcut_binding(Key::Enter, *mods, false, editable)
            .active
            .is_none()
    {
        consume(ctx, Key::Enter, *mods);
        events.clear();
    }
    if explain && app.error.is_none() && app.can_send_draft() {
        app.error = Some(
            tr(
                "To queue this message, select Queue next, then send.",
                "대기열로 보내려면 ‘다음 순서에 실행’을 선택한 뒤 전송하세요.",
            )
            .into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respect_winners_and_do_not_resurrect_an_unassigned_enter() {
        let send = serde_json::json!({"command":"composer.sendAlternate"});
        let other = serde_json::json!({"command":"composer.sendBackground"});
        let mut d = unassigned::Decision {
            active: Some(&other),
            removed: None,
        };
        assert!(alternate(&d, Key::Enter).is_none());
        d.active = Some(&send);
        assert!(alternate(&d, Key::B) == Some(Intent::Alternate));
        d.active = None;
        d.removed = Some(&send);
        assert!(alternate(&d, Key::Enter) == Some(Intent::Removed));
        assert!(alternate(&d, Key::B).is_none());
    }

    #[test]
    fn consuming_the_exact_press_leaves_releases_and_other_chords() {
        let key = |modifiers, pressed| Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            modifiers,
            pressed,
            repeat: false,
        };
        let mods = Modifiers::COMMAND;
        let original = vec![
            key(mods, true),
            key(mods, false),
            key(mods | Modifiers::ALT, true),
            key(Modifiers::NONE, true),
        ];
        let ctx = Context::default();
        let _ = ctx.run(
            egui::RawInput {
                events: original,
                ..Default::default()
            },
            |ctx| {
                let before = ctx.input(|i| i.events.clone());
                consume(ctx, Key::Enter, mods);
                ctx.input(|i| assert_eq!(i.events, before[1..]));
            },
        );
    }
}
