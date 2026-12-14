//! One model for the thread list, its menus, read receipts and window
//! attention. Never show message bodies or command lines in the window title.
use crate::{
    app::{App, id, rows, s, title_of},
    jobs::Job,
    locale::{is_ko, tr},
    theme::*,
};
use chrono::{TimeDelta, Utc};
use egui::{Color32, Context, RichText, Ui, UserAttentionType, ViewportCommand, vec2};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use t3_server::awareness::{self, Phase};

mod activity;
mod branch;
mod card;
pub(crate) mod chrome;
mod draft_mark;
mod folder;
mod menu;
pub(crate) mod navigation;
mod rename_click;
mod reveal;
mod search;
mod shelf;

#[derive(Default, PartialEq, Clone, Copy)]
enum View {
    #[default]
    All,
    Active,
    Requests,
    Unread,
    Snoozed,
    Settled,
    Tagged,
}
fn views() -> [(View, &'static str); 7] {
    [
        (View::All, tr("All threads", "모든 대화")),
        (View::Active, tr("Active", "진행 중")),
        (View::Requests, tr("Needs a response", "응답 필요")),
        (View::Unread, tr("Unread", "읽지 않음")),
        (View::Snoozed, tr("Snoozed", "나중에 보기")),
        (View::Settled, tr("Settled", "정리됨")),
        (View::Tagged, tr("Tagged", "태그 있음")),
    ]
}
#[derive(Default)]
pub struct Inbox {
    view: View,
    rename_click: Option<rename_click::Gesture>,
    menu: menu::Guard,
    marks: draft_mark::Marks,
    search: search::Search,
    reveal: reveal::Reveal,
    navigation: Option<navigation::Frame>,
    filter: String,
    // The archive is a local title filter, never a search or visit payload.
    archive_query: String,
    archive_field: Option<egui::Id>,
    pub collapsed: HashSet<String>,
    // Per-window disclosure only, not a saved preference.
    show_all: HashSet<egui::Id>,
    settled: Option<shelf::Disclosure>,
    tags: Option<(String, String)>,
    history: HashMap<String, String>,
    initialized: bool,
    attention: bool,
    raised: bool,
    last_caption: Option<&'static str>,
    visit: Option<(String, String)>,
    suppressed: Option<String>,
    child: HashMap<String, Phase>,
    defer: HashMap<String, Instant>,
}
fn guest(t: &Value) -> bool {
    t["pendingGuestMessageCount"].as_u64().unwrap_or(0) > 0
}
// v0.1.15 client-runtime/state/models.ts: a finished worker can still be
// waiting to deliver its result. Only older snapshots need the task list.
fn running_subagents(t: &Value) -> u64 {
    match &t["runningSubagentCount"] {
        Value::Null => rows(t, "pendingBackgroundTasks")
            .iter()
            .filter(|task| task["kind"] == "subagent")
            .count() as u64,
        count => count.as_u64().unwrap_or_default(),
    }
}

fn listed(t: &Value) -> bool {
    let lineage = &t["lineage"];
    lineage["sideChat"] != true
        && lineage["workflowStep"] != true
        && lineage["relationshipToParent"] != "subagent"
}
fn clock() -> i64 {
    Utc::now().timestamp_millis()
}
impl Inbox {
    pub(crate) fn tag_dialog_open(&self) -> bool {
        self.tags.is_some()
    }

    fn changed_caption(&mut self, language: crate::locale::Language) -> Option<&'static str> {
        // inbox_tick runs before Settings::apply. Use this window's profile,
        // not the language of whichever window rendered the previous frame.
        let caption = language.window_title(self.raised);
        (self.last_caption.replace(caption) != Some(caption)).then_some(caption)
    }

    pub fn switched(&mut self) {
        self.menu = menu::Guard::default();
        self.search.visit_changed();
        self.visit = None;
        self.suppressed = None;
    }
    pub fn observe(&mut self, shell: &Value, archived: bool) {
        if archived {
            return;
        }
        let all = rows(shell, "threads");
        let child = awareness::child_waits(all.iter());
        self.child.clear();
        let mut next = HashMap::new();
        let now = clock();
        for row in all.iter().filter(|t| listed(t)) {
            let key = s(row, "id");
            let waiter = child.get(key).copied();
            let phase = awareness::phase(row, waiter);
            if let (Some(_), Some(status)) = (waiter, phase) {
                self.child.insert(key.to_owned(), status);
            }
            if awareness::snoozed(row, now) {
                continue;
            }
            let alert = if guest(row) {
                format!("guest:{}", row["pendingGuestMessageCount"])
            } else if let Some(p) =
                phase.filter(|p| p.waiting() || p.finished() && awareness::unread(row))
            {
                let req = waiter.unwrap_or(row);
                format!(
                    "{}:{}:{}",
                    p.key(),
                    s(row, "latestRunId"),
                    s(&req["pendingRuntimeRequest"], "id")
                )
            } else {
                continue;
            };
            if self.initialized && self.history.get(key) != Some(&alert) {
                if phase == Some(Phase::Completed) && !guest(row) {
                    self.defer
                        .insert(key.to_owned(), Instant::now() + Duration::from_secs(5));
                } else {
                    self.defer.remove(key);
                    self.attention = true;
                }
            }
            next.insert(key.to_owned(), alert);
        }
        self.defer.retain(|key, _| next.contains_key(key));
        self.history = next;
        self.initialized = true;
    }
    fn phase(&self, t: &Value) -> Option<Phase> {
        self.child
            .get(s(t, "id"))
            .copied()
            .or_else(|| awareness::phase(t, None))
    }
    fn pending(&self, t: &Value) -> bool {
        guest(t) || self.phase(t).is_some_and(Phase::waiting)
    }
    pub fn filtered(&self) -> bool {
        self.view != View::All || !self.filter.is_empty()
    }
    pub(crate) fn sidebar_query<'a>(&'a self, archived: bool, live: &'a str) -> &'a str {
        if archived { &self.archive_query } else { live }.trim()
    }

    pub(crate) fn clear_archive_search(&mut self, ctx: &Context) {
        self.archive_query.clear();
        if let Some(id) = self.archive_field.take() {
            ctx.memory_mut(|m| m.surrender_focus(id));
            // Forget undo and composition state too, not just the visible string.
            ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(id));
        }
    }

    pub fn visible(&self, t: &Value, archived: bool, query: &str, now: i64) -> bool {
        // A list switch can be painted before the matching shell arrives.
        if !listed(t) || !t["deletedAt"].is_null() {
            return false;
        }
        if archived {
            return !s(t, "archivedAt").trim().is_empty()
                && (query.is_empty() || title_of(t).to_lowercase().contains(query));
        }
        if !t["archivedAt"].is_null() {
            return false;
        }
        if !query.is_empty() {
            return true;
        }
        let later = awareness::snoozed(t, now);
        let tagged = rows(t, "tags");
        if !self.filter.is_empty() && !tagged.iter().any(|tag| tag == &self.filter) {
            return false;
        }
        match self.view {
            View::All => true,
            View::Requests => self.pending(t) && !later,
            View::Unread => awareness::unread(t),
            View::Snoozed => later,
            View::Settled => awareness::settled(t) && !self.pending(t),
            View::Tagged => !tagged.is_empty(),
            View::Active => !later && (!awareness::settled(t) || self.pending(t)),
        }
    }
    pub(crate) fn sort_archive(group: &mut [&Value]) {
        group.sort_by(|a, b| {
            s(b, "archivedAt")
                .cmp(s(a, "archivedAt"))
                .then_with(|| s(b, "id").cmp(s(a, "id")))
        });
    }

    pub fn sort(&self, group: &mut [&Value], now: i64) {
        group.sort_by(|a, b| {
            let bucket = |t: &Value| {
                if !t["pinnedAt"].is_null() {
                    0
                } else if awareness::snoozed(t, now) {
                    4
                } else if self.pending(t) {
                    1
                } else if awareness::settled(t) {
                    3
                } else {
                    2
                }
            };
            let order = |t: &Value| {
                if !t["pinnedAt"].is_null() {
                    "pinOrderKey"
                } else {
                    "activeOrderKey"
                }
            };
            bucket(a)
                .cmp(&bucket(b))
                .then_with(|| s(a, order(a)).cmp(s(b, order(b))))
        });
    }

    fn filter_label(&self) -> String {
        if self.filter.is_empty() {
            views()
                .iter()
                .find(|v| v.0 == self.view)
                .map_or(tr("Threads", "대화"), |v| v.1)
                .to_owned()
        } else {
            format!("#{}", self.filter)
        }
    }

    fn filter_menu(&mut self, ui: &mut Ui, shell: &Value) {
        ui.set_min_width(156.);
        for (view, name) in views() {
            if ui
                .selectable_label(self.view == view && self.filter.is_empty(), name)
                .clicked()
            {
                self.view = view;
                self.filter.clear();
                ui.close();
            }
        }
        let tags = rows(shell, "threads")
            .iter()
            .flat_map(|v| rows(v, "tags"))
            .filter_map(Value::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        if !tags.is_empty() {
            ui.separator();
            caption(ui, tr("Filter by tag", "태그로 찾기"));
            egui::ScrollArea::vertical()
                .max_height(170.)
                .show(ui, |ui| {
                    for tag in tags {
                        if ui.selectable_label(self.filter == tag, tag).clicked() {
                            self.filter = tag.into();
                            self.view = View::All;
                            ui.close();
                        }
                    }
                });
        }
    }

    fn row(&self, ui: &mut Ui, t: &Value, active: bool) -> egui::Response {
        self.render_row(ui, t, active, None)
    }

    fn render_row(
        &self,
        ui: &mut Ui,
        t: &Value,
        active: bool,
        layout: Option<card::Layout<'_>>,
    ) -> egui::Response {
        use card::Timing;
        let now = layout.as_ref().map_or_else(clock, |l| l.now);
        let mut ic = if !t["pinnedAt"].is_null() {
            Icon::Pin
        } else if awareness::settled(t) {
            Icon::Check
        } else {
            Icon::Chat
        };
        let phase = self.phase(t);
        let requests = phase.is_some_and(Phase::waiting);
        let (dot, caption, timing) = if awareness::snoozed(t, now) {
            ic = Icon::Clock;
            (None, tr("Snoozed", "나중에 보기"), Timing::Activity)
        } else if guest(t) && !(layout.is_some() && requests) {
            (
                Some(accent()),
                tr("Guest message", "게스트 메시지 확인"),
                Timing::Status,
            )
        } else if layout.is_some()
            && !requests
            && t["archivedAt"].is_null()
            && (t["blockedOnThreadWait"] == true && phase == Some(Phase::Running)
                || awareness::holding(t) && t["status"] != "failed")
        {
            (Some(muted()), tr("Waiting", "대기 중"), Timing::Waiting)
        } else if let Some(stage) = phase.filter(|p| !p.finished() || awareness::unread(t)) {
            let dot = match stage {
                Phase::Approval | Phase::Input => Color32::from_rgb(217, 148, 45),
                Phase::Failed => error_color(),
                Phase::Completed => accent(),
                _ => success(),
            };
            let mode = match stage {
                Phase::Starting | Phase::Running => Timing::Working,
                _ => Timing::Status,
            };
            let english = match stage {
                Phase::Starting => "Setting up",
                Phase::Running => "Working",
                Phase::Approval => "Approval",
                Phase::Input => "Input",
                Phase::Completed => "Done",
                Phase::Failed => "Failed",
            };
            (Some(dot), tr(english, stage.label()), mode)
        } else if !active && awareness::unread(t) {
            (Some(accent()), tr("Unread", "읽지 않음"), Timing::Activity)
        } else if awareness::settled(t) {
            (None, tr("Settled", "정리됨"), Timing::Activity)
        } else {
            (None, "", Timing::Activity)
        };
        let tags = rows(t, "tags")
            .iter()
            .filter_map(Value::as_str)
            .map(|v| format!("#{v}"))
            .collect::<Vec<_>>()
            .join("  ");
        let workers = running_subagents(t);
        let status = match workers {
            0 => String::new(),
            _ if is_ko() => format!("서브에이전트 {workers}개 실행 중"),
            1 => "1 subagent running".to_owned(),
            _ => format!("{workers} subagents running"),
        };
        let source = layout.as_ref().and_then(|l| l.branch_source);
        let card = layout.map(|layout| card::Details::new(t, layout, caption, timing));
        let title = title_of(t);
        let tip = [
            title,
            card.as_ref().map_or("", |c| c.project),
            card.as_ref().map_or("", |c| c.environment),
            card.as_ref().map_or(caption, |c| c.description.as_str()),
            &status,
            card.as_ref().map_or("", |c| c.links.as_str()),
            &tags,
            if card.as_ref().is_some_and(|c| c.unsent) {
                tr("Unsent draft", "보내지 않은 초안")
            } else {
                ""
            },
        ]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
        // Keep focus and the context menu on the same conversation, even
        // when another thread's approval changes the sidebar order.
        let id = ui.make_persistent_id((
            "inbox-thread",
            s(t, "environmentId"),
            s(t, "projectId"),
            s(t, "id"),
        ));
        let data = ThreadDecoration {
            id,
            dot,
            workers,
            description: &tip,
        };
        let r = if let Some(card) = card {
            card::show(
                ui,
                active,
                ic,
                title,
                &data,
                &card,
                self.navigation.as_ref(),
            )
        } else {
            thread_row(ui, ic, title, active, Some(data))
        };
        branch::hover(r, tip, source, t)
    }
}

pub(crate) fn settlement_action(t: &Value) -> Value {
    if t["settledOverride"] == "settled" {
        return json!({"type":"thread.unsettle","reason":"user"});
    }
    let mut a = json!({"type":"thread.settle"});
    if !t["latestRunId"].is_null() {
        a["expectedLatestRunId"] = t["latestRunId"].clone();
    }
    a
}

// egui keeps the original widget ID while a button is down, even if a
// refresh moves that row. Don't activate it on release over another row.
// Keyboard activation does not have a pointer position.
fn row_release_is_valid(r: &egui::Response) -> bool {
    !(r.clicked_by(egui::PointerButton::Primary) || r.clicked_by(egui::PointerButton::Secondary))
        || r.interact_pointer_pos()
            .is_some_and(|pos| r.interact_rect.contains(pos))
}

impl App {
    pub(crate) fn inbox_tick(&mut self, ctx: &Context) {
        self.prepare_inbox_menu();
        self.reconcile_draft_marks(false);
        if !self.archived || self.hidden {
            self.inbox.clear_archive_search(ctx);
        }
        let now = Instant::now();
        let focused = ctx.input(|i| i.focused);
        if self.inbox.defer.values().any(|time| *time <= now) {
            self.inbox.defer.retain(|_, time| *time > now);
            self.inbox.attention = true;
        }
        let enabled = self.settings.prefs.notifications;
        if (focused || !enabled) && self.inbox.raised {
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Reset,
            ));
            self.inbox.raised = false;
        }
        if std::mem::take(&mut self.inbox.attention) && enabled && !focused {
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Informational,
            ));
            self.inbox.raised = true;
        }
        if let Some(title) = self.inbox.changed_caption(self.settings.prefs.locale) {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.into()));
        }
        if !focused
            || self.jobs.busy(Job::Visit)
            || self.archived
            || self.settings.visible
            || self.forge.open()
        {
            return;
        }
        let Some(t) = rows(&self.shell, "threads")
            .iter()
            .find(|v| v["id"] == self.thread)
        else {
            return;
        };
        if self.detail["thread"]["id"] != self.thread {
            return;
        }
        let run = s(t, "latestRunCompletedAt").to_owned();
        let opened = self
            .inbox
            .visit
            .as_ref()
            .is_none_or(|(id, _)| id != &self.thread);
        if !opened
            && self
                .inbox
                .visit
                .as_ref()
                .is_some_and(|(_, last)| last == &run)
        {
            return;
        }
        self.inbox.visit = Some((self.thread.clone(), run.clone()));
        if !opened && (!awareness::unread(t) || self.inbox.suppressed.as_deref() == Some(&run)) {
            return;
        }
        let mut fields = json!({"type":"thread.visit","opened":opened,"visitedAt":Utc::now()});
        if opened && !self.query.trim().is_empty() {
            fields["searchQuery"] = json!(self.query.chars().take(100).collect::<String>());
        }
        self.command(Job::Visit, fields);
    }

    pub(crate) fn inbox_row(&mut self, ui: &mut Ui, t: &Value) {
        self.list_row(ui, t, false);
    }

    fn paint_list_row(
        &mut self,
        ui: &mut Ui,
        t: &Value,
        slim: bool,
        inline_search: bool,
    ) -> egui::Response {
        if let Some(frame) = &mut self.inbox.navigation {
            frame.note(t);
        }
        let tid = s(t, "id");
        let r = if slim || self.settings.prefs.compact {
            self.inbox.row(ui, t, tid == self.thread)
        } else {
            let query = self.inbox.sidebar_query(self.archived, &self.query);
            let mut layout = card::Layout::new(&self.shell, t, clock(), !query.is_empty())
                .with_config(&self.config, t)
                .with_unsent(self.has_draft_mark(t));
            layout.inline_search = inline_search && !self.archived;
            layout.branch_source = (!self.archived && query.is_empty()).then_some(self);
            self.inbox
                .render_row(ui, t, tid == self.thread, Some(layout))
        };
        self.inbox.search.paint(ui, &r, t);
        if tid == self.thread {
            self.reveal_sidebar_row(ui, &r, t);
            crate::commands::areas::row(self, &r, t);
        }
        r
    }

    fn list_row(&mut self, ui: &mut Ui, t: &Value, slim: bool) {
        let r = self.paint_list_row(ui, t, slim, false);
        let tid = s(t, "id");
        if !row_release_is_valid(&r) || self.follows_folder_click(&r, slim) {
            return;
        }
        if self.active_row_gesture(&r, t, slim) {
            return;
        }
        if r.secondary_clicked() {
            self.open_inbox_menu(ui.ctx(), t);
        }
        r.context_menu(|ui| self.inbox_menu(ui, t, true));
        if r.clicked() {
            self.switch(s(t, "projectId").into(), tid.into());
            if r.clicked_by(egui::PointerButton::Primary) {
                self.skip_clicked_reveal();
            }
        }
    }

    fn organize_thread(&mut self, tid: &str, mut input: Value) {
        input["threadId"] = json!(tid);
        input["commandId"] = json!(id());
        self.load(Job::Mutate, "orchestration.dispatchCommand", input);
    }
    pub(crate) fn inbox_menu(&mut self, ui: &mut Ui, t: &Value, context: bool) {
        let tid = s(t, "id");
        if tid.is_empty() {
            return;
        }
        ui.set_min_width(158.);
        let running = t["activeRunId"].is_string();
        let choices = if context {
            self.menu_actions(ui.ctx(), t)
        } else {
            None
        }
        .unwrap_or_default();
        let mut action = None;
        if t["archivedAt"].is_null() {
            if context {
                let pinned = t["pinnedAt"].is_string();
                if choices.clicked(
                    ui,
                    choices.pin,
                    if pinned {
                        tr("Unpin thread", "고정 해제")
                    } else {
                        tr("Pin thread", "대화 고정")
                    },
                ) {
                    action = Some(json!({"type":if pinned{"thread.unpin"}else{"thread.pin"}}));
                }
            }
            if t["latestRunCompletedAt"].is_string() {
                if awareness::unread(t) {
                    if ui.button(tr("Mark as read", "읽음으로 표시")).clicked() {
                        action = Some(json!({"type":"thread.visit","visitedAt":Utc::now()}));
                    }
                } else if ui
                    .button(tr("Mark as unread", "읽지 않음으로 표시"))
                    .clicked()
                {
                    if tid == self.thread {
                        self.inbox.suppressed = Some(s(t, "latestRunCompletedAt").to_owned());
                    }
                    action = Some(json!({"type":"thread.mark-unread"}));
                }
            }
            if awareness::snoozed(t, clock())
                && ui
                    .button(tr("Wake thread now", "나중에 보기 해제"))
                    .clicked()
            {
                action = Some(json!({"type":"thread.unsnooze","reason":"user"}));
            }
            ui.menu_button(tr("Snooze thread", "나중에 보기"), |ui| {
                for (minutes, label) in [
                    (30, tr("In 30 minutes", "30분 후")),
                    (60, tr("In 1 hour", "1시간 후")),
                    (180, tr("In 3 hours", "3시간 후")),
                    (1440, tr("In 1 day", "하루 뒤")),
                    (7 * 1440, tr("In 1 week", "일주일 뒤")),
                ] {
                    if ui.button(label).clicked() {
                        action = Some(json!({
                            "type":"thread.snooze",
                            "snoozedUntil":Utc::now() + TimeDelta::minutes(minutes)
                        }));
                    }
                }
            });
            if t["settledOverride"] == "settled" {
                if ui
                    .button(tr("Un-settle thread", "진행 중으로 되돌리기"))
                    .clicked()
                {
                    action = Some(settlement_action(t));
                }
            } else if ui
                .add_enabled(
                    !running,
                    egui::Button::new(tr("Settle thread", "대화 정리")),
                )
                .on_hover_text(tr(
                    "Move this thread from Active to Settled.",
                    "진행 중 목록에서 빼고 정리됨에 표시합니다.",
                ))
                .clicked()
            {
                action = Some(settlement_action(t));
            }
            let mut enabled = t["autoSettleDisabledAt"].is_null();
            if ui
                .checkbox(&mut enabled, tr("Allow auto-settle", "자동 정리 허용"))
                .changed()
            {
                action = Some(json!({"type":"thread.auto-settle.set","enabled":enabled}));
            }
            if ui.button(tr("Edit tags…", "태그 편집…")).clicked() {
                self.inbox.tags = Some((tid.to_owned(), String::new()));
                ui.close();
            }
        }
        if action.is_none() {
            self.thread_project_menu(ui, t);
        }
        if context {
            ui.separator();
            if ui.button(tr("Copy thread ID", "대화 ID 복사")).clicked() {
                ui.ctx().copy_text(tid.into());
                ui.close();
            }
            if choices.clicked(
                ui,
                choices.archive,
                if t["archivedAt"].is_null() {
                    tr("Archive thread", "보관함으로 이동")
                } else {
                    tr("Unarchive thread", "보관함에서 꺼내기")
                },
            ) {
                action = Some(
                    json!({"type":if t["archivedAt"].is_null(){"thread.archive"}else{"thread.unarchive"}}),
                );
            }
        }
        if let Some(input) = action {
            self.organize_thread(tid, input);
            ui.close();
        }
    }
    pub(crate) fn tag_window(&mut self, ctx: &Context) {
        let Some((key, mut entry)) = self.inbox.tags.take() else {
            return;
        };
        let Some(t) = rows(&self.shell, "threads")
            .iter()
            .find(|row| row["id"] == key)
        else {
            return;
        };
        let mut show = true;
        let mut edit = None;
        egui::Window::new(tr("Thread tags", "대화 태그"))
            .id(egui::Id::new(("thread-tags", &key)))
            .collapsible(false)
            .resizable(false)
            .default_width(360.)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0., -38.))
            .open(&mut show)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(RichText::new(title_of(t)).color(muted())).truncate());
                ui.add_space(8.);
                let existing = rows(t, "tags");
                if !existing.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for tag in existing.iter().filter_map(Value::as_str) {
                            if ui
                                .button(RichText::new(format!("#{tag}   ×")).color(accent()))
                                .on_hover_text(tr("Remove tag", "태그 삭제"))
                                .clicked()
                            {
                                edit = Some((tag.to_owned(), false));
                            }
                        }
                    });
                    ui.add_space(9.);
                }
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut entry)
                            .desired_width(270.)
                            .hint_text(tr("New tag", "새 태그 입력"))
                            .char_limit(64),
                    );
                    let valid = !entry.trim().is_empty()
                        && entry.trim().encode_utf16().count() <= 64
                        && !existing.iter().any(|v| v == entry.trim());
                    if ui
                        .add_enabled(valid, egui::Button::new(tr("Add", "추가")))
                        .clicked()
                        || valid
                            && field.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        edit = Some((entry.trim().to_owned(), true));
                        entry.clear();
                        field.request_focus();
                    }
                });
                let other = rows(&self.shell, "threads")
                    .iter()
                    .flat_map(|v| rows(v, "tags"))
                    .filter(|v| !existing.contains(v))
                    .filter_map(Value::as_str)
                    .filter(|tag| tag.contains(entry.trim()))
                    .collect::<std::collections::BTreeSet<_>>();
                if !other.is_empty() {
                    ui.add_space(10.);
                    caption(ui, tr("Tags from other threads", "다른 대화의 태그"));
                    ui.horizontal_wrapped(|ui| {
                        for tag in other.into_iter().take(12) {
                            if ui.button(format!("+ {tag}")).clicked() {
                                edit = Some((tag.to_owned(), true));
                            }
                        }
                    });
                }
            });
        if let Some((tag, tagged)) = edit {
            self.organize_thread(
                &key,
                json!({"type":"thread.tag.set","tag":tag,"tagged":tagged}),
            );
        }
        if show && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.inbox.tags = Some((key, entry));
        }
    }

    #[cfg(feature = "smoke")]
    pub(crate) fn inbox_smoke(&mut self, stage: usize) {
        self.settings.visible = false;
        self.hidden = false;
        self.tools.panel = crate::panels::Panel::None;
        self.close_forge();
        self.commands.maximized = false;
        if stage == 67 {
            self.inbox.tags = Some((self.thread.clone(), "테스트".to_string()));
            self.command(
                Job::Mutate,
                json!({"type":"thread.tag.set","tagged":true,"tag":"검토"}),
            );
        } else {
            self.inbox.tags = None;
            self.inbox.view = View::Snoozed;
            self.command(
                Job::Mutate,
                json!({"type":"thread.snooze","snoozedUntil":Utc::now()+TimeDelta::minutes(60)}),
            );
        }
    }
}

#[cfg(test)]
mod tests;
