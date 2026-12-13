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
                ui.add_enabled(target.is_some(), egui::Button::new("이름 변경"))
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
        egui::Window::new("대화 이름 변경")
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
                    let cancel = ui.button("취소");
                    let save = ui.button("저장");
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
    fn rename_target(&self) -> Option<ThreadTarget<'_>> {
        if self.archived || self.jobs.busy(Job::Handoff) || self.jobs.busy(Job::MoveThread) {
            return None;
        }
        Some(ThreadTarget {
            env: s(&self.config["environment"], "environmentId"),
            project: &self.project,
            thread: &self.thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row: rows(&self.shell, "threads")
                .iter()
                .find(|r| r["id"] == self.thread)?,
        })
    }

    pub(super) fn rename_menu(&mut self, ui: &mut Ui) {
        let target = self.rename_target().filter(|_| self.rename.is_none());
        if let (_, Some(dialog)) = Rename::menu_item(ui, target.as_ref()) {
            self.rename = Some(dialog);
        }
    }

    // Don't let A → B → A within one batch of replies resurrect a dialog.
    pub(super) fn discard_stale_rename(&mut self) {
        if self
            .rename
            .as_ref()
            .is_some_and(|dialog| !self.rename_target().is_some_and(|t| dialog.matches(&t)))
        {
            self.rename = None;
        }
    }

    pub(super) fn rename_window(&mut self, ctx: &Context) {
        if let Some(mut dialog) = self.rename.take() {
            match dialog.show(ctx, self.rename_target().as_ref()) {
                Action::Keep => self.rename = Some(dialog),
                Action::Close => {}
                Action::Commit(fields) => self.command(Job::Mutate, fields),
            }
        }
    }
}

#[cfg(test)]
mod tests;
