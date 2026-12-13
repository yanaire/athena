//! ACP catalog, account-specific session history and backend configuration.
use super::*;
use crate::locale::{message, tr};
use forms::{card, date};
use zeroize::Zeroize;
mod visit;
use visit::{Scope, Visit};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Operation {
    Search,
    Prepare,
    Register,
    Uninstall,
    List,
    Delete,
    Import,
    Providers,
    Save,
    Disable,
}
use Operation::*;
impl Operation {
    fn scoped(self) -> bool {
        matches!(self, Prepare | Uninstall | Register | Import)
    }
    fn method(self) -> &'static str {
        match self {
            Search => "server.searchAcpRegistry",
            Prepare => "server.prepareAcpRegistryAgent",
            Register => "server.updateSettings",
            Uninstall => "server.uninstallAcpRegistryManagedBinary",
            List => "server.listAcpRegistrySessions",
            Import => "server.importAcpRegistrySession",
            Delete => "server.deleteAcpRegistrySession",
            Providers => "server.listAcpRegistryProviders",
            Save => "server.setAcpRegistryProvider",
            Disable => "server.disableAcpRegistryProvider",
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    open: bool,
    query: String,
    results: Value,
    selected: Value,
    instance: String,
    name: String,
    agent_id: String,
    project: String,
    sessions: Value,
    pages: Vec<Value>,
    backends: Value,
    edit: Option<Backend>,
    settings: bool,
    busy: Option<Operation>,
    error: String,
    message: Option<(&'static str, &'static str)>,
    confirm: String,
    visit: Visit,
}
struct Backend {
    id: String,
    base: String,
    protocol: String,
    supported: Vec<String>,
    headers: Vec<(String, String)>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        for (_, v) in &mut self.headers {
            v.zeroize();
        }
    }
}

enum Event {
    Send(Operation, Value),
    Open(String),
    Login,
    RegisterPrepared,
    Edit(Value),
    Next(Value),
    Prev,
}

fn field(ui: &mut Ui, name: &str, value: &mut String) -> bool {
    ui.label(name);
    ui.add(
        egui::TextEdit::singleline(value)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(10, 7)),
    )
    .changed()
}

impl Backend {
    fn new(v: &Value) -> Self {
        let supported = rows(v, "supported")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let protocol = v["current"]["apiType"]
            .as_str()
            .or(supported.first().map(String::as_str))
            .unwrap_or_default()
            .to_owned();
        Self {
            id: s(v, "providerId").into(),
            base: s(&v["current"], "baseUrl").into(),
            protocol,
            supported,
            headers: vec![],
        }
    }
    fn show(&mut self, ui: &mut Ui, input: &mut Value) -> (bool, bool) {
        let mut done = (false, false);
        card(ui, |ui| {
            ui.strong(message!("{} provider settings", "{} 연결 설정", self.id));
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Protocol", "API 방식"));
                for protocol in &self.supported {
                    ui.selectable_value(&mut self.protocol, protocol.clone(), protocol);
                }
            });
            field(ui, tr("Base URL", "기본 주소"), &mut self.base);
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("Request headers", "요청 헤더"));
                if self.headers.len() < 64
                    && button(ui, Icon::Plus, tr("Add", "추가"), false).clicked()
                {
                    self.headers.push(Default::default());
                }
            });
            let mut remove = None;
            for (idx, (key, value)) in self.headers.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(key)
                            .desired_width(154.)
                            .hint_text("Authorization")
                            .char_limit(128),
                    );
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .desired_width((ui.available_width() - 63.).max(110.))
                            .hint_text("Bearer …")
                            .password(true)
                            .char_limit(8192),
                    );
                    if ui.button(tr("Delete", "삭제")).clicked() {
                        remove = Some(idx);
                    }
                });
            }
            if let Some(i) = remove {
                let mut removed = self.headers.remove(i);
                removed.1.zeroize();
            }
            caption(
                ui,
                tr(
                    "Headers are sent to the agent. Previously saved values are never read back.",
                    "헤더는 에이전트에 전달됩니다. 기존에 저장된 값은 읽어 오지 않습니다.",
                ),
            );
            let valid = !self.protocol.is_empty()
                && !self.base.trim().is_empty()
                && self
                    .headers
                    .iter()
                    .all(|(k, v)| !k.trim().is_empty() && !v.is_empty());
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(valid, |ui| primary(ui, Icon::Check, tr("Save", "저장")))
                    .inner
                    .clicked()
                {
                    input["providerId"] = json!(self.id);
                    input["apiType"] = json!(self.protocol);
                    input["baseUrl"] = json!(self.base.trim());
                    if !self.headers.is_empty() {
                        input["headers"] = json!({});
                        for (k, v) in &self.headers {
                            input["headers"][k.trim()] = json!(v);
                        }
                    }
                    done.0 = true;
                }
                done.1 = ui.button(tr("Cancel", "취소")).clicked();
            });
        });
        done
    }
}

impl View {
    fn unused_id(config: &Value, key: &str) -> bool {
        key.len() <= 64
            && key.starts_with(|c: char| c.is_ascii_alphabetic())
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            && !rows(config, "providers")
                .iter()
                .any(|p| p["instanceId"] == key)
    }

    fn base(&self) -> Value {
        json!({"instanceId":self.instance,"projectId":self.project})
    }
    fn register(&self) -> Value {
        json!({"patch":{},"providerInstanceMutation":{"instanceId":self.instance.trim(),"operation":"create",
            "instance":{"driver":"acpRegistry","displayName":self.name.trim(),"enabled":true,"config":{
                "source":"registry","agentId":self.selected["id"],"distribution":"auto","commandArgs":[]}}}})
    }

    fn search(&mut self, ui: &mut Ui, config: &Value) -> Option<Event> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 102.).max(110.);
            let entry = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(width)
                    .hint_text(tr(
                        "Search agents by name, author, or description",
                        "에이전트 이름, 제작자 또는 설명 검색",
                    ))
                    .margin(egui::Margin::symmetric(10, 8))
                    .char_limit(120),
            );
            if button(ui, Icon::Search, tr("Search", "검색"), false).clicked()
                || entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                action = Some(Event::Send(
                    Search,
                    json!({"query":self.query.trim(),"limit":512}),
                ));
            }
        });
        if self.selected.is_object() {
            let row = &self.selected;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(s(row, "name"));
                    chip(ui, s(row, "version"), muted());
                    chip(ui, s(row, "distribution"), muted());
                    if row["integrity"] == "sha256" {
                        chip(ui, "SHA-256", success());
                    }
                });
                ui.label(s(row, "description"));
                ui.horizontal_wrapped(|ui| {
                    for (k, label) in [
                        ("website", tr("Website", "웹사이트")),
                        ("repository", tr("Repository", "저장소")),
                    ] {
                        if let Some(link) = row[k].as_str() {
                            ui.hyperlink_to(label, link);
                        }
                    }
                    if let Some(license) = row["license"].as_str() {
                        caption(ui, license);
                    }
                });
                if field(ui, tr("Display name", "표시 이름"), &mut self.name) {
                    // The final edit and the install click can share a pass.
                    // Don’t retain a copy or hash of a user-entered label.
                    self.visit.invalidate_press();
                    ui.ctx().request_repaint();
                }
                field(ui, tr("Provider ID", "제공자 ID"), &mut self.instance);
                let key = self.instance.trim();
                let policy = Policy::from_config(config);
                let locked = lock_note(ui, policy.setting(&format!("providerInstances.{key}")));
                let valid = Self::unused_id(config, key);
                if !valid {
                    ui.colored_label(
                        error_color(),
                        tr(
                            "Choose an unused ID. Start with a letter (A–Z or a–z) and use only letters, digits, hyphens, or underscores.",
                            "사용하지 않은 ID가 필요합니다. 영문자로 시작하고 영문, 숫자, -와 _를 사용할 수 있습니다.",
                        ),
                    );
                }
                caption(
                    ui,
                    tr(
                        "Installing this agent runs third-party software on this computer. Check the source and version first. The software is stored in an app-specific folder.",
                        "설치하면 외부 제작자의 프로그램이 이 컴퓨터에서 실행됩니다. 출처와 버전을 확인하세요. 앱 전용 폴더에 저장됩니다.",
                    ),
                );
                self.visit.notice(ui);
                ui.horizontal_wrapped(|ui| {
                    let add = self.visit.reviewing();
                    let label = if add {
                        tr("Add provider", "제공자 추가")
                    } else {
                        tr("Install and add", "설치하고 추가")
                    };
                    let enabled = valid
                        && !locked
                        && !policy.driver_denied("acpRegistry")
                        && !self.name.trim().is_empty()
                        && self.visit.ready
                        && (self.visit.preparing() || add);
                    let press = ui
                        .add_enabled_ui(enabled, |ui| primary(ui, Icon::Plus, label))
                        .inner;
                    if self.visit.clicked(press) {
                        action = Some(if add {
                            Event::RegisterPrepared
                        } else {
                            Event::Send(
                                Prepare,
                                json!({
                                    "agentId": row["id"],
                                    "expectedVersion": row["version"],
                                    "expectedDistribution": row["distribution"],
                                }),
                            )
                        });
                    }
                    if ui.button(tr("Back to list", "목록으로")).clicked() {
                        action = Some(Event::Edit(Value::Null));
                    }
                });
            });
            return action;
        }
        let results = rows(&self.results, "agents");
        if self.results.is_null() {
            caption(
                ui,
                tr(
                    "Select Search to find agents in the official ACP Registry that work on this computer.",
                    "검색을 누르면 공식 ACP 레지스트리에서 이 컴퓨터와 호환되는 에이전트를 조회합니다.",
                ),
            );
        } else if results.is_empty() {
            caption(
                ui,
                tr(
                    "No compatible agents found",
                    "일치하는 에이전트가 없습니다.",
                ),
            );
        } else {
            caption(
                ui,
                &message!(
                    "Compatible agents on this computer: {}",
                    "이 컴퓨터에서 사용할 수 있는 에이전트 {}개",
                    results.len()
                ),
            );
        }
        for row in results {
            ui.push_id(s(row, "id"), |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(s(row, "name"));
                        caption(ui, s(row, "version"));
                        chip(ui, s(row, "distribution"), muted());
                        if row["integrity"] == "sha256" {
                            chip(ui, "SHA-256", success());
                        }
                        if button(ui, Icon::Plus, tr("Add", "추가"), false).clicked() {
                            action = Some(Event::Edit(row.clone()));
                        }
                    });
                    ui.label(s(row, "description"));
                    let authors = rows(row, "authors")
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !authors.is_empty() {
                        caption(ui, &authors);
                    }
                })
            });
        }
        action
    }

    fn session_page(&mut self, ui: &mut Ui) -> Option<Event> {
        let mut action = None;
        let page = &self.sessions;
        if page.is_null() {
            return None;
        }
        let copy = page["canLoad"] == true;
        let resume = copy || page["canResume"] == true;
        if !copy && resume {
            caption(
                ui,
                tr(
                    "This agent can resume a session without loading past messages.",
                    "이 에이전트는 과거 메시지 없이 이어서 대화할 수 있습니다.",
                ),
            );
        }
        if !resume {
            caption(
                ui,
                tr(
                    "This agent can’t resume saved sessions.",
                    "이 에이전트는 저장된 세션을 이어서 사용할 수 없습니다.",
                ),
            );
        }
        if rows(page, "sessions").is_empty() {
            caption(
                ui,
                tr(
                    "No sessions started in this project.",
                    "이 프로젝트에서 시작한 세션이 없습니다.",
                ),
            );
        }
        for row in rows(page, "sessions") {
            let id = s(row, "sessionId");
            let mut input = self.base();
            input["sessionId"] = json!(id);
            ui.push_id(id, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(
                            row["title"]
                                .as_str()
                                .unwrap_or(tr("Untitled conversation", "제목 없는 대화")),
                        );
                        caption(ui, &date(&row["updatedAt"]));
                        let existing = row["importedThreadId"].as_str();
                        if let Some(thread) = existing
                            && button(ui, Icon::Chat, tr("Open", "열기"), false).clicked()
                        {
                            action = Some(Event::Open(thread.into()));
                        }
                        if resume
                            && (existing.is_none() || copy && row["nativeHistoryPending"] == true)
                            && self.visit.clicked(button(
                                ui,
                                Icon::Arrow,
                                if copy {
                                    tr("Import history", "기록 가져오기")
                                } else {
                                    tr("Resume", "이어서 대화")
                                },
                                false,
                            ))
                        {
                            action = Some(Event::Send(Import, input.clone()));
                        }
                        if existing.is_none() && page["canDelete"] == true {
                            if self.confirm == format!("delete:{id}") {
                                if ui
                                    .button(
                                        RichText::new(tr(
                                            "Permanently delete native session",
                                            "원본 삭제 확인",
                                        ))
                                        .color(error_color()),
                                    )
                                    .clicked()
                                {
                                    action = Some(Event::Send(Delete, input));
                                }
                                if ui.button(tr("Cancel", "취소")).clicked() {
                                    self.confirm.clear();
                                }
                            } else if ui.button(tr("Delete", "삭제")).clicked() {
                                self.confirm = format!("delete:{id}");
                            }
                        }
                    });
                    caption(ui, id);
                })
            });
        }
        ui.horizontal_wrapped(|ui| {
            if !self.pages.is_empty()
                && button(ui, Icon::Back, tr("Previous", "이전"), false).clicked()
            {
                action = Some(Event::Prev);
            }
            if let Some(next) = page["longNextCursor"]
                .as_str()
                .or(page["nextCursor"].as_str())
                && button(ui, Icon::Arrow, tr("Next", "다음"), false).clicked()
            {
                action = Some(Event::Next(json!(next)));
            }
        });
        action
    }

    fn provider_page(&mut self, ui: &mut Ui) -> Option<Event> {
        let mut action = None;
        let mut input = self.base();
        if let Some(editor) = &mut self.edit {
            let (save, close) = editor.show(ui, &mut input);
            if save {
                return Some(Event::Send(Save, input));
            }
            if close {
                self.edit = None;
            }
            return None;
        }
        if self.backends.is_object() && rows(&self.backends, "providers").is_empty() {
            caption(
                ui,
                tr(
                    "This agent has no configurable providers.",
                    "이 에이전트에 설정 가능한 연결이 없습니다.",
                ),
            );
        }
        for row in rows(&self.backends, "providers") {
            let id = s(row, "providerId");
            ui.push_id(id, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(id);
                        if row["required"] == true {
                            chip(ui, tr("Required", "필수"), muted());
                        }
                        if row["current"].is_object() {
                            chip(ui, s(&row["current"], "apiType"), success());
                        }
                        if ui.button(tr("Edit", "편집")).clicked() {
                            self.edit = Some(Backend::new(row));
                        }
                        if row["required"] != true && row["current"].is_object() {
                            let confirm = self.confirm == format!("disable:{id}");
                            if ui
                                .button(if confirm {
                                    tr("Confirm disable", "연결 해제 확인")
                                } else {
                                    tr("Disable", "연결 해제")
                                })
                                .clicked()
                            {
                                if confirm {
                                    let mut data = input.clone();
                                    data["providerId"] = json!(id);
                                    action = Some(Event::Send(Disable, data));
                                } else {
                                    self.confirm = format!("disable:{id}");
                                }
                            }
                        }
                    });
                    if let Some(url) = row["current"]["baseUrl"].as_str() {
                        caption(ui, url);
                    }
                })
            });
        }
        action
    }

    fn manage(&mut self, ui: &mut Ui, shell: &Value, config: &Value) -> Option<Event> {
        let mut action = None;
        let ready = rows(config, "providers").iter().any(|p| {
            p["instanceId"] == self.instance && p["enabled"] == true && p["installed"] == true
        });
        ui.horizontal_wrapped(|ui| {
            if ready && ui.button(tr("Manage account", "계정 관리")).clicked() {
                action = Some(Event::Login);
            }
            if !self.agent_id.is_empty() {
                if self.visit.clicked(ui.add_enabled(
                    self.visit.ready,
                    egui::Button::new(if ready {
                        tr("Update", "버전 업데이트")
                    } else {
                        tr("Install", "설치")
                    }),
                )) {
                    self.confirm = "update".into();
                }
                if ready
                    && self.visit.clicked(ui.add_enabled(
                        self.visit.ready,
                        egui::Button::new(tr("Remove managed version", "관리 버전 삭제")),
                    ))
                {
                    self.confirm = "uninstall".into();
                }
            }
        });
        if matches!(self.confirm.as_str(), "update" | "uninstall") {
            let update = self.confirm == "update";
            card(ui, |ui| {
                ui.strong(&self.agent_id);
                ui.label(if update {
                    tr("This will install the latest version from the official ACP Registry.", "공식 ACP 레지스트리에 등록된 최신 프로그램을 설치합니다.")
                } else {
                    tr(
                        "This removes the app-managed executable for every instance that uses this agent. Conversations and settings are kept.",
                        "이 에이전트를 사용하는 모든 인스턴스에서 앱이 관리하는 실행 파일이 삭제됩니다. 대화와 설정은 유지됩니다.",
                    )
                });
                ui.horizontal_wrapped(|ui| {
                    if self.visit.clicked(ui.button(if update {
                        tr("Confirm install", "설치 확인")
                    } else {
                        tr("Confirm removal", "삭제 확인")
                    })) {
                        action = Some(Event::Send(
                            if update { Prepare } else { Uninstall },
                            json!({"agentId":self.agent_id}),
                        ));
                    }
                    if ui.button(tr("Cancel", "취소")).clicked() {
                        self.confirm.clear();
                    }
                });
            });
            return action;
        }
        if !ready {
            caption(
                ui,
                tr(
                    "Install and enable the agent to view its sessions.",
                    "세션을 보려면 에이전트를 설치하고 활성화하세요.",
                ),
            );
            return action;
        }
        let before = self.project.clone();
        ui.horizontal_wrapped(|ui| {
            let projects = rows(shell, "projects");
            let title = |p: &Value| {
                p["name"]
                    .as_str()
                    .or(p["title"].as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            let label = projects
                .iter()
                .find(|p| p["id"] == self.project)
                .map(title)
                .unwrap_or_else(|| tr("Select a project", "프로젝트 선택").into());
            egui::ComboBox::from_id_salt("acp-project")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for p in projects {
                        ui.selectable_value(&mut self.project, s(p, "id").into(), title(p))
                            .on_hover_text(s(p, "workspaceRoot"));
                    }
                });
            for (tab, label) in [
                (false, tr("Native sessions", "저장된 대화")),
                (true, tr("Agent providers", "API 연결")),
            ] {
                if ui.selectable_label(self.settings == tab, label).clicked() {
                    self.settings = tab;
                    self.edit = None;
                    self.pages.clear();
                    action = Some(Event::Send(if tab { Providers } else { List }, self.base()));
                }
            }
            if button(ui, Icon::Refresh, tr("Refresh", "다시 읽기"), false).clicked()
                || before != self.project
            {
                self.edit = None;
                self.sessions = Value::Null;
                self.backends = Value::Null;
                self.pages.clear();
                action = Some(Event::Send(
                    if self.settings { Providers } else { List },
                    self.base(),
                ));
            }
        });
        if action.is_some() {
            return action;
        }
        if self.settings {
            self.provider_page(ui)
        } else {
            self.session_page(ui)
        }
    }
}

impl App {
    pub(super) fn open_registry(&mut self, provider: Option<&Value>) {
        if self.settings.registry.busy.is_some() {
            self.leave_registry_visit();
            self.settings.registry.open = true;
            return;
        }
        let mut view = View {
            open: true,
            project: self.project.clone(),
            ..Default::default()
        };
        let mut list = false;
        if let Some(p) = provider {
            view.instance = s(p, "instanceId").into();
            view.name = s(p, "displayName").into();
            let cfg = &self.config["settings"]["providerInstances"][&view.instance]["config"];
            if cfg["source"] != "local" {
                view.agent_id = s(cfg, "agentId").into();
            }
            list = p["installed"] == true && p["enabled"] == true;
        }
        self.settings.registry = view;
        if list {
            self.registry_send(List, self.settings.registry.base());
        }
    }
    fn registry_send(&mut self, op: Operation, mut request: Value) {
        let scope = if op.scoped() {
            let Some(now) = Scope::capture(self) else {
                return;
            };
            if !self.settings.registry.visit.can_send(op, &now) {
                return;
            }
            Some(now)
        } else {
            None
        };
        if op == Prepare && self.settings.registry.selected.is_object() {
            self.settings.registry.instance = self.settings.registry.instance.trim().to_owned();
        }
        if op == Search {
            request["limit"] = json!(512);
        }
        let view = &mut self.settings.registry;
        view.busy = Some(op);
        view.error.clear();
        view.message = None;
        view.confirm.clear();
        self.load(Job::Registry(op), op.method(), request);
        if let Some(scope) = scope {
            self.settings
                .registry
                .visit
                .issued(self.jobs.last_issued(), scope);
        }
    }
    pub(crate) fn registry_result(
        &mut self,
        op: Operation,
        serial: u64,
        result: Result<Value, String>,
    ) {
        if self.settings.registry.busy != Some(op)
            || (op.scoped() && !self.registry_follow_up(op, serial, &result))
        {
            return;
        }
        let view = &mut self.settings.registry;
        view.busy = None;
        let data = match result {
            Ok(v) => v,
            Err(e) => {
                view.error = e;
                return;
            }
        };
        match op {
            Search => {
                view.results = data;
                view.selected = Value::Null;
            }
            Prepare if view.selected.is_object() => {
                let request = view.register();
                self.registry_send(Register, request);
            }
            Register => {
                view.visit = Visit::default();
                view.selected = Value::Null;
                view.agent_id = s(
                    &data["providerInstances"][&view.instance]["config"],
                    "agentId",
                )
                .into();
                view.message = Some((
                    "Installation complete. Connect your account, then import your native sessions.",
                    "설치했습니다. 계정을 연결한 뒤 저장된 대화를 불러오세요.",
                ));
                self.config["settings"] = data;
                self.load(Job::Config, "server.getConfig", json!({}));
            }
            Prepare | Uninstall => {
                view.message = Some(if op == Uninstall {
                    ("Managed version removed.", "관리 버전을 삭제했습니다.")
                } else {
                    ("Installation complete.", "설치했습니다.")
                });
                self.load(Job::Config, "server.getConfig", json!({}));
            }
            List => view.sessions = data,
            Providers => view.backends = data,
            Save | Disable | Delete => {
                view.edit = None;
                let input = view.base();
                view.pages.clear();
                self.registry_send(if op == Delete { List } else { Providers }, input);
            }
            Import => {
                let project = view.project.clone();
                self.settings.registry = Default::default();
                self.settings.visible = false;
                self.archived = false;
                self.switch(project, s(&data, "threadId").into());
            }
        }
    }
    pub(super) fn registry_screen(&mut self, ui: &mut Ui) -> bool {
        if !self.settings.registry.open {
            return false;
        }
        let now = Scope::capture(self);
        let view = &mut self.settings.registry;
        view.visit.observe(ui, now);
        if !view.visit.ready {
            view.clear_install_confirm();
        }
        let catalog = view.instance.is_empty() || view.selected.is_object();
        let back = ui
            .horizontal_wrapped(|ui| {
                let back = button(ui, Icon::Back, tr("Providers", "제공자"), false).clicked();
                ui.strong(if catalog {
                    tr("ACP Registry", "ACP 레지스트리")
                } else {
                    &view.name
                });
                if !catalog {
                    caption(ui, &view.instance);
                }
                back
            })
            .inner;
        if let Some(op) = view.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match op {
                    Prepare => tr("Installing agent…", "에이전트를 설치하는 중"),
                    Register => tr("Adding provider…", "제공자를 등록하는 중"),
                    Import => tr("Importing session…", "대화를 가져오는 중"),
                    _ => tr("Waiting for a response…", "응답을 기다리는 중"),
                });
            });
            if back {
                view.leave();
                view.open = false;
            }
            return true;
        }
        if back {
            self.settings.registry = View::default();
            return true;
        }
        if !view.error.is_empty() {
            ui.colored_label(error_color(), &view.error);
        }
        if let Some((english, korean)) = view.message {
            ui.colored_label(success(), tr(english, korean));
        }
        let event = if catalog {
            view.search(ui, &self.config)
        } else {
            view.manage(ui, &self.shell, &self.config)
        };
        match event {
            Some(Event::Send(op, request)) => self.registry_send(op, request),
            Some(Event::Edit(row)) => {
                view.visit = Visit::default();
                if row.is_null() {
                    view.instance.clear();
                    view.name.clear();
                } else {
                    let stem = format!(
                        "acp_{}",
                        s(&row, "id")
                            .replace('.', "_")
                            .chars()
                            .take(52)
                            .collect::<String>()
                    );
                    view.instance = stem.clone();
                    for n in 2..=130 {
                        if !rows(&self.config, "providers")
                            .iter()
                            .any(|p| p["instanceId"] == view.instance)
                        {
                            break;
                        }
                        view.instance = format!("{stem}_{n}");
                    }
                    view.name = s(&row, "name").into();
                }
                view.error.clear();
                view.selected = row;
            }
            Some(Event::RegisterPrepared) => {
                let request = view.register();
                self.registry_send(Register, request);
            }
            Some(Event::Login) => {
                view.leave();
                let provider = rows(&self.config, "providers")
                    .iter()
                    .find(|p| p["instanceId"] == view.instance)
                    .cloned();
                if let Some(p) = provider {
                    self.open_provider_setup(&p);
                }
            }
            Some(Event::Open(thread)) => {
                let project = view.project.clone();
                self.settings.registry = Default::default();
                self.settings.visible = false;
                self.archived = false;
                self.switch(project, thread);
            }
            Some(event @ (Event::Next(_) | Event::Prev)) => {
                if let Event::Next(value) = event {
                    view.pages.push(value);
                } else {
                    view.pages.pop();
                }
                let mut input = view.base();
                if let Some(cursor) = view.pages.last() {
                    input["cursor"] = cursor.clone();
                }
                self.registry_send(List, input);
            }
            None => {}
        }
        true
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub(crate) fn test_registry(&mut self, stage: usize) {
        self.open_settings(2);
        self.settings.provider_setup = None;
        let mut view = View {
            open: true,
            project: self.project.clone(),
            ..Default::default()
        };
        let sample = json!({"id":"sample","name":"Local ACP","version":"1.2.0","description":"프로젝트의 코드를 탐색하고 수정하는 로컬 에이전트입니다.",
            "authors":["Example"],"distribution":"binary","integrity":"sha256","license":"MIT"});
        view.results = json!({"agents":[sample,{"id":"second","name":"Offline Assistant","version":"0.3.0","description":"테스트용 에이전트","authors":["Sample"],"distribution":"npx"}]});
        if stage > 0 {
            view.name = "Local ACP".into();
            view.instance = "acp_sample".into();
            view.selected = sample;
        }
        self.settings.registry = view;
    }
}
