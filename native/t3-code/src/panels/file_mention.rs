//! File Browser > Copy mention is a local reference, never a file read,
//! upload, absolute path, or edit. The immutable listing owns its rows.
//! Keep only the index while the popup is open; recheck at frame end.
use super::{
    App,
    file_copy::{Gesture, gesture},
    file_matches, rows, s,
};
use egui::{Context, Event, Id, Key, PointerButton, Popup, Pos2, Rect, Response, Ui};
use serde_json::Value;

pub(super) struct Menu {
    index: usize,
    scope: Id,
    popup: Id,
    at: Pos2,
    pass: u64,
    prior: Option<(Id, Rect)>,
    focused: bool,
    held: bool,
    pending: Option<(Context, bool)>,
}

// A right click may open a menu, never issue the clipboard command.
pub(super) fn requested(row: &Response) -> Option<Pos2> {
    if !row.enabled() || !row.clicked_by(PointerButton::Secondary) {
        return None;
    }
    row.ctx.input(|i| {
        let mut pressed = false;
        let mut at = None;
        for e in &i.raw.events {
            match e {
                Event::PointerMoved(_) => (),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: down,
                    modifiers,
                } if modifiers.is_none() && at.is_none() && row.interact_rect.contains(*pos) => {
                    if *down {
                        if pressed {
                            return None;
                        }
                        pressed = true;
                    } else {
                        at = Some(*pos);
                    }
                }
                _ => return None,
            }
        }
        at
    })
}

fn mention(entries: &[Value], index: usize) -> Option<String> {
    let row = entries.get(index)?;
    let path = s(row, "path");
    if !file_matches::valid_entry(row)
        || path.contains('\u{fffd}')
        || entries.iter().filter(|e| e["path"] == path).count() != 1
    {
        return None;
    }
    App::file_mention(path)
}

impl App {
    // Keep the menu's own activation/dismissal keys out of global bindings.
    pub(crate) fn mention_key(&self, ctx: &Context) -> bool {
        self.tools.file_mention.as_ref().is_some_and(|m| {
            Popup::is_id_open(ctx, m.popup)
                && ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Key {
                                pressed: true,
                                key: Key::Enter | Key::Space | Key::Escape,
                                ..
                            }
                        )
                    })
                })
        })
    }

    fn mention_scope(&self, ctx: &Context, popup: Option<Id>) -> Option<Id> {
        if !self.owns_file_rows()
            || self.tools.opening.is_some()
            || self.tools.saving.is_some()
            || self.tools.dirty()
            || self.file_copy_blocked(ctx, popup)
        {
            return None;
        }
        Some(
            self.path_owner()?
                .with((ctx.viewport_id(), self.tools.file_listing.as_ref()?.serial)),
        )
    }

    pub(super) fn mention_menu(&mut self, ui: &Ui, request: Option<(usize, Pos2)>) {
        let ctx = ui.ctx();
        let pass = ctx.cumulative_pass_nr();
        if let Some((index, at)) = request
            && let Some(scope) = self.mention_scope(ctx, None)
            && mention(rows(&self.tools.files, "entries"), index).is_some()
        {
            let popup = scope.with(("project-copy-mention", pass, index));
            Popup::open_id(ctx, popup);
            self.tools.file_mention = Some(Menu {
                scope,
                index,
                at,
                popup,
                pass,
                prior: None,
                focused: false,
                held: false,
                pending: None,
            });
        }
        let Some(m) = self.tools.file_mention.as_ref() else {
            return;
        };
        if !ui.is_enabled()
            || (m.pass != pass && m.pass.checked_add(1) != Some(pass))
            || !Popup::is_id_open(ctx, m.popup)
            || self.mention_scope(ctx, Some(m.popup)) != Some(m.scope)
        {
            Popup::close_id(ctx, m.popup);
            self.tools.file_mention = None;
            return;
        }

        let m = self.tools.file_mention.as_mut().unwrap();
        let opening = m.prior.is_none();
        m.pass = pass;
        Popup::new(m.popup, ctx.clone(), m.at, ui.layer_id())
            .open_memory(None)
            .show(|ui| {
                let r = ui.button(crate::locale::tr("Copy mention", "멘션 복사"));
                // The popup's initial sizing pass is not a visible action.
                let visible =
                    r.enabled() && ui.is_visible() && ui.clip_rect().contains_rect(r.rect);
                if opening && visible {
                    r.request_focus();
                }
                let same = visible && m.prior == Some((r.id, r.rect));
                let action = gesture(ctx, r.rect, m.held);
                let copy = same
                    && match action {
                        Some(Gesture::Release) => r.clicked_by(PointerButton::Primary),
                        Some(Gesture::Key) => m.focused && r.has_focus() && r.clicked(),
                        _ => false,
                    };
                m.prior = visible.then_some((r.id, r.rect));
                m.held = same && action == Some(Gesture::Hold) && r.is_pointer_button_down_on();
                m.focused = r.has_focus();
                m.pending = Some((ctx.clone(), copy));
                if copy {
                    ui.close();
                }
            });
    }

    pub(super) fn finish_mention(&mut self) {
        let Some(mut m) = self.tools.file_mention.take() else {
            return;
        };
        let Some((ctx, copy)) = m.pending.take() else {
            return;
        };
        if m.pass == ctx.cumulative_pass_nr()
            && self.mention_scope(&ctx, Some(m.popup)) == Some(m.scope)
        {
            if !copy && Popup::is_id_open(&ctx, m.popup) {
                self.tools.file_mention = Some(m);
                return;
            }
            if copy
                && ctx.output(|o| o.commands.is_empty())
                && let Some(link) = mention(rows(&self.tools.files, "entries"), m.index)
            {
                ctx.copy_text(link);
            }
        }
        Popup::close_id(&ctx, m.popup);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn the_menu_serializes_workspace_relative_rows_like_the_at_picker() {
        let rows = json!([{"kind":"directory","path":"src"},{"kind":"file","path":"src/main.rs"},{"kind":"file","path":"docs/한 [1].rs"}]);
        let rows = rows.as_array().unwrap();
        assert_eq!(mention(rows, 0).as_deref(), Some("[src](./src)"));
        assert_eq!(mention(rows, 1).as_deref(), Some("[main.rs](src/main.rs)"));
        assert_eq!(
            mention(rows, 2).as_deref(),
            Some("[한 &#91;1&#93;.rs](docs/%ED%95%9C%20%5B1%5D.rs)")
        );
    }
    #[test]
    fn ambiguous_rows_and_lossy_or_unsafe_destinations_have_no_action() {
        for path in [
            "",
            "/host",
            "..",
            "a/../file",
            "./a",
            "C:/x",
            "a\nb",
            "a\\b",
            "folder/�",
            "https://example.invalid",
        ] {
            assert!(mention(&[json!({"path":path,"kind":"file"})], 0).is_none());
        }
        let file = json!({"kind":"file","path":"a.rs"});
        assert!(mention(&[file.clone(), file], 1).is_none());
        assert!(mention(&[json!({"path":"a.rs","kind":"unknown"})], 0).is_none());
        assert!(mention(&[], 1).is_none());
    }
}
