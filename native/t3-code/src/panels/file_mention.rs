//! File Browser row actions use only local references. The immutable
//! listing owns its rows. Recheck the selected index at frame end, and
//! never open a file, upload or send as a side effect of a menu action.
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
    copy: Choice,
    add: Option<Insertion>,
    path: Option<Choice>,
    pending: Option<(Context, Option<Action>)>,
}

struct Insertion {
    // Only an owner and a live editor ID. No draft fingerprint or text.
    target: (Id, Id),
    seen: Option<u64>,
    button: Choice,
}
enum Action {
    Copy,
    FullPath,
    Add,
}

#[derive(Default)]
struct Choice {
    prior: Option<(Id, Rect)>,
    focused: bool,
    held: bool,
}
impl Choice {
    fn show(&mut self, ui: &mut Ui, label: &str, initial: bool) -> bool {
        let ctx = ui.ctx().clone();
        let r = ui.button(label);
        // The popup's initial sizing pass is not a visible action.
        let visible = r.enabled() && ui.is_visible() && ui.clip_rect().contains_rect(r.rect);
        if initial && self.prior.is_none() && visible {
            r.request_focus();
        }
        let same = visible && self.prior == Some((r.id, r.rect));
        let action = gesture(&ctx, r.rect, self.held);
        let activate = same
            && match action {
                Some(Gesture::Release) => r.clicked_by(PointerButton::Primary),
                Some(Gesture::Key) => self.focused && r.has_focus() && r.clicked(),
                _ => false,
            };
        self.prior = visible.then_some((r.id, r.rect));
        self.held = same && action == Some(Gesture::Hold) && r.is_pointer_button_down_on();
        self.focused = r.has_focus();

        activate
    }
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
    if !file_matches::valid_entry(row) || entries.iter().filter(|e| e["path"] == path).count() != 1
    {
        return None;
    }
    App::file_mention(path)
}

// Match the project's host, not this renderer. This is a clipboard
// spelling only: no canonicalization, decoding or filesystem operation.
// Reject dot segments, UNC/device prefixes and mixed separators.
fn host_path(folder: &str, relative: &str) -> Option<String> {
    if folder.len() > 4096 || !App::valid_mention_path(relative) {
        return None;
    }
    if let Some(rest) = folder.strip_prefix('/') {
        if !rest.is_empty() && !App::valid_mention_path(rest.strip_suffix('/').unwrap_or(rest)) {
            return None;
        }
        return Some(format!(
            "{}/{relative}",
            folder.strip_suffix('/').unwrap_or(folder)
        ));
    }
    let [drive, b':', b'\\', ..] = folder.as_bytes() else {
        return None;
    };
    if !drive.is_ascii_alphabetic() || folder.contains('/') {
        return None;
    }
    let base = &folder[3..];
    let tail = base.strip_suffix('\\').unwrap_or(base).replace('\\', "/");
    if !base.is_empty() && !App::valid_mention_path(&tail) {
        return None;
    }
    if tail
        .split('/')
        .chain(relative.split('/'))
        .any(|piece| piece.ends_with('.') || piece.contains(['<', '>', '"', '|', '?', '*']))
    {
        return None;
    }
    let root = folder.strip_suffix('\\').unwrap_or(folder);
    Some(format!("{root}\\{}", relative.replace('/', "\\")))
}

impl App {
    fn selected_full_path(&self, index: usize) -> Option<String> {
        let path = s(rows(&self.tools.files, "entries").get(index)?, "path");
        host_path(&self.cwd(), path)
    }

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

    fn empty_mention_target(&self, ctx: &Context) -> Option<(Id, Id)> {
        if !self.draft.text.is_empty()
            || !self.draft.attachments.is_empty()
            || self.jobs.busy(super::Job::Attachment)
            || self.jobs.busy(super::Job::Mutate)
        {
            return None;
        }
        let owner = self.edit_visit()?;
        let id = crate::commands::composer_id(&self.thread);
        let field = ctx.read_response(id)?;
        (field.enabled() && field.interact_rect.is_positive()).then_some((owner, id))
    }

    // The side panel draws before the composer. A previous response in
    // egui memory is not evidence that this editor was still on screen.
    pub(crate) fn observe_mention_editor(&mut self, r: &Response) {
        if let Some(menu) = &mut self.tools.file_mention
            && let Some(add) = &mut menu.add
            && menu.pass == r.ctx.cumulative_pass_nr()
            && r.id == add.target.1
            && r.enabled()
            && r.interact_rect.is_positive()
            && !r.changed()
        {
            add.seen = Some(menu.pass);
        }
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
                copy: Choice::default(),
                path: self.selected_full_path(index).map(|_| Choice::default()),
                add: self.empty_mention_target(ctx).map(|target| Insertion {
                    target,
                    seen: None,
                    button: Choice::default(),
                }),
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
        m.pass = pass;
        Popup::new(m.popup, ctx.clone(), m.at, ui.layer_id())
            .open_memory(None)
            .show(|ui| {
                let copy = m
                    .copy
                    .show(ui, crate::locale::tr("Copy mention", "멘션 복사"), true);
                let insert = m.add.as_mut().is_some_and(|add| {
                    add.button
                        .show(ui, crate::locale::tr("Add to chat", "채팅에 추가"), false)
                });
                // Keep the focus default on the relative mention. Copying a
                // full host path is a separate, explicitly named action.
                let path = m.path.as_mut().is_some_and(|b| {
                    b.show(
                        ui,
                        crate::locale::tr("Copy full path", "전체 경로 복사"),
                        false,
                    )
                });
                let action = match (copy, insert, path) {
                    (true, false, false) => Some(Action::Copy),
                    (false, true, false) => Some(Action::Add),
                    (false, false, true) => Some(Action::FullPath),
                    _ => None,
                };
                let close = action.is_some();
                m.pending = Some((ctx.clone(), action));
                if close {
                    ui.close();
                }
            });
    }

    pub(super) fn finish_mention(&mut self) {
        let Some(mut m) = self.tools.file_mention.take() else {
            return;
        };
        let Some((ctx, action)) = m.pending.take() else {
            return;
        };
        if m.pass == ctx.cumulative_pass_nr()
            && self.mention_scope(&ctx, Some(m.popup)) == Some(m.scope)
            && m.add.as_ref().is_none_or(|add| {
                add.seen == Some(m.pass) && self.empty_mention_target(&ctx) == Some(add.target)
            })
        {
            if action.is_none() && Popup::is_id_open(&ctx, m.popup) {
                self.tools.file_mention = Some(m);
                return;
            }
            if let Some(action) = action
                && ctx.output(|o| o.commands.is_empty())
                && let Some(link) = mention(rows(&self.tools.files, "entries"), m.index)
            {
                match action {
                    Action::Copy => ctx.copy_text(link),
                    Action::FullPath => {
                        if m.path.is_some()
                            && let Some(path) = self.selected_full_path(m.index)
                        {
                            ctx.copy_text(path);
                        }
                    }
                    Action::Add if m.add.is_some() => self.place_menu_mention(&ctx, link),
                    Action::Add => (),
                }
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
    fn full_path_is_literal_and_uses_the_host_separator() {
        for (base, relative, want) in [
            ("/", "a.rs", "/a.rs"),
            ("/work tree", "src/한 [1].rs", "/work tree/src/한 [1].rs"),
            ("/work tree/", "C#/a%20.cs", "/work tree/C#/a%20.cs"),
            (r"C:\", "a.rs", r"C:\a.rs"),
            (r"d:\source\repo", "src/sub", r"d:\source\repo\src\sub"),
            (
                r"d:\source\repo\",
                "src/한 [1].rs",
                r"d:\source\repo\src\한 [1].rs",
            ),
        ] {
            assert_eq!(host_path(base, relative).as_deref(), Some(want));
        }
    }
    #[test]
    fn ambiguous_roots_and_unusable_relative_paths_are_not_copyable() {
        for root in [
            "",
            ".",
            "~",
            "project",
            "/a/../b",
            "/a/.",
            "///host",
            "//",
            "/a//",
            "/a\nb",
            "/a�",
            "/a\u{202e}b",
            r"\\host\share",
            r"\\?\c:\src",
            r"X:src",
            r"C:/dir",
            r"C:\one/two",
            r"C:\a\..",
            r"D:\\",
            r"Z:\x|y",
        ] {
            assert!(host_path(root, "a.rs").is_none(), "{root:?}");
        }
        for relative in [
            "",
            ".",
            "..",
            "../file",
            "/host",
            "d:/x",
            "broken�",
            "a\u{feff}b",
            "a\nb",
            r"a\b",
        ] {
            assert!(host_path("/work", relative).is_none());
            assert!(host_path(r"D:\work", relative).is_none());
        }
    }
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
