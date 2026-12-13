//! Inline presentation of the current checkout. Reading this card never
//! starts a job. Actions go through the same App entry points as the toolbar.
use super::*;
use crate::panels::Panel;
use egui::{Id, pos2};
use std::path::Path;

mod paint_rows;
pub(super) mod shortcut;

const WIDTH: f32 = 280.;
const GAP: f32 = 12.;
const CLEARANCE: f32 = 32.;
const PAD: f32 = 48.;

fn fits(rect: Rect) -> bool {
    // threadDetailsCardLayout.ts: 640pt minimum content, 160pt minimum card.
    rect.width() >= PAD + 640. + CLEARANCE + WIDTH + GAP && rect.height() >= 160. + 2. * GAP
}

// chatCanvasLayout.ts: keep the lane centered on the entire canvas until
// the card would overlap it, then move only as far left as necessary.
fn canvas_width(canvas: Rect, ordinary_lane: Rect) -> f32 {
    let right = canvas.width() - WIDTH - GAP - CLEARANCE;
    let width = ordinary_lane.width().min(right - PAD);
    let left = ((canvas.width() - width) / 2.).min(right - width).max(PAD);
    (2. * left + width).min(canvas.width())
}

#[derive(Clone, Copy)]
pub(crate) struct Toggle {
    key: Id,
    pub(super) open: bool,
}

impl Toggle {
    pub(super) fn for_thread(ctx: &Context, key: Id) -> Self {
        Self {
            key,
            open: ctx.data(|d| d.get_temp(key).unwrap_or(true)),
        }
    }

    fn flip(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(self.key, !self.open));
    }

    pub(super) fn menu(self, ui: &mut Ui) {
        let name = if self.open {
            tr("Hide thread details", "대화 세부정보 숨기기")
        } else {
            tr("Show thread details", "대화 세부정보 표시")
        };
        let toggle = ui
            .push_id(("toggle-inline", self.key), |ui| ui.button(name))
            .inner;
        if toggle.clicked() && row_release_is_valid(&toggle) {
            self.flip(ui.ctx());
            ui.close();
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Action {
    Files,
    Editor,
    Scripts,
    Branch,
    Commit,
    Changes,
}

struct Git<'a> {
    branch: &'a str,
    changes: String,
    can_commit: bool,
}

impl<'a> Git<'a> {
    fn read(git: &'a Value, env: &str, root: &str) -> Option<Self> {
        let tree = &git["workingTree"];
        if git["isRepo"] != true
            || root.trim().is_empty()
            || git.get("environmentId").is_some_and(|id| id != env)
            || tree.get("rootPath").is_some_and(|p| {
                !p.as_str()
                    .is_some_and(|dir| !dir.trim().is_empty() && Path::new(root).starts_with(dir))
            })
        {
            return None;
        }
        let name = s(git, "refName").trim();
        let branch = if name.is_empty()
            || name == env
            || name.starts_with(['/', '~', '.'])
            || name.contains([':', '\\'])
            || name.chars().any(char::is_control)
        {
            tr("Branch", "브랜치")
        } else {
            name
        };
        let changes = match (tree["insertions"].as_u64(), tree["deletions"].as_u64()) {
            (Some(plus), Some(minus)) => format!("+{plus} -{minus}"),
            _ => String::new(),
        };
        Some(Self {
            branch,
            changes,
            // Staged changes can have zero net insertions and deletions.
            can_commit: tree["filesOmitted"] != true
                && git["hasWorkingTreeChanges"] != false
                && rows(tree, "files")
                    .iter()
                    .any(|file| !s(file, "path").trim().is_empty()),
        })
    }
}

struct Card<'a> {
    visit: Id,
    environment: &'a str,
    portable: bool,
    editor: bool,
    scripts: bool,
    enabled: bool,
    git: Option<Git<'a>>,
}

impl App {
    fn details_owner(&self) -> Option<Id> {
        if self.tools.panel != Panel::None || self.commands.maximized || self.forge.open() {
            return None;
        }
        let target = self.command_target()?;
        self.settings.ready_checkout(&target)?;
        Some(Id::new((
            "inline-thread-details",
            target.env,
            target.project,
            target.thread,
        )))
    }

    pub(crate) fn details_toggle(&self, ui: &Ui) -> Option<Toggle> {
        let mut canvas = ui.ctx().available_rect();
        canvas.min.y = ui.max_rect().bottom();
        fits(canvas).then_some(())?;
        Some(Toggle::for_thread(ui.ctx(), self.details_owner()?))
    }

    fn inline_card(&self, ctx: &Context, canvas: Rect) -> Option<Card<'_>> {
        fits(canvas).then_some(())?;
        let owner = self.details_owner()?;
        if !Toggle::for_thread(ctx, owner).open {
            return None;
        }
        let (environment, portable) = card::environment(&self.config);
        let editor = &self.settings.prefs.editor;
        let root = self.review_root();
        let git = (!self.resolving_repository())
            .then(|| {
                Git::read(
                    &self.git,
                    s(&self.config["environment"], "environmentId"),
                    &root,
                )
            })
            .flatten();
        let project = self.project_row();
        let enabled = !self.tools.dirty()
            && !self.settings.visible
            && !self.resolving_repository()
            && self.sending.is_none()
            && ![
                Job::Send,
                Job::Rewind,
                Job::Mutate,
                Job::UpdateProject,
                Job::NewProject,
                Job::GrantFolder,
                Job::ImportHistory,
                Job::Settings,
                Job::Create,
                Job::Open,
                Job::Setup,
                Job::Commit,
                Job::Branches,
                Job::ChangeRepo,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job));
        Some(Card {
            visit: owner.with((
                self.generation,
                s(project, "workspaceRoot"),
                s(&self.detail["thread"], "worktreePath"),
                root,
                editor,
                s(&self.git, "refName"),
                s(&self.git["workingTree"], "filesDigest"),
            )),
            environment,
            portable,
            editor: !editor.trim().is_empty()
                && editor != "file-manager"
                && rows(&self.config, "availableEditors")
                    .iter()
                    .any(|id| id == editor.as_str()),
            scripts: !rows(project, "scripts").is_empty(),
            enabled,
            git,
        })
    }

    pub(crate) fn chat_canvas(&mut self, ui: &mut Ui) {
        let canvas = ui.available_rect_before_wrap();
        let mut ordinary = None;
        if let Some(card) = self.inline_card(ui.ctx(), canvas) {
            let lane = self
                .settings
                .prefs
                .chat_width
                .lane(canvas, ui.ctx().content_rect().width());
            let clicked = card.draw(ui, canvas);
            ordinary = Some(lane);
            match clicked {
                Some(Action::Files) => self.toggle_panel(Panel::Files),
                Some(Action::Editor) => self.open_editor(),
                Some(Action::Scripts) => self.open_settings(1),
                Some(Action::Branch) => self.show_branches(),
                Some(Action::Commit) => self.open_commit(),
                Some(Action::Changes) => self.toggle_panel(Panel::Diff),
                None => {}
            }
        }
        self.chat(&mut chat_child(ui, canvas, ordinary));
    }
}

fn chat_child(ui: &mut Ui, canvas: Rect, ordinary: Option<Rect>) -> Ui {
    let mut bounds = canvas;
    let mut clip = ui.clip_rect();
    if let Some(lane) = ordinary {
        bounds.max.x = bounds.left() + canvas_width(canvas, lane);
        clip.max.x = clip.max.x.min(canvas.right() - WIDTH - GAP);
    }
    // CentralPanel has already made its full width the minimum. Always
    // use the same child so resizing or hiding the card cannot change
    // composer and scroll ids. Exclude the card from chat hit testing.
    let mut chat = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("chat-canvas")
            .max_rect(bounds),
    );
    chat.set_clip_rect(clip);
    chat
}

#[cfg(test)]
mod tests;
