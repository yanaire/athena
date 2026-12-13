//! Native project hosting, issue inbox and pull-request workspace.
use crate::{
    app::{App, id, rows, s},
    jobs::Job,
    markdown,
    settings::forms::{card, checkbox, date, multiline, text},
    theme::*,
};
use egui::{Context, Frame, Margin, RichText, ScrollArea, Stroke, Ui, vec2};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

use crate::locale::{message, tr};
use banner::Banner;
mod banner;
mod question;
use question::Question;
mod copy_candidate;
mod diff;
mod drafts;
mod inbox;
mod issues;
mod pulls;
mod source;

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    #[default]
    Chat,
    Source,
    Issues,
    Pulls,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Task {
    Discovery,
    Trackers,
    Connect,
    Bind,
    Clone,
    Clones,
    CloneAction,
    Lookup,
    Star,
    Access,
    Publish,
    SignIn,
    Wait,
    Cancel,
    List,
    Page,
    Detail,
    Activity,
    Linked,
    Link,
    Write,
    Templates,
    Candidates,
    Comments,
    Reviewers,
    Labels,
    Stack,
    Files,
    Viewed,
    Blob,
    Breakdown,
    Guide,
    ReadGuide,
    ReviewReplies,
    Identity,
    Prepare,
}
#[derive(Default)]
pub struct Forge {
    pub page: Page,
    epoch: u64,
    copy_read: Option<copy_candidate::Read>,
    project: String,
    query: String,
    state: String,
    involvement: String,
    filters: Value,
    result: Value,
    pub reference: Value,
    pub detail: Value,
    linked: Value,
    loading_error: Banner,
    notice: Banner,
    source: source::Source,
    tab: usize,
    form: Value,
    editor: Option<Value>,
    candidates: Value,
    templates: Value,
    pub review: pulls::Review,
    confirm: Option<(&'static str, Value, Question)>,
    last_update: Option<Instant>,
    pending_link: Option<Value>,
    waiting_for_account: bool,
    book: drafts::DraftBook,
    writing: Option<&'static str>,
}
impl Forge {
    pub fn open(&self) -> bool {
        self.page != Page::Chat
    }
    fn selected(&self) -> bool {
        self.reference.is_object()
    }
    fn pr(&self) -> bool {
        self.page == Page::Pulls
    }
    fn clear_detail(&mut self) {
        self.cache_draft();
        self.copy_read = None;
        self.detail = Value::Null;
        self.reference = Value::Null;
        self.linked = Value::Null;
        self.form = json!({});
        self.tab = 0;
        self.candidates = Value::Null;
        self.templates = Value::Null;
        self.editor = None;
        self.confirm = None;
        self.review = Default::default();
        self.epoch += 1;
        self.loading_error.clear();
        self.notice.clear();
    }
}

fn fields(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|k| {
                v.get(*k)
                    .filter(|v| !v.is_null())
                    .map(|v| ((*k).to_owned(), v.clone()))
            })
            .collect(),
    )
}
fn extend(mut v: Value, extra: Value) -> Value {
    if !v.is_object() {
        v = json!({});
    }
    if let Some(map) = extra.as_object() {
        v.as_object_mut().unwrap().extend(map.clone());
    }
    v
}
fn names(v: &Value, key: &str, field: &str) -> String {
    rows(v, key)
        .iter()
        .filter_map(|r| r[field].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
fn csv(v: &Value, key: &str) -> Vec<String> {
    s(v, key)
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}
fn link(ui: &mut Ui, label: &str, url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        ui.hyperlink_to(label, url);
    }
}
fn badge(ui: &mut Ui, status: &str) {
    let (name, color) = match status {
        "open" | "opened" => (tr("Open", "열림"), success()),
        "closed" => (tr("Closed", "닫힘"), muted()),
        "merged" => (tr("Merged", "병합됨"), accent()),
        "draft" => (tr("Draft", "초안"), muted()),
        "passing" | "success" => (tr("Passing", "통과"), success()),
        "failing" | "failure" => (tr("Failing", "실패"), error_color()),
        "pending" => (tr("Pending", "진행 중"), accent()),
        "approved" => (tr("Approved", "승인"), success()),
        "review-required" => (tr("Review required", "리뷰 요청"), muted()),
        "changes-requested" => (tr("Changes requested", "수정 요청"), error_color()),
        "conflicting" => (tr("Conflicting", "충돌"), error_color()),
        "mergeable" => (tr("Mergeable", "병합 가능"), success()),
        "unknown" | "" => return,
        _ => (status, muted()),
    };
    chip(ui, name, color);
}

impl App {
    fn fetch(&mut self, task: Task, method: &'static str, input: Value) {
        self.jobs
            .submit(Job::Forge(task), self.forge.epoch, method, input);
        self.note_pr_fetch(task);
    }
    fn fetching(&self, task: Task) -> bool {
        self.jobs.busy(Job::Forge(task))
    }
    fn pr_account_ready(&self) -> bool {
        self.forge
            .review_ready(self.fetching(Task::Identity) || self.fetching(Task::Detail))
    }
    fn mutate_forge(&mut self, method: &'static str, body: Value) {
        if self.fetching(Task::Write) {
            return;
        }
        if method.starts_with("pullRequests.") && !self.pr_account_ready() {
            self.forge.loading_error = Banner::Local(
                "Verify your account before changing this pull request. Refresh and try again.",
                "PR을 변경하기 전에 계정을 확인하세요. 새로고침 후 다시 시도하세요.",
            );
            return;
        }
        self.forge.mark_sending(method);
        let data = extend(self.forge.reference.clone(), body);
        self.forge.notice.clear();
        self.forge.loading_error.clear();
        self.forge.writing = Some(method);
        self.fetch(Task::Write, method, data);
    }
    fn propose_forge(&mut self, method: &'static str, body: Value, label: Question) {
        self.forge.confirm = Some((method, body, label));
    }
    pub fn close_forge(&mut self) {
        if self.forge.open() {
            if self.forge.waiting_for_account {
                self.cancel_sign_in();
            }
            self.forge.clear_detail();
            self.forge.page = Page::Chat;
            self.forge.source.clear_secrets();
        }
    }
    pub fn open_forge(&mut self, page: Page) {
        self.close_forge();
        self.forge.page = page;
        self.forge.project = self.project.clone();
        self.forge.query.clear();
        self.forge.state = "open".into();
        self.forge.involvement = "all".into();
        self.forge.result = Value::Null;
        self.forge.filters = json!({});
        self.forge.clear_detail();
        self.error = None;
        self.focus = false;
        self.forge_reload();
    }
    pub fn forge_back(&mut self) {
        if self.forge.confirm.take().is_some() {
            return;
        }
        if self.forge.editor.is_some() {
            self.forge.clear_detail();
            self.fetch_list(false);
            return;
        }
        if self.forge.selected() {
            self.forge.clear_detail();
            self.fetch_list(false);
        } else {
            self.close_forge();
        }
    }
    fn forge_reload(&mut self) {
        self.forge.loading_error.clear();
        self.forge.last_update = Some(Instant::now());
        match self.forge.page {
            Page::Source => self.load_source(),
            Page::Issues
                if self.forge.editor.is_some() && self.forge.reference["key"].is_null() =>
            {
                self.fetch(
                    Task::Templates,
                    "issues.templates",
                    self.forge.reference.clone(),
                );
                self.fetch(
                    Task::Candidates,
                    "issues.candidates",
                    self.forge.reference.clone(),
                );
            }
            Page::Pulls | Page::Issues if self.forge.selected() => self.fetch_entry(),
            Page::Pulls | Page::Issues => self.fetch_list(false),
            _ => {}
        }
    }
    pub fn copy_pr_number(&self, ctx: &Context) {
        if let Some(n) = self.forge.reference["number"].as_u64() {
            ctx.copy_text(n.to_string());
        }
    }
    pub fn receive_forge(&mut self, task: Task, epoch: u64, result: Result<Value, String>) {
        if task == Task::Write {
            self.forge.finish_sending(result.is_ok());
        }
        if epoch != self.forge.epoch {
            if matches!(
                task,
                Task::Write | Task::Publish | Task::Bind | Task::Connect | Task::Clone
            ) && let Err(e) = result
            {
                self.error = Some(e);
            }
            return;
        }
        copy_candidate::Read::observe(&mut self.forge.copy_read, task, result.is_ok());
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                if task == Task::Wait && !self.forge.waiting_for_account {
                    return;
                }
                if task == Task::Wait || task == Task::SignIn {
                    self.forge.waiting_for_account = false;
                }
                if task == Task::Identity {
                    self.forge.review.identity = Value::Null;
                    self.forge.confirm = None;
                }
                if task == Task::ReadGuide {
                    self.forge.review.guide = Value::Null;
                }
                self.forge.loading_error = Banner::Raw(e);
                return;
            }
        };
        match task {
            Task::List => self.forge.result = value,
            Task::Page => {
                let mut items = rows(&self.forge.result, "entries").to_vec();
                for item in rows(&value, "entries") {
                    if !items
                        .iter()
                        .any(|v| v["url"] == item["url"] && v["projectId"] == item["projectId"])
                    {
                        items.push(item.clone());
                    }
                }
                self.forge.result = value;
                self.forge.result["entries"] = Value::Array(items);
            }
            Task::Detail => {
                if self.forge.pr() {
                    self.forge.review.changed_head(&value["headSha"]);
                }
                self.forge.detail = value;
                if self.forge.pr() && self.forge.review.identity.is_object() {
                    self.verify_actor();
                    if self.forge.review.identity.is_null() {
                        self.forge.confirm = None;
                    }
                }
            }
            Task::Identity => {
                if !self.forge.accepts_review_account(&value) {
                    self.forge.review.identity = Value::Null;
                    self.forge.confirm = None;
                    self.forge.loading_error = Banner::Local(
                        "Could not verify the pull request account. Refresh and try again.",
                        "PR 계정을 확인하지 못했습니다. 새로고침 후 다시 시도하세요.",
                    );
                    return;
                }
                self.forge.review.identity = value;
                if self.forge.detail.is_object() {
                    self.verify_actor();
                    if self.forge.review.identity.is_null() {
                        self.forge.confirm = None;
                        return;
                    }
                }
                self.forge.reference["expectedAccountId"] =
                    self.forge.review.identity["accountId"].clone();
                self.forge.open_draft();
            }
            Task::Linked => self.forge.linked = value,
            Task::Link => {
                self.forge.notice =
                    Banner::Local("Thread link updated.", "대화 연결을 업데이트했습니다.");
                self.fetch_links();
                self.pending_sync = true;
            }
            Task::Write => {
                self.forge.notice = Banner::Local("Changes saved.", "변경 사항이 반영되었습니다.");
                if self.forge.writing.take() == Some("pullRequests.update") {
                    self.forge.review.edit = Value::Null;
                }
                if !self.forge.pr() && value["key"].is_string() {
                    let mut item = self.forge.reference.clone();
                    item["key"] = value["key"].clone();
                    self.select_entry(&item);
                } else {
                    self.forge_reload();
                }
            }
            Task::Comments => {
                let mut items = rows(&value, "comments").to_vec();
                if matches!(s(&self.forge.reference, "tracker"), "linear") {
                    let mut old = rows(&self.forge.detail, "comments").to_vec();
                    old.append(&mut items);
                    items = old;
                } else {
                    items.extend_from_slice(rows(&self.forge.detail, "comments"));
                }
                self.forge.detail["comments"] = Value::Array(items);
                self.forge.detail["commentsCursor"] = value["nextCursor"].clone();
            }
            Task::Templates => self.forge.templates = value,
            Task::Candidates => self.forge.candidates = value,
            Task::Discovery
            | Task::Trackers
            | Task::Connect
            | Task::Bind
            | Task::Clone
            | Task::Clones
            | Task::CloneAction
            | Task::Lookup
            | Task::Star
            | Task::Access
            | Task::Publish
            | Task::SignIn
            | Task::Wait
            | Task::Cancel => self.receive_source(task, value),
            _ => self.receive_review(task, value),
        }
    }
    pub fn forge_nav(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            if button(
                ui,
                Icon::Issue,
                tr("Issues", "이슈"),
                self.forge.page == Page::Issues,
            )
            .clicked()
            {
                self.open_forge(Page::Issues);
            }
            if button(ui, Icon::Pull, "PR", self.forge.page == Page::Pulls)
                .on_hover_text(tr("Pull requests", "풀 리퀘스트"))
                .clicked()
            {
                self.open_forge(Page::Pulls);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, Icon::Clone, "", self.forge.page == Page::Source)
                    .on_hover_text(tr(
                        "Clone or publish a repository · Connect accounts",
                        "저장소 복제 및 게시 · 계정 연결",
                    ))
                    .clicked()
                {
                    self.open_forge(Page::Source);
                }
            });
        });
    }
    pub fn forge_header(&mut self, ui: &mut Ui) {
        let page = self.forge.page;
        ui.horizontal_centered(|ui| {
            if button(ui, Icon::Back, "", false)
                .on_hover_text(tr("Back", "뒤로"))
                .clicked()
            {
                self.forge_back();
            }
            let compact = ui.available_width() < 575.;
            let label = match page {
                Page::Issues => tr("Issues", "이슈"),
                Page::Pulls => tr("Pull requests", "풀 리퀘스트"),
                Page::Source => tr("Repositories and accounts", "저장소 및 계정"),
                _ => "",
            };
            ui.label(RichText::new(label).size(16.).strong());
            if !compact {
                ui.colored_label(border(), "/");
                if self.forge.selected() {
                    let v = &self.forge.reference;
                    let heading = if self.forge.pr() {
                        format!("{} #{}", s(v, "repository"), v["number"])
                    } else {
                        format!("{} {}", s(v, "scope"), s(v, "key"))
                    };
                    ui.add(egui::Label::new(RichText::new(heading).color(muted())).truncate());
                } else {
                    self.forge_project_picker(ui);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, Icon::Close, "", false)
                    .on_hover_text(tr("Back to thread", "대화로 돌아가기"))
                    .clicked()
                {
                    self.close_forge();
                }
                if button(ui, Icon::Refresh, "", false)
                    .on_hover_text(tr("Refresh", "새로고침"))
                    .clicked()
                {
                    self.forge_reload();
                }
                if !compact {
                    for (p, ic) in [
                        (Page::Source, Icon::Clone),
                        (Page::Pulls, Icon::Pull),
                        (Page::Issues, Icon::Issue),
                    ] {
                        if button(ui, ic, "", p == page).clicked() {
                            self.open_forge(p);
                        }
                    }
                }
            });
        });
    }
    fn forge_project_picker(&mut self, ui: &mut Ui) {
        let selected = &mut self.forge.project;
        let before = selected.clone();
        let title = rows(&self.shell, "projects")
            .iter()
            .find(|v| v["id"] == *selected)
            .map(|v| s(v, "title"))
            .unwrap_or(tr("All projects", "전체 프로젝트"));
        egui::ComboBox::from_id_salt("forge-project")
            .width(180.)
            .selected_text(title)
            .show_ui(ui, |ui| {
                if self.forge.page != Page::Source {
                    ui.selectable_value(
                        selected,
                        String::new(),
                        tr("All projects", "전체 프로젝트"),
                    );
                }
                for project in rows(&self.shell, "projects") {
                    ui.selectable_value(selected, s(project, "id").to_owned(), s(project, "title"));
                }
            });
        if *selected != before {
            self.forge.clear_detail();
            self.forge.result = Value::Null;
            self.forge.source.project_changed();
            self.forge_reload();
        }
    }
    pub fn forge_view(&mut self, ctx: &Context) {
        if !self.settings.visible
            && !self.commands.palette
            && !ctx.wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.forge_back();
        }
        if !self.forge.open() {
            return;
        }
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(canvas())
                    .inner_margin(Margin::symmetric(20, 14)),
            )
            .show(ctx, |ui| {
                if ui.available_width() < 600. && !self.forge.selected() {
                    self.forge_project_picker(ui);
                    ui.add_space(5.);
                }
                if !self.forge.loading_error.is_empty() || !self.forge.notice.is_empty() {
                    ui.horizontal(|ui| {
                        if button(ui, Icon::Close, "", false).clicked() {
                            self.forge.loading_error.clear();
                            self.forge.notice.clear();
                        }
                        if self.forge.loading_error.is_empty() {
                            ui.colored_label(success(), self.forge.notice.text().as_ref());
                        } else {
                            ui.colored_label(
                                error_color(),
                                self.forge.loading_error.text().as_ref(),
                            );
                        }
                    });
                }
                if self.fetching(Task::Write) {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Saving changes", "변경 사항을 저장하는 중"));
                    });
                }
                let confirmation_was_pending = self.forge.confirm.is_some();
                if let Some((_, _, label)) = &self.forge.confirm {
                    // A release from a dismissed dialog cannot confirm a new one.
                    let key = ui.make_persistent_id("forge-continue-press");
                    let pass = ui.ctx().cumulative_pass_nr();
                    let mut pressed = ui
                        .data_mut(|d| d.remove_temp::<(u64, u64, Option<egui::Id>)>(key))
                        .filter(|(epoch, last, _)| {
                            *epoch == self.forge.epoch && pass.checked_sub(*last) == Some(1)
                        })
                        .and_then(|(_, _, id)| id);
                    let (mut cancel, mut proceed) = (false, false);
                    card(ui, |ui| {
                        ui.strong(label.text());
                        ui.horizontal_wrapped(|ui| {
                            cancel = ui.button(tr("Cancel", "취소")).clicked();
                            proceed = crate::settings::confirmation::clicked(
                                ui.button(tr("Continue", "계속")),
                                &mut pressed,
                            );
                        });
                    });
                    // Keyboard and pointer activation can coincide. Cancel always wins.
                    if cancel {
                        self.forge.confirm = None;
                    } else if proceed && let Some((method, params, _)) = self.forge.confirm.take() {
                        if method == "sourceControl.publishRepository" {
                            self.fetch(Task::Publish, method, params);
                        } else if method == "issueTrackers.connect" {
                            self.fetch(Task::Connect, method, params);
                        } else {
                            self.mutate_forge(method, params);
                        }
                    } else if pressed.is_some() && ui.input(|i| i.pointer.primary_down()) {
                        ui.data_mut(|d| d.insert_temp(key, (self.forge.epoch, pass, pressed)));
                    }
                }
                ui.add_enabled_ui(
                    !confirmation_was_pending && !self.fetching(Task::Write),
                    |ui| {
                        ui.set_width(ui.available_width());
                        match self.forge.page {
                            Page::Source => self.source_view(ui),
                            Page::Issues if self.forge.editor.is_some() => self.issue_editor(ui),
                            Page::Pulls | Page::Issues if !self.forge.selected() => self.inbox(ui),
                            _ if !self.forge.detail.is_object() => {
                                ui.horizontal(|ui| {
                                    if self.fetching(Task::Detail) {
                                        ui.spinner();
                                        ui.label(tr("Loading", "불러오는 중"));
                                    } else if ui.button(tr("Retry", "다시 시도")).clicked() {
                                        self.forge_reload();
                                    }
                                });
                            }
                            Page::Issues => self.issue_view(ui),
                            Page::Pulls => self.pull_view(ui),
                            Page::Chat => {}
                        }
                    },
                );
            });
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub fn test_inbox(&mut self, stage: usize) {
        match stage {
            22 => {
                self.rewind = None;
                self.open_forge(Page::Source);
            }
            23 => self.open_forge(Page::Issues),
            24 | 27 => {
                let entry = self.forge.result["entries"][0].clone();
                assert!(entry.is_object(), "missing sample item");
                self.select_entry(&entry);
            }
            25 => {
                self.forge.clear_detail();
                self.new_issue();
            }
            26 => self.open_forge(Page::Pulls),
            28..=31 => {
                self.forge.tab = if stage == 31 { 1 } else { stage - 27 };
                self.load_pr_tab();
            }
            _ => {}
        }
    }
    pub fn forge_test_ready(&self, stage: usize) -> bool {
        assert!(
            self.forge.loading_error.is_empty(),
            "{}",
            self.forge.loading_error.text()
        );
        assert!(
            rows(&self.forge.result, "errors").is_empty(),
            "{:?}",
            self.forge.result["errors"]
        );
        if [
            Task::Discovery,
            Task::List,
            Task::Detail,
            Task::Activity,
            Task::Files,
            Task::Viewed,
            Task::Labels,
            Task::Reviewers,
            Task::Stack,
            Task::Templates,
            Task::Candidates,
        ]
        .iter()
        .any(|t| self.fetching(*t))
        {
            return false;
        }
        match stage {
            23 | 26 => !rows(&self.forge.result, "entries").is_empty(),
            24 | 27 => self.forge.detail.is_object(),
            28 | 31 => self.forge.review.files.is_array(),
            _ => true,
        }
    }
}
