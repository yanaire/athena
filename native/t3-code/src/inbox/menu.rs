//! Pin and Archive operate on the *menu's* row, not necessarily the editor.
//! Never dispatch a search hit by id alone, or reinterpret a held click.
use super::*;
use crate::app::ThreadTarget;
use egui::{Event, Id, Key};

#[derive(Default)]
pub(super) struct Guard {
    profile: Option<Id>,
    issued: Option<Id>,
    received: Option<(Id, u64)>,
    open: Option<(u64, u64, Id)>,
}

impl Guard {
    pub(super) fn search_changed(&mut self, query: &str) {
        self.received = None;
        self.issued = self.profile.map(|v| v.with(query.trim()));
    }
}

#[derive(Default)]
pub(super) struct Choices {
    opened: u64,
    pub(super) pin: bool,
    pub(super) archive: bool,
}

impl Choices {
    pub(super) fn clicked(&self, ui: &mut Ui, enabled: bool, caption: &str) -> bool {
        let r = ui
            .push_id(("organize", self.opened, caption), |ui| {
                ui.add_enabled(enabled, egui::Button::new(caption))
            })
            .inner;
        enabled
            && r.clicked()
            && row_release_is_valid(&r)
            && self.opened < ui.ctx().cumulative_pass_nr()
    }
}

pub(super) fn unique<'a>(source: &'a Value, id: &str) -> Option<&'a Value> {
    let mut matches = rows(source, "threads").iter().filter(|t| t["id"] == id);
    let thread = matches.next()?;
    matches.next().is_none().then_some(thread)
}

fn no_prompt(app: &App, key: &str) -> bool {
    [&app.config["settings"], &app.saved["preferences"]]
        .iter()
        .all(|v| v.get(key).is_none_or(|b| b == false))
}

// The raw list still contains a key consumed by another widget earlier in
// this pass. A release paired with Enter is not an independent menu intent.
pub(super) fn single_input(ctx: &Context) -> bool {
    ctx.input(|i| {
        let (mut key, mut down, mut up) = (None, None, None);
        let mut space = false;
        for event in &i.raw.events {
            match event {
                Event::Key {
                    key: k,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if key.is_none()
                    && (!matches!(k, Key::Enter | Key::Space) || modifiers.is_none()) =>
                {
                    key = Some(*k)
                }
                // egui-winit may also emit the key's printable character.
                Event::Text(s) if s == " " && !space => space = true,
                Event::PointerButton {
                    button,
                    pressed: true,
                    ..
                } if down.is_none() && up.is_none() => down = Some(*button),
                Event::PointerButton {
                    button,
                    pressed: false,
                    ..
                } if up.is_none() => up = Some(*button),
                Event::PointerButton { .. }
                | Event::Key { pressed: true, .. }
                | Event::WindowFocused(_)
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Cut
                | Event::Copy
                | Event::Ime(_) => return false,
                _ => {}
            }
        }
        i.focused
            && (!space || key == Some(Key::Space))
            && (key.is_none() || (down.is_none() && up.is_none() && !i.pointer.any_down()))
            && (down.is_none() || up.is_none() || down == up)
    })
}

impl App {
    fn inbox_profile(&self) -> Id {
        Id::new((
            self.generation,
            self.jobs.provider_clock(),
            s(&self.config["environment"], "environmentId"),
            &self.project,
            &self.thread,
        ))
    }

    pub(super) fn prepare_inbox_menu(&mut self) {
        self.inbox.menu.profile = Some(self.inbox_profile());
    }

    // Called only after existing serial / generation / archive rejection.
    pub(crate) fn receive_inbox_search(&mut self, serial: u64, data: Value) {
        let owner = self.inbox_profile().with(self.query.trim());
        let guard = &mut self.inbox.menu;
        guard.received = guard.issued.take().map(|key| (key, serial));
        let accepted = guard
            .received
            .filter(|(id, _)| *id == owner)
            .map(|(_, n)| n);
        self.remember_search_reply(accepted);
        self.results = data;
    }

    pub(super) fn inbox_choices(&self, ctx: &Context, row: &Value) -> Option<(Id, Choices)> {
        if self.hidden
            || self.pending_sync
            || !self.settings.thread_snapshot_ready()
            || !self.jobs.provider_catalog_ready(self.jobs.provider_clock())
            || self.composer_covered()
            || self.permission_pending()
            || self.sending.is_some()
            || self.voice.busy()
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.ime_active()
            || self.commands.find
            || self.rename.is_some()
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.forge.open()
            || self.stash_open
            || self.outputs_sheet_layout(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || !single_input(ctx)
            || [
                Job::Shell,
                Job::Thread,
                Job::Search,
                Job::Mutate,
                Job::MoveThread,
                Job::Handoff,
                Job::Open,
                Job::Focus,
                Job::Rewind,
                Job::Create,
                Job::NewProject,
                Job::UpdateProject,
                Job::GrantFolder,
                Job::Access,
                Job::ApplyPermission,
                Job::Send,
                Job::Attachment,
                Job::Guest,
                Job::Setup,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
        {
            return None;
        }
        let thread = s(row, "id");
        let project = s(row, "projectId");
        let env = s(&self.config["environment"], "environmentId");
        let revision = self.shell["snapshotSequence"].as_u64()?;
        let scope = ThreadTarget {
            env,
            project,
            thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row,
        };
        let root = scope.resolve_project()?;
        let stamp = |v: &Value| v.is_null() || v.as_str().is_some_and(|s| !s.trim().is_empty());
        if thread.is_empty()
            || thread != thread.trim()
            || project != project.trim()
            || unique(&self.shell, thread)? != row
            || !listed(row)
            || row.get("environmentId").is_some_and(|id| id != env)
            || !row["deletedAt"].is_null()
            || !row["guestShare"].is_null()
            || !row["handoff"].is_null()
            || !row["pendingRuntimeRequest"].is_null()
            || self.inbox.pending(row)
            || s(row, "updatedAt").trim().is_empty()
            || !stamp(&row["pinnedAt"])
            || !stamp(row.get("archivedAt")?)
            || !stamp(row.get("activeRunId")?)
            || row["archivedAt"].is_string() != self.archived
        {
            return None;
        }
        let query = self.inbox.sidebar_query(self.archived, &self.query);
        let profile = self.inbox_profile();
        let search = if !self.archived && !query.is_empty() {
            let (owner, serial) = self.inbox.menu.received?;
            if owner != profile.with(query)
                || self.results["snapshotSequence"].as_u64()? > revision
                || self
                    .results
                    .get("environmentId")
                    .is_some_and(|id| id != env)
                || unique(&self.results, thread)? != row
            {
                return None;
            }
            Some(serial)
        } else {
            None
        };
        let mut idle = row["activeRunId"].is_null()
            && !self.tools.dirty()
            && match row.get("latestRunId") {
                Some(Value::Null) => row["status"] == "idle",
                Some(Value::String(id)) if !id.trim().is_empty() => {
                    !s(row, "latestRunCompletedAt").trim().is_empty()
                        && !matches!(
                            s(row, "status"),
                            "" | "queued" | "preparing" | "starting" | "running" | "waiting"
                        )
                }
                _ => false,
            };
        if thread == self.thread {
            let detail = &self.detail["thread"];
            if self.project != project
                || !self.detail["deletedAt"].is_null()
                || !self.detail["archivedAt"].is_null()
                || self.detail.get("environmentId").is_some_and(|id| id != env)
                || detail.get("environmentId").is_some_and(|id| id != env)
                || [
                    "id",
                    "projectId",
                    "updatedAt",
                    "deletedAt",
                    "archivedAt",
                    "pinnedAt",
                    "worktreePath",
                    "providerInstanceId",
                    "modelSelection",
                    "runtimeMode",
                    "handoff",
                    "guestShare",
                ]
                .iter()
                .any(|k| row[*k] != detail[*k])
                || crate::chat::prompt_pending(row, &self.detail)
            {
                return None;
            }
            idle &= self.detail["runs"]
                .as_array()?
                .iter()
                .all(|r| r["completedAt"].is_string());
        }
        let pin = !self.archived
            && self.config["environment"]["capabilities"]["threadPinning"] == true
            && (row["pinnedAt"].is_null() || no_prompt(self, "confirmThreadUnpin"));
        let archive = idle && (self.archived || no_prompt(self, "confirmThreadArchive"));
        Some((
            Id::new((
                profile,
                revision,
                root,
                row,
                self.archived,
                query,
                search,
                pin,
                archive,
                is_ko(),
                (self.settings.prefs.grouped, self.settings.prefs.compact),
            )),
            Choices {
                pin,
                archive,
                ..Default::default()
            },
        ))
    }

    pub(super) fn open_inbox_menu(&mut self, ctx: &Context, row: &Value) {
        let pass = ctx.cumulative_pass_nr();
        self.inbox.menu.open = self.inbox_choices(ctx, row).map(|(id, _)| (pass, pass, id));
    }

    pub(super) fn menu_actions(&mut self, ctx: &Context, row: &Value) -> Option<Choices> {
        // Invalidate permanently for this opening, including A -> B -> A
        // and menus that disappeared for a pass and then reused the row ID.
        let (opened, last, old) = self.inbox.menu.open.take()?;
        let pass = ctx.cumulative_pass_nr();
        let (now, mut choices) = self.inbox_choices(ctx, row)?;
        if now != old || (last != pass && last.checked_add(1) != Some(pass)) {
            return None;
        }
        self.inbox.menu.open = Some((opened, pass, now));
        choices.opened = opened;
        Some(choices)
    }
}
