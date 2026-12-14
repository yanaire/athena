//! The sidebar button and chat.new shortcut are destination pickers, not launches,
//! when there are several open projects. Only an explicit choice can write.
use super::{App, Context, Job, Key, Modifiers, PaletteVisit, Panel, Value, rows, s, tr};
use crate::{
    inbox::chrome::paint::project_name,
    settings::Policy,
    theme::{Icon, ThreadDecoration, caption, thread_row},
};
use egui::{Event, Id, PointerButton, Response};
use std::{collections::HashMap, path::Path};

#[derive(PartialEq)]
struct Project {
    id: String,
    label: String,
    stamp: Id,
}

struct Projects {
    choices: Vec<Project>,
    stamp: Id,
    direct: bool,
    sequence: u64,
}

fn projects(visit: &PaletteVisit, config: &Value, shell: &Value) -> Option<Projects> {
    let here = |p: &Value| {
        p.get("environmentId")
            .is_none_or(|id| id == &visit.environment)
    };
    if visit.environment.trim().is_empty()
        || !shell["archivedAt"].is_null()
        || !here(shell)
        || !shell["deletedAt"].is_null()
    {
        return None;
    }
    let sequence = shell["snapshotSequence"].as_u64()?;
    let mut ids = HashMap::new();
    let mut roots = HashMap::new();
    let list = rows(shell, "projects");
    for p in list {
        *ids.entry(s(p, "id")).or_insert(0) += 1;
        *roots.entry(Path::new(s(p, "workspaceRoot"))).or_insert(0) += 1;
    }
    let mut names = HashMap::new();
    let mut open = 0;
    let mut offered = Vec::new();
    for p in list {
        if !p["deletedAt"].is_null() || !p["archivedAt"].is_null() {
            continue;
        }
        let id = s(p, "id");
        let root = s(p, "workspaceRoot");
        // Only an existing, selected temporary project may reuse this route.
        // Creating or opening a different scratch project is a separate command.
        let scratch = p["isScratch"] == true
            || config["scratchWorkspaceRoot"]
                .as_str()
                .filter(|r| !r.is_empty())
                .is_some_and(|r| Path::new(r) == Path::new(root));
        if scratch && id != visit.project {
            continue;
        }
        // An ambiguous second row must not turn a picker click into a launch.
        open += 1;
        if !here(p)
            || id.trim().is_empty()
            || id.trim() != id
            || ids[id] != 1
            || roots[Path::new(root)] != 1
            || !Path::new(root).is_absolute()
            || root.chars().any(char::is_control)
            || Path::new(root)
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            continue;
        }
        let name = if scratch {
            tr("No project", "프로젝트 없음")
        } else {
            project_name(p)
        };
        *names.entry(name).or_insert(0) += 1;
        offered.push((p, name, scratch));
    }
    // Keep shell order within each group, including projects with no threads.
    offered.sort_by_key(|(p, _, _)| (p["id"] != visit.project, p["pinnedAt"].is_null()));
    if offered.first()?.0["id"] != visit.project {
        return None;
    }
    let mut stamp = Id::new((
        visit,
        open,
        crate::locale::is_ko(),
        &config["managedPolicy"],
        &config["settings"]["defaultRuntimeMode"],
        &config["settings"]["defaultModelSelection"],
        &config["settings"]["projectSettingsFolded"],
    ));
    let choices = offered
        .into_iter()
        .map(|(p, name, scratch)| {
            let mut label = name.to_owned();
            if names[name] > 1 {
                label.push_str("   ·   ");
                label.push_str(s(p, "workspaceRoot"));
            }
            if p["id"] == visit.project {
                label = format!("{}   ·   {label}", tr("Current", "현재"));
            }
            let token = Id::new((
                scratch,
                &p["id"],
                &p["workspaceRoot"],
                &p["title"],
                &p["createdAt"],
                &p["updatedAt"],
                &p["pinnedAt"],
                &p["defaultModelSelection"],
                config["settings"]["projectSettingsOverrides"][s(p, "id")]
                    .get("defaultModelSelection"),
                &p["defaultThreadEnvMode"],
            ));
            stamp = stamp.with(token);
            Project {
                id: s(p, "id").into(),
                label,
                stamp: token,
            }
        })
        .collect();
    Some(Projects {
        choices,
        stamp,
        direct: open == 1,
        sequence,
    })
}

// Only one unmodified key or one primary gesture may accept a choice.
// In particular, paste/IME + Enter and held Enter are not confirmations.
#[derive(Copy, Clone, PartialEq)]
enum Input {
    Key(Key),
    Pointer(bool),
    Quiet,
    Ignore,
}

fn input(ctx: &Context) -> Input {
    ctx.input(|i| {
        let mut kind = Input::Quiet;
        for event in &i.events {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    modifiers,
                    ..
                } if *modifiers == Modifiers::NONE || *modifiers == Modifiers::SHIFT => {
                    let click = Input::Pointer(modifiers.shift);
                    if kind != Input::Quiet && kind != click {
                        return Input::Ignore;
                    }
                    kind = click;
                }
                Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if *modifiers == Modifiers::NONE
                    && kind == Input::Quiet
                    && !i.pointer.any_down() =>
                {
                    kind = Input::Key(*key)
                }
                Event::Key { pressed: true, .. }
                | Event::PointerButton { .. }
                | Event::Ime(_)
                | Event::WindowFocused(_)
                | Event::Cut
                | Event::Paste(_)
                | Event::Text(_) => return Input::Ignore,
                _ => {}
            }
        }
        kind
    })
}

// egui retains the widget ID while a pointer is held. Forget the gesture
// on any gap or intervening change, even when the first target returns.
fn picked(r: &Response, stamp: Id, event: Input) -> bool {
    let held = r.is_pointer_button_down_on();
    let clicked = r.clicked_by(PointerButton::Primary);
    if !held && !clicked {
        return r.clicked() && matches!(event, Input::Key(Key::Enter | Key::Space) | Input::Quiet);
    }
    let stamp = stamp.value();
    let key = r.id.with("thread-press");
    let pass = r.ctx.cumulative_pass_nr();
    let prior = r.ctx.data_mut(|d| d.remove_temp::<(u64, u64, bool)>(key));
    let shift = if let Input::Pointer(shift) = event
        && r.ctx.input(|i| i.pointer.primary_pressed())
    {
        shift
    } else if let Some((last, old, shift)) = prior
        && pass == last + 1
        && old == stamp
        && (event == Input::Quiet || event == Input::Pointer(shift))
    {
        shift
    } else {
        return false;
    };
    if held {
        r.ctx.data_mut(|d| d.insert_temp(key, (pass, stamp, shift)));
    }
    clicked
        && r.interact_pointer_pos()
            .is_some_and(|pos| r.interact_rect.contains(pos))
}

enum Pick {
    Open,
    Cancel,
    Select(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    Sidebar(Id),
    Shortcut,
}

impl Anchor {
    // A button must still be present; the shortcut must be redrawn every
    // pass, but is independent of the sidebar's visibility or width.
    fn live(self, seen: u64, now: u64) -> bool {
        seen == now || (self == Self::Shortcut && seen.checked_add(1) == Some(now))
    }
}

// Enter cannot submit the old draft when a second press in this frame
// requests a new conversation. Do not consume text, IME or key releases.
pub(super) fn cancel_mixed(ctx: &Context, opens: impl Fn(Key, Modifiers) -> bool) -> bool {
    let opening = |e: &Event| matches!(e, Event::Key { key, modifiers, pressed: true, .. } if opens(*key, *modifiers));
    ctx.input_mut(|i| {
        if !i.events.iter().any(opening) {
            return false;
        }
        i.events.retain(|e| {
            !opening(e)
                && !matches!(
                    e,
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        ..
                    }
                )
        });
        true
    })
}

pub(super) struct Chooser {
    stamp: Id,
    sequence: u64,
    anchor: Anchor,
    pass: u64,
    seen: u64,
    search: String,
    cursor: usize,
}

impl Chooser {
    fn field(&self) -> Id {
        Id::new(("new-thread-project-search", self.pass))
    }
    fn show(&mut self, ctx: &Context, projects: &[Project], composing: bool) -> Pick {
        let mut choice = Pick::Open;
        let first = self.pass == ctx.cumulative_pass_nr();
        let event = if first || composing {
            Input::Ignore
        } else {
            input(ctx)
        };
        let field = self.field();
        let typing = ctx.memory(|m| m.has_focus(field));
        let modal = egui::Modal::new(Id::new("sidebar-new-thread-in")).show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 56.).clamp(140., 515.));
            ui.strong(tr("New thread in…", "새 대화를 시작할 프로젝트"));
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .id(field)
                    .desired_width(f32::INFINITY)
                    .hint_text(tr("Search projects", "프로젝트 검색")),
            );
            if first || (typing && ctx.input(|i| i.key_pressed(Key::Enter))) {
                edit.request_focus();
            }
            let filter = self.search.trim().to_lowercase();
            let shown = projects
                .iter()
                .enumerate()
                .filter(|(_, p)| p.label.to_lowercase().contains(&filter))
                .collect::<Vec<_>>();
            if edit.changed() {
                self.cursor = 0;
            }
            if shown.is_empty() {
                caption(
                    ui,
                    tr("No matching projects.", "일치하는 프로젝트가 없습니다."),
                );
                return;
            }
            let previous = self.cursor;
            self.cursor = match event {
                Input::Key(Key::ArrowDown) => (self.cursor + 1) % shown.len(),
                Input::Key(Key::ArrowUp) => (self.cursor + shown.len() - 1) % shown.len(),
                _ => self.cursor.min(shown.len() - 1),
            };
            let enter = typing && event == Input::Key(Key::Enter);
            egui::ScrollArea::vertical()
                .max_height((size.y - 150.).clamp(70., 370.))
                .show(ui, |ui| {
                    for (n, (index, p)) in shown.iter().enumerate() {
                        let active = self.cursor == n;
                        let decoration = ThreadDecoration {
                            id: Id::new(("new-thread-project", self.pass, p.stamp)),
                            dot: None,
                            workers: 0,
                            description: &p.label,
                        };
                        let r = thread_row(ui, Icon::Folder, &p.label, active, Some(decoration))
                            .on_hover_text(&p.label);
                        if r.gained_focus() {
                            self.cursor = n;
                            r.scroll_to_me(None);
                        }
                        let visible = ui.clip_rect().contains(r.rect.center());
                        if active
                            && (previous != self.cursor
                                || edit.changed()
                                || first
                                || (enter && !visible))
                        {
                            r.scroll_to_me(None);
                        }
                        if !edit.changed()
                            && visible
                            && event != Input::Pointer(true)
                            && (picked(&r, p.stamp.with((&self.search, self.sequence)), event)
                                || (enter && active))
                        {
                            choice = Pick::Select(*index);
                        }
                    }
                });
        });
        if modal.should_close() {
            return Pick::Cancel;
        }
        choice
    }
}

pub(super) fn palette_activation(ctx: &Context) -> bool {
    matches!(
        input(ctx),
        Input::Key(Key::Enter | Key::Space) | Input::Pointer(false)
    )
}

impl App {
    pub(super) fn palette_project_offer(&self, ctx: &Context) -> Option<Id> {
        if !self.commands.palette
            || self.commands.new_thread.is_some()
            || !self.commands.query.trim().is_empty()
        {
            return None;
        }
        let list = self.thread_destinations(ctx, Anchor::Shortcut)?;
        Some(list.stamp.with(list.sequence))
    }

    pub(super) fn open_palette_projects(&mut self, ctx: &Context, stamp: Id) {
        // palette_window has dismissed the root. Keep its input barrier up
        // through the next pass but never take the single-project fast path.
        self.commands.palette = true;
        if let Some(list) = self.thread_destinations(ctx, Anchor::Shortcut)
            && list.stamp.with(list.sequence) == stamp
        {
            self.choose_thread_project(ctx, list, Anchor::Shortcut);
            ctx.request_repaint();
        } else {
            self.commands.palette = false;
        }
    }

    fn thread_destinations(&self, ctx: &Context, anchor: Anchor) -> Option<Projects> {
        let visit = self.palette_visit();
        let default_mode = self.config["settings"]["defaultRuntimeMode"]
            .as_str()
            .unwrap_or("approval-required");
        // A shortcut does not borrow a sidebar widget or its last frame.
        // Reject keys owned by another workspace, including after opening.
        let blocked = match anchor {
            Anchor::Sidebar(_) => self.hidden,
            Anchor::Shortcut => {
                self.forge.open()
                    || self.tools.panel == Panel::Device
                    || (self.tools.panel != Panel::None && self.commands.maximized)
                    || (self.tools.panel == Panel::Terminal && self.tools.terminals.focused)
                    || (self.tools.panel == Panel::Browser && self.tools.browser.focused)
                    || !self.detail["thread"]["guestShare"].is_null()
                    || matches!(
                        s(&self.detail["thread"]["handoff"], "state"),
                        "pending" | "moving" | "departing" | "departed"
                    )
            }
        };
        // egui reports the previous pass's top layer. Only an actual root
        // palette visit and its first chooser pass may own that layer.
        let from_palette = anchor == Anchor::Shortcut && self.commands.palette;
        let modal = ctx.memory(|m| m.top_modal_layer().map(|layer| layer.id));
        if from_palette {
            if self.archived
                || self.commands.forge_palette
                || self.commands.ime_active()
                || self.commands.palette_visit.as_ref() != Some(&visit)
                || modal != Some(Id::new("command-palette"))
            {
                return None;
            }
        } else if modal.is_some_and(|id| id != Id::new("sidebar-new-thread-in")) {
            return None;
        }
        if blocked
            || self.composer_covered()
            || self.commands.find
            || self.commands.picker.open()
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.stash_open
            || self.rename.is_some()
            || self.outputs_sheet_layout(ctx)
            || self.tools.dirty()
            || self.sending.is_some()
            || self.voice.busy()
            || self.permission_pending()
            || self.awaiting_composer_reply()
            || self.pending_sync
            || self.commands.permission_request.is_some()
            || !ctx.input(|i| i.focused)
            || egui::Popup::is_any_open(ctx)
            || !self.jobs.provider_catalog_ready(visit.clock)
            || Policy::from_config(&self.config).mode_denied(default_mode)
            || [
                Job::Create,
                Job::Access,
                Job::ApplyPermission,
                Job::Handoff,
                Job::Open,
                Job::Focus,
                Job::MoveThread,
                Job::UpdateProject,
                Job::NewProject,
                Job::Rewind,
                Job::Attachment,
                Job::Mutate,
                Job::Send,
                Job::Shell,
                Job::Thread,
                Job::GrantFolder,
                Job::Setup,
                Job::ModeLimits,
                Job::Guest,
            ]
            .into_iter()
            .any(|j| self.jobs.busy(j))
        {
            return None;
        }
        // The archive may omit an active conversation. In that case bind
        // the project itself; never infer one from the first displayed row.
        if self.archived || self.thread.is_empty() {
            let target = crate::app::ThreadTarget {
                env: &visit.environment,
                project: &self.project,
                thread: "",
                generation: self.generation,
                shell: &self.shell,
                detail: &Value::Null,
                row: &Value::Null,
            };
            self.settings.ready_checkout(&target)?;
        } else {
            let active = self.command_target()?;
            self.settings.ready_checkout(&active)?;
            if [active.row, &active.detail["thread"]].iter().any(|row| {
                !row["guestShare"].is_null()
                    || matches!(
                        s(&row["handoff"], "state"),
                        "pending" | "moving" | "departing" | "departed"
                    )
            }) {
                return None;
            }
        }
        let mut list = projects(&visit, &self.config, &self.shell)?;
        list.stamp = list.stamp.with((
            &self.provider,
            &self.model,
            &self.options,
            &self.detail["thread"]["modelSelection"],
        ));
        if anchor == Anchor::Shortcut {
            let thread = &self.detail["thread"];
            list.stamp = list.stamp.with((
                &thread["worktreePath"],
                &thread["runtimeMode"],
                &self.runtime,
                &self.config["keybindings"],
            ));
        }
        Some(list)
    }

    pub(super) fn shortcut_new_thread(&mut self, ctx: &Context) {
        if self.commands.palette
            || self.commands.ime_active()
            || self.commands.new_thread.is_some()
            || ctx.input(|i| i.pointer.any_down())
            || input(ctx) != Input::Quiet
        {
            return;
        }
        let Some(list) = self.thread_destinations(ctx, Anchor::Shortcut) else {
            return;
        };
        if list.direct {
            self.commands.force_local = false;
            self.ordinary_thread(self.project.clone());
        } else {
            self.choose_thread_project(ctx, list, Anchor::Shortcut);
        }
    }

    pub(crate) fn sidebar_new_thread(&mut self, r: &Response) {
        let ctx = &r.ctx;
        let pass = ctx.cumulative_pass_nr();
        if let Some(chooser) = &mut self.commands.new_thread {
            if r.enabled()
                && chooser.anchor == Anchor::Sidebar(r.id)
                && self.commands.permission_request.is_none()
            {
                chooser.seen = pass;
            }
            return;
        }
        if self.commands.palette
            || self.commands.ime_active()
            || (!r.clicked() && !r.is_pointer_button_down_on())
        {
            return;
        }
        let anchor = Anchor::Sidebar(r.id);
        let Some(list) = self.thread_destinations(ctx, anchor) else {
            return;
        };
        let event = input(ctx);
        if !picked(r, list.stamp.with(list.sequence), event) {
            return;
        }
        if list.direct || event == Input::Pointer(true) {
            self.ordinary_thread(self.project.clone());
            return;
        }
        self.choose_thread_project(ctx, list, anchor);
    }

    fn choose_thread_project(&mut self, ctx: &Context, list: Projects, anchor: Anchor) {
        let seen = ctx.cumulative_pass_nr();
        // Sidebar and shortcut render later in this same pass. A submenu
        // replaces the root on the next pass, which must also ignore input.
        let pass = seen.saturating_add(u64::from(self.commands.palette));
        // Share the palette input barrier, not its command search or bindings.
        let chooser = Chooser {
            stamp: list.stamp,
            sequence: list.sequence,
            anchor,
            pass,
            seen,
            search: String::new(),
            cursor: 0,
        };
        ctx.memory_mut(|m| m.request_focus(chooser.field()));
        self.commands.new_thread = Some(chooser);
        self.commands.palette = true;
    }

    pub(super) fn new_thread_window(&mut self, ctx: &Context) {
        let Some(mut chooser) = self.commands.new_thread.take() else {
            return;
        };
        let pass = ctx.cumulative_pass_nr();
        let visible = self.commands.palette && chooser.anchor.live(chooser.seen, pass);
        self.commands.palette = visible && chooser.pass == pass && chooser.seen != pass;
        chooser.seen = pass;
        let list = visible
            .then(|| self.thread_destinations(ctx, chooser.anchor))
            .flatten();
        self.commands.palette = false;
        let field = chooser.field();
        if let Some(list) = list
            && list.stamp == chooser.stamp
            && list.sequence >= chooser.sequence
        {
            chooser.sequence = list.sequence;
            match chooser.show(ctx, &list.choices, self.commands.ime_active()) {
                Pick::Open => {
                    self.commands.palette = true;
                    self.commands.new_thread = Some(chooser);
                    return;
                }
                Pick::Cancel => {}
                Pick::Select(i) => {
                    if let Some(current) = self.thread_destinations(ctx, chooser.anchor)
                        && current.stamp == list.stamp
                        && current.sequence >= list.sequence
                        && let Some(project) = current.choices.get(i)
                        && list.choices.get(i) == Some(project)
                    {
                        if chooser.anchor == Anchor::Shortcut {
                            self.commands.force_local = false;
                        }
                        self.ordinary_thread(project.id.clone());
                    }
                }
            }
        }
        ctx.memory_mut(|m| m.surrender_focus(field));
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(field));
    }
}

pub(super) mod after_send;
#[cfg(test)]
mod tests;
