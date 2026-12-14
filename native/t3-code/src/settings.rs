use crate::{
    app::{App, id, rows, s},
    jobs::Job,
    theme::*,
};
use egui::{Align2, Context, RichText, Ui, vec2};
use serde_json::{Value, json};

mod desktop_policy;
#[path = "../common/managed_ui.rs"]
mod managed_ui;
pub(crate) use desktop_policy::Policy;
#[path = "../common/send_shortcut.rs"]
mod shortcut;
pub(crate) use shortcut::SendShortcut;

pub(crate) const MOD_ENTER: &str = if cfg!(target_os = "macos") {
    "⌘ + Enter"
} else {
    "Ctrl + Enter"
};

pub(crate) fn lock_note(ui: &mut Ui, reason: Option<String>) -> bool {
    if let Some(reason) = reason {
        caption(ui, &reason);
        true
    } else {
        false
    }
}

pub(crate) fn managed_checkbox(
    ui: &mut Ui,
    config: &Value,
    key: &str,
    value: &mut bool,
    label: &str,
) -> bool {
    let reason = Policy::from_config(config).setting(key);
    let changed = ui
        .add_enabled(reason.is_none(), egui::Checkbox::new(value, label))
        .changed();
    lock_note(ui, reason);
    changed
}

mod access;
mod accounts;
pub(crate) mod agents;
mod chat_width;
pub(crate) mod confirmation;
mod connect;
mod flows;
pub(crate) mod forms;
mod general_rows;
mod generation;
mod metrics;
mod nav;
mod peers;
mod project_scope;
mod providers;
pub(crate) mod registry;
mod reply_owner;
mod sessions;
mod setup;
mod tasks;
mod thread_project;

// A damaged display option must not invalidate the rest of the window state.
fn diff_default<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let wire: serde_json::Value = serde::Deserialize::deserialize(d)?;
    Ok(wire.as_bool().unwrap_or(true))
}

fn diff_filter<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let wire: serde_json::Value = serde::Deserialize::deserialize(d)?;
    Ok(wire.as_bool().unwrap_or(false))
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
#[serde(default)]
pub struct Preferences {
    pub(crate) locale: crate::locale::Language,
    pub theme: String,
    pub tint: [u8; 3],
    pub scale: f32,
    pub editor: String,
    pub voice: crate::voice::Preferences,
    pub compact: bool,
    #[serde(rename = "diffFilesCollapsed", deserialize_with = "diff_default")]
    pub(crate) diff_files_collapsed: bool,
    #[serde(rename = "diffHideTestFiles", deserialize_with = "diff_filter")]
    pub(crate) diff_hide_test_files: bool,
    #[serde(rename = "chatWidth")]
    pub(crate) chat_width: chat_width::ChatWidth,
    #[serde(rename = "sendShortcut")]
    pub send_shortcut: SendShortcut,
    pub auto_title: bool,
    pub show_tools: bool,
    pub notifications: bool,
    pub grouped: bool,
    pub terminal_font: f32,
    #[serde(deserialize_with = "crate::chat::stored_drafts")]
    pub stash: Vec<crate::app::Draft>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            locale: Default::default(),
            voice: Default::default(),
            theme: "system".into(),
            tint: [61, 91, 203],
            scale: 1.,
            editor: "file-manager".into(),
            compact: false,
            diff_files_collapsed: true,
            diff_hide_test_files: false,
            chat_width: Default::default(),
            send_shortcut: SendShortcut::default(),
            auto_title: false,
            show_tools: true,
            notifications: true,
            grouped: true,
            terminal_font: 13.,
            stash: vec![],
        }
    }
}

#[derive(Default)]
pub struct Settings {
    pub visible: bool,
    pub tab: usize,
    pub prefs: Preferences,
    applied: Option<(bool, [u8; 3], u32)>,
    editor: project_scope::Editor,
    form_replies: reply_owner::Replies,
    workspace: Value,
    scan: Value,
    pub layout: Value,
    pub custom: Value,
    pub key: String,
    pub command: String,
    pub condition: String,
    pub query: String,
    name: String,
    script_name: String,
    script_command: String,
    run_setup: bool,
    removing: bool,
    pub info: Value,
    pub metrics: metrics::Metrics,
    pub accounts: accounts::Accounts,
    access: access::Page,
    connect: connect::Page,
    peers: peers::Page,
    provider_edit: Option<providers::Editor>,
    pub(crate) codex_check: providers::Check,
    provider_setup: Option<setup::Panel>,
    pub tasks: tasks::Tasks,
    pub flows: flows::Flows,
    agents: agents::Agents,
    writing: generation::Writing,
    sessions: sessions::Sessions,
    registry: registry::View,
}

impl Settings {
    pub fn new(data: &Value) -> Self {
        // Migrate the old checkbox without losing the rest of a saved desktop profile.
        let mut prefs = data["preferences"].clone();
        if let Some(map) = prefs.as_object_mut() {
            if !map.contains_key("locale")
                && let Some(lang) = map
                    .get("uiLanguage")
                    .or_else(|| map.get("language"))
                    .cloned()
            {
                map.insert("locale".into(), lang);
            }
            let legacy = map.remove("send_enter");
            let shortcut = match map.get("sendShortcut").and_then(Value::as_str) {
                Some(value) => SendShortcut::parse(value),
                None if legacy == Some(Value::Bool(false)) => SendShortcut::Modified,
                None => SendShortcut::Enter,
            };
            map.insert("sendShortcut".into(), shortcut.key().into());
        }
        Self {
            prefs: serde_json::from_value(prefs).unwrap_or_default(),
            ..Default::default()
        }
    }
    pub fn apply(&mut self, ctx: &Context) {
        crate::locale::activate(self.prefs.locale);
        let dark = match self.prefs.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => ctx.system_theme() == Some(egui::Theme::Dark),
        };
        let scale = self.prefs.scale.clamp(0.75, 1.5);
        let next = (dark, self.prefs.tint, scale.to_bits());
        if self.applied == Some(next) {
            return;
        }
        apply(ctx, dark, self.prefs.tint);
        if self.applied.is_none_or(|last| last.2 != next.2) {
            ctx.set_zoom_factor(scale);
        }
        self.applied = Some(next);
    }
}
pub fn heading(ui: &mut Ui, title: &str) {
    ui.add_space(9.);
    ui.label(RichText::new(title).size(16.).strong());
    ui.add_space(2.);
}

impl App {
    pub fn receive_settings(&mut self, job: Job, data: Value) {
        match job {
            Job::ProviderSettings => {
                self.settings.provider_edit = None;
                self.config["settings"] = data;
                self.load(Job::Config, "server.getConfig", json!({}));
            }
            Job::Settings => {
                self.config["settings"] = data;
                self.load(Job::Config, "server.getConfig", json!({}));
            }
            Job::CustomKeys => self.settings.custom = data,
            Job::Layout => self.settings.layout = data,
            Job::Scan => self.settings.scan = data,
            Job::UpdateProject => {
                if data["deletedAt"].is_string() {
                    self.settings.visible = false;
                    let other = rows(&self.shell, "threads")
                        .iter()
                        .find(|t| t["projectId"] != data["id"]);
                    if let Some(t) = other {
                        self.switch(s(t, "projectId").to_owned(), s(t, "id").to_owned());
                    } else {
                        self.new_scratch();
                    }
                } else {
                    self.settings.updated_workspace(data);
                    self.scan_workspace();
                }
            }
            Job::MoveThread => {
                self.settings.visible = false;
                self.switch(s(&data, "projectId").into(), self.thread.clone());
            }
            _ => {}
        }
    }

    pub fn open_settings(&mut self, tab: usize) {
        if !self.settings.visible || self.settings.tab != tab {
            self.leave_registry_visit();
            self.settings.sessions.leave_visit();
        }
        self.settings.enter_form_tab(tab);
        self.settings.codex_check.clear();
        self.settings.visible = true;
        self.settings.tab = tab;
        if tab != 2 {
            self.settings.writing = Default::default();
            self.settings.provider_setup = None;
        }
        if tab != 1 {
            self.settings.sessions = Default::default();
        }
        if tab != 6 {
            self.settings.accounts.leave();
        }
        if tab == 11 {
            self.inspect_devices();
        } else {
            self.leave_device_settings();
        }
        if tab == 10 {
            self.refresh_access();
        } else {
            self.settings.access.leave();
            self.settings.peers.leave();
            self.leave_connect();
        }
        self.settings.metrics.collector = None;
        if tab == 5 {
            self.refresh_metrics();
        }
        if tab == 6 {
            self.load_usage();
        }
        if tab == 7 {
            self.load(Job::HookListener, "desktop.webhooks", json!({}));
            self.refresh_tasks();
        }
        if tab == 8 {
            self.refresh_flows(true);
        }
        if tab == 9 {
            self.load_agent_tools();
        } else {
            self.reset_agent_tools();
        }
        if tab == 1 && !self.archived {
            let after = self.jobs.last_issued();
            let (editor, target) = self.project_parts();
            editor.bind_project(&target, after);
        } else {
            self.settings.park_project();
        }
        self.settings.query.clear();
        self.load(Job::CustomKeys, "desktop.customShortcuts", json!({}));
        if self.project_visit().is_some() {
            self.load_project_layout();
        }
        self.scan_workspace();
        self.load(Job::Config, "server.getConfig", json!({}));
    }

    fn load_project_layout(&mut self) {
        self.project_request(
            Job::Layout,
            "workspace.layoutCommands",
            json!({"projectId":self.project}),
        );
    }

    pub fn settings_window(&mut self, ctx: &Context) {
        if !self.settings.visible {
            nav::clear_search(ctx);
            if self.settings.workspace.is_object() {
                self.settings.park_project();
            }
            self.settings.codex_check.clear();
            self.observe_form_edits();
            return;
        }
        let mut open = true;
        let mut close_usage = false;
        nav::show(ctx, self.settings.tab, &mut open, |ui, height, next| {
            if let Some(tab) = next {
                self.open_settings(tab);
            }
            egui::ScrollArea::vertical()
                .id_salt((
                    "prefs",
                    self.settings.tab,
                    self.settings.tasks.editor.is_some(),
                    self.settings.flows.page(),
                ))
                .max_height(height)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.);
                    if let Some(org) = Policy::from_config(&self.config).organization() {
                        caption(
                            ui,
                            &crate::locale::message!(
                                "Managed by {org}.",
                                "{org}에서 관리하는 환경입니다."
                            ),
                        );
                    }
                    match self.settings.tab {
                        0 => self.general(ui),
                        1 => self.project_settings(ui),
                        2 => self.provider_settings(ui),
                        3 => self.shortcut_settings(ui),
                        4 => self.appearance(ui),
                        6 => {
                            close_usage = self.usage_toggle(ui);
                            if !close_usage {
                                self.usage_screen(ui);
                            }
                        }
                        7 => self.task_screen(ui),
                        8 => self.flows_screen(ui),
                        9 => self.agent_tools_screen(ui),
                        10 => self.connections_screen(ui),
                        11 => self.device_options(ui),
                        12 => self.voice_options(ui),
                        _ => {
                            self.about(ui);
                            self.diagnostics_screen(ui);
                        }
                    }
                });
        });
        if !open || close_usage {
            nav::clear_search(ctx);
            self.settings.codex_check.clear();
            self.settings.visible = false;
            self.leave_device_settings();
            self.settings.metrics.collector = None;
            self.reset_agent_tools();
            self.settings.writing = Default::default();
            self.settings.provider_setup = None;
            self.settings.accounts.leave();
            self.settings.access.leave();
            self.settings.peers.leave();
            self.leave_connect();
            self.settings.park_project();
        }
        self.observe_form_edits();
    }

    fn general(&mut self, ui: &mut Ui) {
        use crate::locale::tr;
        use general_rows::{choices, pressed, section};
        ui.add_space(8.);
        section(ui, tr("Notifications", "알림"), |rows| {
            rows.toggle(
                "notifications",
                tr("Thread notifications", "대화 알림"),
                tr(
                    "Notify me when a response finishes or approval is needed while the window is in the background.",
                    "창이 뒤에 있을 때 응답 완료 및 승인 필요 시 창 표시줄에서 알립니다.",
                ),
                &mut self.settings.prefs.notifications,
                None,
            );
        });
        section(ui, tr("Display", "표시"), |rows| {
            rows.language(&mut self.settings.prefs.locale);
        });
        section(ui, tr("Chat", "대화"), |rows| {
            let mut suggest = self.config["settings"]["promptSuggestionsEnabled"] == true;
            if rows.toggle(
                "promptSuggestionsEnabled",
                tr("Follow-up suggestions", "다음 메시지 추천"),
                tr(
                    "Suggest a follow-up after each response (may use more model credits)",
                    "답변 뒤에 다음 메시지 추천 (모델 사용량이 추가될 수 있음)",
                ),
                &mut suggest,
                Policy::from_config(&self.config).setting("promptSuggestionsEnabled"),
            ) {
                self.load(
                    Job::Settings,
                    "server.updateSettings",
                    json!({"patch":{"promptSuggestionsEnabled":suggest}}),
                );
            }
            let p = &mut self.settings.prefs;
            rows.block(|ui| {
                choices(
                    ui,
                    tr("Send shortcut", "전송 단축키"),
                    tr("Shift + Enter for a new line", "Shift + Enter로 줄바꿈"),
                    &mut p.send_shortcut,
                    &[
                        (SendShortcut::Enter, "Enter", true),
                        (
                            SendShortcut::Multiline,
                            &crate::locale::message!(
                                "{MOD_ENTER} for multiline messages",
                                "여러 줄일 때만 {MOD_ENTER}"
                            ),
                            true,
                        ),
                        (
                            SendShortcut::Modified,
                            &crate::locale::message!("Always use {MOD_ENTER}", "항상 {MOD_ENTER}"),
                            true,
                        ),
                    ],
                );
            });
            rows.toggle(
                "auto-title",
                tr("Automatic thread titles", "대화 제목 자동 생성"),
                tr(
                    "Name threads from the first message (one extra model request)",
                    "첫 메시지로 대화 제목 자동 생성 (모델 요청 1회 추가)",
                ),
                &mut p.auto_title,
                None,
            );
            rows.toggle(
                "tool-calls",
                tr(
                    "Show tool calls and commands",
                    "도구 호출과 명령 실행 내역 표시",
                ),
                "",
                &mut p.show_tools,
                None,
            );
            rows.block(|ui| {
                let policy = Policy::from_config(&self.config);
                let locked = policy.setting("defaultRuntimeMode");
                let current = self.config["settings"]["defaultRuntimeMode"]
                    .as_str()
                    .unwrap_or("approval-required");
                let mut mode = current;
                let modes = [
                    ("approval-required", tr("Ask for approval", "승인 필요")),
                    ("auto-accept-edits", tr("Allow edits", "편집 허용")),
                    ("auto", tr("Auto review", "자동 검토")),
                    ("full-access", tr("Full access", "전체 접근")),
                ]
                .map(|(key, label)| (key, label, locked.is_none() && !policy.mode_denied(key)));
                choices(
                    ui,
                    tr("New thread permissions", "새 대화 권한"),
                    "",
                    &mut mode,
                    &modes,
                );
                lock_note(ui, locked.or_else(|| policy.ceiling()));
                let full_access = mode == "full-access";
                if mode != current {
                    self.load(
                        Job::Settings,
                        "server.updateSettings",
                        json!({"patch":{"defaultRuntimeMode":mode}}),
                    );
                }
                if full_access {
                    ui.colored_label(
                        error_color(),
                        tr(
                            "New threads can run commands without asking you first.",
                            "새 대화에서 별도 승인 없이 명령을 실행할 수 있습니다.",
                        ),
                    );
                }
            });
        });
        section(ui, tr("Agent feedback", "에이전트 피드백"), |rows| {
            rows.block(|ui| {
                let previous = self.config["settings"]["agentFeedback"]["mode"]
                    .as_str()
                    .unwrap_or("off");
                let mut mode = previous;
                let feedback_lock = Policy::from_config(&self.config).setting("agentFeedback.mode");
                let enabled = feedback_lock.is_none();
                choices(
                    ui,
                    tr("Send reports", "보고서 전송"),
                    "",
                    &mut mode,
                    &[
                        ("off", tr("Off", "사용 안 함"), enabled),
                        ("on-request", tr("On request", "내가 요청할 때"), enabled),
                        ("auto", tr("Automatic", "자동"), enabled),
                    ],
                );
                lock_note(ui, feedback_lock);
                if let Some(destination) = self.config["feedbackDestination"].as_str() {
                    caption(
                        ui,
                        &crate::locale::message!("Destination: {destination}", "전송 대상  {destination}"),
                    );
                    caption(
                        ui,
                        crate::locale::tr(
                            "Automatic reports include categories and tool names only. Conversation text is included only when you select it.",
                            "자동 보고는 분류와 도구 이름만 전송합니다. 대화 본문은 직접 선택한 경우에만 포함됩니다.",
                        ),
                    );
                } else {
                    caption(
                        ui,
                        crate::locale::tr(
                            "No reporting server is configured. Reports stay on this device.",
                            "전송 서버가 설정되지 않았습니다. 보고서는 이 기기에만 저장됩니다.",
                        ),
                    );
                }
                if mode != previous {
                    self.load(
                        Job::Settings,
                        "server.updateSettings",
                        json!({"patch":{"agentFeedback":{"mode":mode}}}),
                    );
                }
            });
        });
        section(ui, tr("Workspace", "작업 폴더"), |card| {
            card.block(|ui| {
                ui.horizontal_wrapped(|ui| {
                    if pressed(&button(
                        ui,
                        Icon::Folder,
                        crate::locale::tr("Open an existing folder", "기존 폴더 열기"),
                        false,
                    )) {
                        self.settings.visible = false;
                        self.pick_folder();
                    }
                    // Scratch and named creation share one in-flight reply owner.
                    if self.jobs.busy(Job::NewProject) {
                        ui.disable();
                    }
                    if pressed(&button(
                        ui,
                        Icon::Plus,
                        crate::locale::tr("Start without a project", "프로젝트 없이 시작"),
                        false,
                    )) {
                        self.new_scratch();
                    }
                });
                ui.horizontal(|ui| {
                    let create = tr("Create project", "프로젝트 만들기");
                    let button_width = ui
                        .painter()
                        .layout_no_wrap(
                            create.into(),
                            egui::TextStyle::Button.resolve(ui.style()),
                            ink(),
                        )
                        .size()
                        .x
                        .ceil()
                        + 2. * ui.spacing().button_padding.x;
                    let width =
                        (ui.available_width() - button_width - ui.spacing().item_spacing.x - 2.)
                            .clamp(48., ui.spacing().text_edit_width);
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.name)
                            .desired_width(width)
                            .hint_text(crate::locale::tr("New project name", "새 프로젝트 이름")),
                    );
                    let ready =
                        !self.settings.name.trim().is_empty() && !self.jobs.busy(Job::NewProject);
                    let submit = ui.add_enabled(ready, egui::Button::new(create));
                    if pressed(&submit)
                        || ready
                            && field.lost_focus()
                            && field.interact_rect.is_positive()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        self.request_project(true);
                    }
                });
                caption(ui, s(&self.config, "newProjectsRoot"));
            });
        });
        section(ui, tr("External editor", "외부 편집기"), |card| {
            card.block(|ui| {
                egui::ComboBox::from_id_salt("favorite-editor")
                    .selected_text(&self.settings.prefs.editor)
                    .show_ui(ui, |ui| {
                        for editor in rows(&self.config, "availableEditors")
                            .iter()
                            .filter_map(Value::as_str)
                        {
                            ui.selectable_value(
                                &mut self.settings.prefs.editor,
                                editor.into(),
                                editor,
                            );
                        }
                    });
                if pressed(&ui.button(tr("Open current folder", "현재 폴더 열기"))) {
                    self.open_editor();
                }
            });
        });
    }

    pub fn open_editor(&mut self) {
        self.load(
            Job::Mutate,
            "shell.openInEditor",
            json!({"cwd":self.cwd(),"editor":self.settings.prefs.editor}),
        );
    }

    pub fn new_scratch(&mut self) {
        self.request_project(false);
    }

    pub fn update_project(&mut self, mut patch: Value) {
        patch["type"] = json!("project.update");
        patch["projectId"] = json!(self.project);
        patch["commandId"] = json!(id());
        self.project_request(Job::UpdateProject, "projects.mutate", patch);
    }

    fn project_settings(&mut self, ui: &mut Ui) {
        if self.session_import(ui) {
            return;
        }
        let Some(visit) = self.project_visit() else {
            self.settings.park_project();
            caption(
                ui,
                crate::locale::tr(
                    "Check your current project, then reopen the Project tab.",
                    "현재 프로젝트를 확인한 뒤 프로젝트 탭을 다시 여세요.",
                ),
            );
            return;
        };
        // Never reuse a closed editor's implicit widget IDs or undo history.
        ui.push_id(visit, |ui| self.project_form(ui));
    }

    fn project_form(&mut self, ui: &mut Ui) {
        let root = s(&self.settings.workspace, "workspaceRoot").to_owned();
        heading(
            ui,
            crate::locale::tr("Project information", "프로젝트 정보"),
        );
        caption(ui, &root);
        ui.horizontal_wrapped(|ui| {
            let busy = self.jobs.busy(Job::UpdateProject);
            let (editor, target) = self.project_parts();
            if let Some(title) = editor.project_title(ui, &target, busy) {
                self.update_project(json!({"title":title}));
            }
            let mut pinned = self.settings.workspace["pinnedAt"].is_string();
            if ui
                .checkbox(&mut pinned, crate::locale::tr("Pin to top", "상단 고정"))
                .changed()
            {
                self.update_project(json!({"pinned":pinned}));
            }
            let mut tree = self.settings.workspace["defaultThreadEnvMode"] == "worktree";
            if ui
                .checkbox(
                    &mut tree,
                    crate::locale::tr("Use a worktree for new threads", "새 대화는 워크트리에서"),
                )
                .changed()
            {
                self.update_project(
                    json!({"defaultThreadEnvMode":if tree{"worktree"}else{"local"}}),
                );
            }
        });
        ui.separator();
        heading(
            ui,
            crate::locale::tr("Linked folders and repositories", "연결된 폴더 및 저장소"),
        );
        for folder in rows(&self.tools.review.folders, "folders").to_vec() {
            if !self.settings.project_folder(&folder) {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                let path = s(&folder, "path");
                chip(
                    ui,
                    s(&folder, "state"),
                    if folder["state"] == "missing" {
                        error_color()
                    } else {
                        success()
                    },
                );
                ui.label(s(&folder, "name")).on_hover_text(path);
                if folder["discovered"] == true {
                    caption(ui, crate::locale::tr("Detected automatically", "자동 감지"));
                } else if ui
                    .small_button(crate::locale::tr("Unlink", "연결 해제"))
                    .clicked()
                {
                    self.update_project(json!({"untrackFolders":[path]}));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(crate::locale::tr("Add folder", "폴더 추가"))
                .clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.project_request(
                    Job::GrantFolder,
                    "",
                    json!({"path":path,"projectId":self.project,"commandId":id()}),
                );
            }
            if ui
                .button(crate::locale::tr(
                    "Find workspace files",
                    "워크스페이스 파일 찾기",
                ))
                .clicked()
            {
                self.project_request(
                    Job::Scan,
                    "workspace.scanFolders",
                    json!({"workspaceRoot":root}),
                );
            }
        });
        if !self.settings.scan.is_null() {
            if self.settings.scan["codeWorkspaceFile"].is_null() {
                caption(
                    ui,
                    crate::locale::tr(
                        "No .code-workspace files found.",
                        ".code-workspace 파일이 없습니다.",
                    ),
                );
            }
            for f in rows(&self.settings.scan, "folders")
                .to_vec()
                .iter()
                .filter(|f| f["source"] == "code-workspace")
            {
                if ui
                    .button(crate::locale::message!(
                        "Import {}",
                        "{} 가져오기",
                        s(f, "name")
                    ))
                    .clicked()
                {
                    self.update_project(
                        json!({"trackFolders":[{"name":f["name"],"path":f["path"]}]}),
                    );
                }
            }
        }
        let commands = rows(&self.settings.layout, "commands").to_vec();
        let locked = !commands.is_empty()
            && lock_note(
                ui,
                Policy::from_config(&self.config).denial("worktreeLayoutCommands"),
            );
        for layout in commands {
            ui.horizontal_wrapped(|ui|{
                ui.monospace(format!("{}   {}",s(&layout,"kind"),s(&layout,"command")));
                let mut approve=layout["approved"]==true;
                if ui.add_enabled(!locked,egui::Checkbox::new(&mut approve,crate::locale::tr("Allow worktree scripts", "워크트리 스크립트 허용"))).changed(){
                    self.project_request(Job::Layout,"workspace.approveLayoutCommands",json!({"projectId":self.project,
                        "approvals":[{"kind":layout["kind"],"command":approve.then_some(&layout["command"])}]}));
                }
            });
        }
        ui.separator();
        heading(
            ui,
            crate::locale::tr("Project scripts", "프로젝트 스크립트"),
        );
        let mut scripts = rows(&self.settings.workspace, "scripts").to_vec();
        let mut remove = None;
        for (i, script) in scripts.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(s(script, "name"))
                    .on_hover_text(s(script, "command"));
                if ui
                    .small_button(crate::locale::tr("Run in terminal", "터미널에서 실행"))
                    .clicked()
                    && self.project_visit().is_some()
                {
                    self.settings.visible = false;
                    self.new_terminal(None, Some(s(script, "command").to_owned()));
                }
                if ui
                    .small_button(crate::locale::tr("Delete", "삭제"))
                    .clicked()
                {
                    remove = Some(i);
                }
            });
        }
        if let Some(index) = remove {
            scripts.remove(index);
            self.update_project(json!({"scripts":scripts}));
        }
        ui.horizontal_wrapped(|ui|{
            ui.add(egui::TextEdit::singleline(&mut self.settings.script_name).hint_text(crate::locale::tr("Script name", "스크립트 이름")).desired_width(150.));
            ui.add(egui::TextEdit::singleline(&mut self.settings.script_command).hint_text(crate::locale::tr("Command to run", "실행할 명령")).desired_width(280.));
            ui.checkbox(&mut self.settings.run_setup,crate::locale::tr("Run on worktree creation", "워크트리 생성 시 실행"));
            if ui.add_enabled(!self.settings.script_name.trim().is_empty()&&!self.settings.script_command.trim().is_empty(),egui::Button::new(crate::locale::tr("Add", "추가"))).clicked(){
                scripts.push(json!({"id":id(),"icon":"play","name":std::mem::take(&mut self.settings.script_name),
                    "command":std::mem::take(&mut self.settings.script_command),"runOnWorktreeCreate":self.settings.run_setup}));
                self.update_project(json!({"scripts":scripts}));
            }
        });
        ui.separator();
        heading(
            ui,
            crate::locale::tr(
                "Move this thread to a different folder",
                "현재 대화의 작업 폴더 이동",
            ),
        );
        ui.horizontal_wrapped(|ui| {
            let mut target = None;
            ui.menu_button(
                crate::locale::tr("Choose a project", "프로젝트 선택"),
                |ui| {
                    for project in rows(&self.shell, "projects") {
                        if ui.button(s(project, "title")).clicked() {
                            target = Some(json!({"type":"project","projectId":project["id"]}));
                            ui.close();
                        }
                    }
                    if ui
                        .button(crate::locale::tr(
                            "Move to a temporary folder",
                            "임시 폴더로 이동",
                        ))
                        .clicked()
                    {
                        target = Some(json!({"type":"scratch"}));
                        ui.close();
                    }
                },
            );
            if let Some(target) = target {
                self.project_request(
                    Job::MoveThread,
                    "threads.moveWorkspace",
                    json!({"threadId":self.thread,"target":target}),
                );
            }
            if self.config["scratchWorkspaceRoot"] == root
                && ui
                    .button(crate::locale::tr(
                        "Turn this thread into a project",
                        "이 대화를 프로젝트로 전환",
                    ))
                    .clicked()
            {
                self.project_request(
                    Job::MoveThread,
                    "projects.createFromThread",
                    json!({"threadId":self.thread}),
                );
            }
        });
        caption(
            ui,
            crate::locale::tr(
                "The session will restart in the new folder. Existing files will stay where they are.",
                "이동한 대화는 새 폴더에서 세션을 다시 시작합니다. 기존 파일은 그대로 남습니다.",
            ),
        );
        ui.separator();
        if !self.settings.removing {
            if ui
                .button(crate::locale::tr(
                    "Remove from project list…",
                    "프로젝트 목록에서 제거…",
                ))
                .clicked()
            {
                self.settings.removing = true;
            }
        } else {
            ui.colored_label(
                error_color(),
                crate::locale::tr(
                    "Stored threads will also disappear from the list. Files will stay on disk.",
                    "여기에 저장된 대화도 목록에서 사라집니다. 디스크의 파일은 유지됩니다.",
                ),
            );
            ui.horizontal(|ui|{
                if ui.button(crate::locale::tr("Cancel", "취소")).clicked(){self.settings.removing=false;}
                if ui.button(crate::locale::tr("Confirm removal", "제거 확인")).clicked(){self.project_request(Job::UpdateProject,"projects.mutate",
                    json!({"type":"project.delete","commandId":id(),"projectId":self.project,"force":true}));}
            });
        }
    }

    fn appearance(&mut self, ui: &mut Ui) {
        heading(ui, crate::locale::tr("Appearance", "모양"));
        let p = &mut self.settings.prefs;
        ui.horizontal(|ui| {
            for (v, label) in [
                ("system", crate::locale::tr("System", "시스템")),
                ("light", crate::locale::tr("Light", "밝게")),
                ("dark", crate::locale::tr("Dark", "어둡게")),
            ] {
                ui.selectable_value(&mut p.theme, v.to_owned(), label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::locale::tr("Accent color", "강조색"));
            for [r, g, b] in [
                [61, 91, 203],
                [104, 74, 198],
                [16, 133, 110],
                [190, 88, 55],
                [189, 71, 136],
            ] {
                if ui
                    .add(
                        egui::Button::new("")
                            .fill(egui::Color32::from_rgb(r, g, b))
                            .min_size(vec2(26., 26.)),
                    )
                    .clicked()
                {
                    p.tint = [r, g, b];
                }
            }
            ui.color_edit_button_srgb(&mut p.tint);
        });
        ui.add(
            egui::Slider::new(&mut p.scale, 0.8..=1.45)
                .step_by(0.05)
                .text(crate::locale::tr("Zoom", "화면 배율")),
        );
        ui.add(
            egui::Slider::new(&mut p.terminal_font, 10.0..=22.0)
                .step_by(1.)
                .text(crate::locale::tr("Terminal font size", "터미널 글꼴")),
        );
        p.chat_width.controls(ui);
        ui.horizontal_wrapped(|ui| {
            use crate::locale::tr;
            ui.label(tr("Default diff file state", "변경 파일 기본 상태"));
            ui.selectable_value(&mut p.diff_files_collapsed, true, tr("Collapsed", "접힘"));
            ui.selectable_value(&mut p.diff_files_collapsed, false, tr("Expanded", "펼침"));
        });
        ui.checkbox(
            &mut p.grouped,
            crate::locale::tr("Group threads by project", "프로젝트별로 대화 묶기"),
        );
        ui.checkbox(
            &mut p.compact,
            crate::locale::tr("Compact sidebar", "간결한 사이드바"),
        );
        if ui
            .button(crate::locale::tr("Reset appearance", "모양 초기화"))
            .clicked()
        {
            let initial = Preferences::default();
            p.tint = initial.tint;
            p.theme = initial.theme;
            p.scale = initial.scale;
            p.terminal_font = initial.terminal_font;
            p.chat_width = initial.chat_width;
            p.diff_files_collapsed = initial.diff_files_collapsed;
        }
    }

    fn about(&mut self, ui: &mut Ui) {
        heading(ui, "Athena");
        caption(
            ui,
            crate::locale::tr(
                "This unofficial build is derived from T3 Code. It is not made or supported by T3 Tools, Inc.",
                "T3 Code에서 파생된 비공식 빌드입니다. T3 Tools, Inc.에서 제작하거나 지원하는 제품이 아닙니다.",
            ),
        );
        ui.label(crate::locale::message!(
            "Unofficial local build {}   /   Protocol {}",
            "비공식 로컬 빌드 {}   /   프로토콜 {}",
            env!("CARGO_PKG_VERSION"),
            self.config["environment"]["orchestrationProtocolVersion"]
        ));
        caption(ui, s(&self.config, "cwd"));
        caption(ui, s(&self.config, "keybindingsConfigPath"));
        self.diagnostic_actions(ui);
        self.feedback_form(ui);
        if ui
            .button(crate::locale::tr(
                "Check system usage",
                "시스템 사용량 확인",
            ))
            .clicked()
        {
            self.load(Job::System, "server.getHostResources", json!({}));
        }
        if self.settings.info["cpuCount"].is_number() {
            let v = &self.settings.info;
            ui.label(crate::locale::message!(
                "CPUs: {}  ·  Available memory: {:.1} GB",
                "CPU {}개  ·  사용 가능한 메모리 {:.1} GB",
                v["cpuCount"],
                v["availableMemoryBytes"].as_f64().unwrap_or_default() / 1e9
            ));
        }
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn migrates_the_old_checkbox_and_round_trips_all_three_modes() {
        for (mut fields, expected) in [
            (json!({}), SendShortcut::Enter),
            (json!({"send_enter":true}), SendShortcut::Enter),
            (json!({"send_enter":false}), SendShortcut::Modified),
            (
                json!({"send_enter":false,"sendShortcut":"enter"}),
                SendShortcut::Enter,
            ),
            (
                json!({"sendShortcut":"mod-enter-multiline"}),
                SendShortcut::Multiline,
            ),
            (json!({"sendShortcut":"future-mode"}), SendShortcut::Enter),
        ] {
            fields["theme"] = json!("dark");
            let prefs = Settings::new(&json!({"preferences":fields})).prefs;
            assert_eq!(prefs.send_shortcut, expected);
            assert_eq!(prefs.theme, "dark");
            let stored = json!({"preferences":prefs});
            assert_eq!(stored["preferences"]["sendShortcut"], expected.key());
            assert!(stored["preferences"].get("send_enter").is_none());
            assert_eq!(Settings::new(&stored).prefs.send_shortcut, expected);
        }
    }
}

#[cfg(test)]
mod policy_ui_tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};

    // Exercise the real egui widget, including pointer hit testing. No
    // desktop session, actual user profile or external provider required.
    fn click(config: &Value) -> (bool, bool) {
        let ctx = Context::default();
        let mut value = false;
        let mut changed = false;
        let mut position = egui::Pos2::ZERO;
        for frame in 0..3 {
            let mut input = RawInput::default();
            if frame != 0 {
                input.events = vec![
                    Event::PointerMoved(position),
                    Event::PointerButton {
                        pos: position,
                        button: PointerButton::Primary,
                        pressed: frame == 1,
                        modifiers: Modifiers::default(),
                    },
                ];
            }
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    position = ui.next_widget_position() + egui::vec2(9., 9.);
                    changed |= managed_checkbox(
                        ui,
                        config,
                        "promptSuggestionsEnabled",
                        &mut value,
                        "Suggestions",
                    );
                });
            });
            if frame == 2 {
                let note = output.shapes.iter().any(|shape| {
                    matches!(&shape.shape,egui::Shape::Text(text) if text.galley.text().contains("Lab"))
                });
                assert_eq!(value, changed);
                return (changed, note);
            }
        }
        unreachable!()
    }

    #[test]
    fn managed_setting_renders_a_reason_and_does_not_emit_a_change() {
        let config = json!({"managedPolicy":{"organization":"Lab","lockedSettings":["promptSuggestionsEnabled"]}});
        assert_eq!(click(&config), (false, true));
        let sibling =
            json!({"managedPolicy":{"organization":"Lab","lockedSettings":["defaultRuntimeMode"]}});
        assert_eq!(click(&sibling), (true, false));
        assert_eq!(click(&json!({})), (true, false));
    }
}
