//! Only the displayed title at open time can tell an untouched edit from
//! an intentional override. Both the shell and detail can refresh meanwhile.
use super::*;
use egui::{Event, Id, Key};

pub(crate) struct Rename {
    env: String,
    project: String,
    thread: String,
    generation: u64,
    original: String,
    draft: String,
    window: Id,
    row_owner: Option<Id>,
    focus: bool,
    #[cfg(test)]
    points: [egui::Pos2; 3],
}

// begin_keyboard_frame already reserves IME confirmation and composition
// cancellation before the window sees key events. Ignore auto-repeats too.
fn pressed(ctx: &Context, key: Key) -> bool {
    ctx.input(|i| {
        i.focused
            && i.events.iter().any(|e| match e {
                Event::Key {
                    key: k,
                    pressed: true,
                    repeat: false,
                    ..
                } => *k == key,
                _ => false,
            })
    })
}

enum Action {
    Keep,
    Close,
    Commit(Value),
}

impl ThreadTarget<'_> {
    fn rename_title(&self) -> Option<&str> {
        self.resolve()?;
        let detail = &self.detail["thread"];
        if [self.row, detail]
            .iter()
            .any(|row| matches!(s(&row["handoff"], "state"), "departing" | "departed"))
        {
            return None;
        }
        detail["title"].as_str()
    }
}

impl Rename {
    fn menu_item(ui: &mut Ui, target: Option<&ThreadTarget<'_>>) -> (egui::Response, Option<Self>) {
        let target = target.filter(|t| t.rename_title().is_some());
        let scope = target.map(|t| (t.env, t.project, t.thread, t.generation));
        let item = ui
            .push_id(("rename", scope), |ui| {
                ui.add_enabled(
                    target.is_some(),
                    egui::Button::new(crate::locale::tr("Rename", "이름 변경")),
                )
            })
            .inner;
        let dialog = target.filter(|_| item.clicked()).and_then(Self::start);
        if dialog.is_some() {
            ui.close();
        }
        (item, dialog)
    }

    fn start(target: &ThreadTarget<'_>) -> Option<Self> {
        let title = target.rename_title()?;
        Some(Self {
            env: target.env.into(),
            project: target.project.into(),
            thread: target.thread.into(),
            generation: target.generation,
            original: title.into(),
            draft: title.into(),
            // Don't reuse an older editor's undo history or held clicks.
            window: Id::new(id()),
            row_owner: None,
            focus: true,
            #[cfg(test)]
            points: Default::default(),
        })
    }

    fn matches(&self, target: &ThreadTarget<'_>) -> bool {
        self.generation == target.generation
            && self.env == target.env
            && self.project == target.project
            && self.thread == target.thread
            && target.rename_title().is_some()
    }

    fn confirm(&self) -> Action {
        let title = self.draft.trim();
        if title.is_empty() {
            Action::Keep
        } else if self.draft == self.original || title == self.original {
            Action::Close
        } else {
            Action::Commit(json!({"type":"thread.metadata.update","title":title}))
        }
    }

    fn show(&mut self, ctx: &Context, target: Option<&ThreadTarget<'_>>) -> Action {
        if !target.is_some_and(|t| self.matches(t)) {
            return Action::Close;
        }
        let mut action = Action::Keep;
        egui::Window::new(crate::locale::tr("Rename thread", "대화 이름 변경"))
            .id(self.window)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0., 0.))
            .show(ctx, |ui| {
                let field = ui.text_edit_singleline(&mut self.draft);
                if std::mem::take(&mut self.focus) {
                    field.request_focus();
                }
                ui.horizontal(|ui| {
                    let cancel = ui.button(crate::locale::tr("Cancel", "취소"));
                    let save = ui.button(crate::locale::tr("Save", "저장"));
                    #[cfg(test)]
                    {
                        self.points = [
                            field.rect.center(),
                            cancel.rect.center(),
                            save.rect.center(),
                        ];
                    }
                    let owned = [&field, &cancel, &save]
                        .iter()
                        .any(|r| r.has_focus() || r.lost_focus());
                    if cancel.clicked() || (owned && pressed(ctx, Key::Escape)) {
                        action = Action::Close;
                    } else if save.clicked() || (field.lost_focus() && pressed(ctx, Key::Enter)) {
                        action = self.confirm();
                    }
                });
            });
        action
    }
}

impl App {
    pub(crate) fn open_row_rename(&mut self) {
        if self.rename.is_none()
            && let Some(owner) = self.row_rename_session()
            && let Some(mut dialog) = self.command_target().as_ref().and_then(Rename::start)
        {
            dialog.row_owner = Some(owner);
            self.rename = Some(dialog);
        }
    }

    pub(super) fn rename_menu(&mut self, ui: &mut Ui) {
        let target = self.command_target().filter(|_| self.rename.is_none());
        if let (_, Some(dialog)) = Rename::menu_item(ui, target.as_ref()) {
            self.rename = Some(dialog);
        }
    }

    // Don't let A → B → A within one batch of replies resurrect a dialog.
    pub(super) fn discard_stale_rename(&mut self) {
        if self.rename.as_ref().is_some_and(|dialog| {
            !self.command_target().is_some_and(|t| dialog.matches(&t))
                || dialog
                    .row_owner
                    .is_some_and(|owner| self.row_rename_session() != Some(owner))
        }) {
            self.rename = None;
        }
    }

    pub(super) fn rename_window(&mut self, ctx: &Context) {
        if let Some(mut dialog) = self.rename.take() {
            // Recheck the row at use, not just during the double-click.
            if dialog
                .row_owner
                .is_some_and(|owner| self.row_rename_session() != Some(owner))
            {
                return;
            }
            match dialog.show(ctx, self.command_target().as_ref()) {
                Action::Keep => self.rename = Some(dialog),
                Action::Close => {}
                Action::Commit(fields) => self.command(Job::Mutate, fields),
            }
        }
    }
}

#[cfg(test)]
mod tests;
