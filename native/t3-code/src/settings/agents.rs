//! The same effective server and skill list is shown at each level.
//! Turning something off for a thread never edits the transport it inherits.
use super::*;
use crate::locale::{message, tr};
use forms::{card, text};
use zeroize::Zeroize;
mod editor;
use editor::Editor;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Operation {
    List,
    Scan,
    Save,
    Switch,
    Gateway,
    Start,
    SignIn,
    SignOut,
}
use Operation::*;
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Scope {
    #[default]
    All,
    Project,
    Thread,
}
#[derive(Default)]
pub(super) struct Agents {
    scope: Scope,
    list: Value,
    scan: Value,
    gateway: Value,
    editor: Option<Editor>,
    query: String,
    candidates: bool,
    login: Option<Login>,
    skills: bool,
    error: Option<AgentError>,
}

// Translate only local form validation. Remote errors can contain arbitrary
// server text, including the same words, and must stay verbatim.
#[cfg_attr(test, derive(Debug))]
enum AgentError {
    MissingName,
    DuplicateName,
    Server(String),
}
impl AgentError {
    fn text(&self) -> &str {
        match self {
            Self::MissingName => tr("Enter a server name.", "서버 이름을 입력하세요."),
            Self::DuplicateName => tr(
                "T3 Code already has a server with this name.",
                "같은 이름의 서버가 있습니다.",
            ),
            Self::Server(message) => message,
        }
    }
}
#[derive(Default)]
struct Login {
    server: String,
    url: String,
    callback: String,
}
impl Drop for Login {
    fn drop(&mut self) {
        self.callback.zeroize();
        self.url.zeroize();
    }
}
fn pick(scope: Scope, project: &str, thread: &str) -> Value {
    match scope {
        Scope::All => json!({}),
        Scope::Project => json!({"projectId":project}),
        Scope::Thread => json!({"threadId":thread}),
    }
}
fn scoped(whole: &Value, project: &str, scope: Scope) -> Value {
    if scope == Scope::Project {
        whole["projectSettingsOverrides"][project].clone()
    } else {
        whole.clone()
    }
}
fn overwrite(value: &mut Value, key: &str, v: Value) {
    if !value.is_object() {
        *value = json!({});
    }
    if v.is_null() {
        value.as_object_mut().unwrap().remove(key);
    } else {
        value[key] = v;
    }
}
fn project_patch(config: &Value, project: &str, scope: Scope, patch: Value) -> Value {
    if scope == Scope::All {
        return patch;
    }
    let mut owned = scoped(config, project, scope);
    for (kind, changes) in patch.as_object().into_iter().flatten() {
        for (name, item) in changes.as_object().into_iter().flatten() {
            overwrite(&mut owned[kind], name, item.clone());
        }
    }
    json!({"projectSettingsOverrides":{(project):owned}})
}
impl App {
    pub(crate) fn reset_agent_tools(&mut self) {
        self.settings.agents = Agents::default();
    }
    pub(crate) fn load_agent_tools(&mut self) {
        let t = &mut self.settings.agents;
        if self.thread.is_empty() && t.scope == Scope::Thread {
            t.scope = Scope::All;
        }
        let input = pick(t.scope, &self.project, &self.thread);
        let gateway = t.scope == Scope::All;
        self.load(Job::Agent(List), "tools.list", input);
        if gateway {
            self.load(Job::Agent(Gateway), "mcpGateway.servers", json!({}));
        }
    }
    pub(crate) fn open_agent_tools(&mut self) {
        self.settings.agents.scope = Scope::Thread;
        self.open_settings(9);
    }
    pub fn receive_agent_tools(&mut self, action: Operation, data: Value) {
        let t = &mut self.settings.agents;
        match action {
            List => t.list = data,
            Scan => t.scan = data,
            Save => {
                t.editor = None;
                t.error = None;
                self.config["settings"] = data;
                self.load_agent_tools();
            }
            Switch => {
                self.load_agent_tools();
                self.load(
                    Job::Thread,
                    "orchestration.getThreadProjection",
                    json!({"threadId":self.thread}),
                );
            }
            Gateway => t.gateway = data,
            Start => {
                if let Some(login) = t.login.as_mut() {
                    login.url = s(&data, "authorizationUrl").to_owned();
                }
            }
            SignIn | SignOut => {
                t.login = None;
                t.error = None;
                self.load_agent_tools();
            }
        }
    }
    pub fn agent_error(&mut self, action: Operation, error: String) {
        let t = &mut self.settings.agents;
        t.error = (!error.is_empty()).then_some(AgentError::Server(error));
        if action == Start {
            t.login = None;
        }
    }
    fn save_agent_patch(&mut self, value: Value) {
        self.settings.agents.error = None;
        let patch = project_patch(
            &self.config["settings"],
            &self.project,
            self.settings.agents.scope,
            value,
        );
        self.load(
            Job::Agent(Save),
            "server.updateSettings",
            json!({"patch":patch}),
        );
    }
    fn switch_agent(&mut self, kind: &str, name: &str, state: Option<bool>) {
        let scope = self.settings.agents.scope;
        if scope == Scope::Thread {
            let mut overrides = self.detail["thread"]["toolOverrides"].clone();
            overwrite(&mut overrides[kind], name, json!(state));
            self.command(
                Job::Agent(Switch),
                json!({"type":"thread.tool-overrides.set","toolOverrides":overrides}),
            );
        } else if kind == "skills" {
            if scope == Scope::Project {
                self.save_agent_patch(json!({"disabledSkills":{(name):state.map(|on|!on)}}));
            } else {
                let mut disabled = rows(&self.config["settings"], "disabledSkills")
                    .iter()
                    .filter(|v| !s_eq(v, name))
                    .cloned()
                    .collect::<Vec<_>>();
                if state == Some(false) {
                    disabled.push(json!(name));
                }
                self.save_agent_patch(json!({"disabledSkills":disabled}));
            }
        } else {
            let mut current =
                scoped(&self.config["settings"], &self.project, scope)["mcpServers"][name].clone();
            if let Some(on) = state {
                current["enabled"] = json!(on);
            } else {
                current = Value::Null;
            }
            self.save_agent_patch(json!({"mcpServers":{(name):current}}));
        }
    }
}
fn s_eq(v: &Value, name: &str) -> bool {
    v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(name))
}

// The primary button normally fills its child UI. Reserve space for
// Import before creating either child, or the first can shrink to zero
// while the second starts outside the row at high zoom.
fn server_actions(ui: &mut Ui, locked: bool, importing: bool) -> (egui::Response, egui::Response) {
    let add = tr("Add server", "서버 추가");
    let import = tr("Import", "가져오기");
    let width = |label: &str| crate::theme::button_width(ui, label);
    let add_width = width(add);
    if ui.available_size_before_wrap().x < add_width + ui.spacing().item_spacing.x + width(import) {
        ui.end_row();
    }
    let first = ui
        .add_enabled_ui(!locked, |ui| {
            ui.set_width(add_width);
            primary(ui, Icon::Plus, add)
        })
        .inner;
    let second = ui
        .add_enabled_ui(!locked, |ui| button(ui, Icon::Folder, import, importing))
        .inner;
    (first, second)
}

impl App {
    pub(super) fn agent_tools_screen(&mut self, ui: &mut Ui) {
        let busy = [Save, Switch, Start, SignIn, SignOut]
            .iter()
            .any(|v| self.jobs.busy(Job::Agent(*v)));
        if let Some(error) = &self.settings.agents.error {
            ui.colored_label(error_color(), error.text());
        }
        if let Some(editor) = &self.settings.agents.editor {
            // Never let a delayed release in this editor activate a list
            // switch (or a control on a newly opened editor) with the same ID.
            ui.push_id(("mcp-server-editor", editor.visit_id()), |ui| {
                self.server_editor(ui, busy);
            });
            return;
        }
        if self.settings.agents.login.is_some() {
            self.gateway_login(ui, busy);
            return;
        }
        ui.add_enabled_ui(!busy,|ui|{
            let t=&mut self.settings.agents;
            let policy=Policy::from_config(&self.config);
            let before=t.scope;
            let mut refresh=false;
            ui.horizontal_wrapped(|ui|{
                for (scope,name) in [(Scope::All,tr("All projects", "전체")),(Scope::Project,tr("This project", "이 프로젝트")),(Scope::Thread,tr("This thread", "이 대화"))]{
                    if scope==Scope::Thread&&self.thread.is_empty(){continue;}
                    ui.selectable_value(&mut t.scope,scope,name);
                }
                ui.separator();
                if button(ui,Icon::Refresh,tr("Refresh", "새로고침"),false).clicked(){refresh=true;}
                if self.jobs.busy(Job::Agent(List)){ui.spinner();}
            });
            if refresh||t.scope!=before{
                t.list=Value::Null;t.candidates=false;t.error=None;t.query.clear();
                self.load_agent_tools();return;
            }
            caption(ui,match t.scope{
                Scope::All=>tr("Defaults for all projects. Changes take effect with the next message.", "모든 프로젝트에 적용되는 기본 설정입니다. 변경 사항은 다음 메시지부터 적용됩니다."),
                Scope::Project=>tr("Add servers just for this project or override the defaults.", "프로젝트에서만 사용할 서버를 추가하거나 전체 설정을 덮어쓸 수 있습니다."),
                Scope::Thread=>tr("Changes apply from the next message in this thread. Restore defaults to use the project settings.", "이 대화의 다음 메시지부터 적용됩니다. 기본값을 선택하면 프로젝트 설정을 따릅니다."),
            });
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui|{
                for (skills,label,key) in [(false,tr("MCP servers", "MCP 서버"),"mcpServers"),(true,tr("Skills", "스킬"),"skills")]{
                    let enabled=rows(&t.list,key).iter().filter(|v|v["enabled"]==true).count();
                    ui.selectable_value(&mut t.skills,skills,format!("{label}  {enabled}/{}",rows(&t.list,key).len()));
                }
                ui.add(egui::TextEdit::singleline(&mut t.query).desired_width(154.).hint_text(tr("Search by name or description", "이름 또는 설명 검색")));
                if !t.skills&&t.scope!=Scope::Thread{
                    let locked=policy.pinned("mcpServers");
                    if locked{caption(ui,&policy.reason());}
                    let (add, import) = server_actions(ui, locked, t.candidates);
                    if add.clicked(){t.editor=Some(Editor::new(None,None));}
                    if import.clicked(){
                        t.candidates = !t.candidates;
                        if t.candidates{self.jobs.submit(Job::Agent(Scan),self.generation,"tools.agentMcpServers",json!({}));}
                    }
                }
            });
            ui.add_space(7.);
            if t.skills{self.inventory(ui,true);return;}
            if t.candidates{self.import_servers(ui);return;}
            if t.scope==Scope::All{
                let mut active=self.config["settings"]["mcpGatewayEnabled"]==true;
                let mut changed=false;
                card(ui,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        changed=managed_checkbox(ui, &self.config, "mcpGatewayEnabled", &mut active, tr("Manage MCP sign-ins in T3 Code", "T3 Code에서 MCP 로그인 관리"));
                        chip(ui,"Labs",muted());
                        if self.jobs.busy(Job::Agent(Gateway)){ui.spinner();}
                    });
                    caption(ui,tr("Credentials for HTTP servers you sign in to are encrypted and stored in this environment.", "로그인한 HTTP 서버의 인증 정보는 이 환경에 암호화해 보관합니다."));
                });
                if changed{self.save_agent_patch(json!({"mcpGatewayEnabled":active}));}
            }
            self.inventory(ui,false);
        });
        self.bind_server_editor(ui.ctx().cumulative_pass_nr());
    }
    fn inventory(&mut self, ui: &mut Ui, skills: bool) {
        let t = &mut self.settings.agents;
        let scope = t.scope;
        let key = if skills { "skills" } else { "mcpServers" };
        let mut change = None;
        let mut account = None;
        let owner = scoped(&self.config["settings"], &self.project, scope);
        let needle = t.query.to_lowercase();
        let mut shown = 0;
        for item in rows(&t.list, key) {
            let name = s(item, "name");
            let description = s(item, if skills { "description" } else { "summary" });
            if !needle.is_empty()
                && ![name, description]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&needle))
            {
                continue;
            }
            let entry = &owner["mcpServers"][name];
            let inherited = scope == Scope::Project && entry["transport"].is_null();
            let changed = match scope {
                Scope::Thread => self.detail["thread"]["toolOverrides"][key]
                    .get(name)
                    .is_some(),
                Scope::All => false,
                Scope::Project if skills => owner["disabledSkills"].get(name).is_some(),
                Scope::Project => inherited && !entry.is_null(),
            };
            let login = rows(&t.gateway, "servers")
                .iter()
                .find(|v| v["name"] == name);
            let policy = Policy::from_config(&self.config);
            let locked = if skills {
                policy.locked("disabledSkills")
            } else {
                policy.locked(&format!("mcpServers.{name}"))
            };
            let mut on = item["enabled"] == true;
            let mut edit = false;
            shown += 1;
            ui.push_id((key, name), |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !locked,
                                egui::Checkbox::new(&mut on, RichText::new(name).strong()),
                            )
                            .changed()
                        {
                            change = Some((name.to_owned(), Some(on)));
                        }
                        if skills {
                            for id in rows(item, "providers").iter().filter_map(Value::as_str) {
                                chip(ui, id, muted());
                            }
                        } else {
                            chip(
                                ui,
                                if item["definedBy"] == "project" {
                                    tr("Project", "프로젝트")
                                } else {
                                    tr("All projects", "전체")
                                },
                                muted(),
                            );
                            if scope != Scope::Thread
                                && !inherited
                                && ui
                                    .add_enabled(
                                        !locked,
                                        egui::Button::new(tr("Edit", "편집")).small(),
                                    )
                                    .clicked()
                            {
                                edit = true;
                            }
                            if scope == Scope::All
                                && let Some(row) = login
                            {
                                match s(row, "signIn") {
                                    "signed-in" => {
                                        chip(ui, tr("Signed in", "로그인됨"), success());
                                        if ui.small_button(tr("Sign out", "로그아웃")).clicked()
                                        {
                                            account = Some((name.into(), false));
                                        }
                                    }
                                    "signed-out" if row["unavailable"].is_null() => {
                                        if ui.small_button(tr("Sign in", "로그인")).clicked() {
                                            account = Some((name.into(), true));
                                        }
                                    }
                                    "unreachable" => {
                                        chip(
                                            ui,
                                            tr("Check connection", "연결 확인 필요"),
                                            error_color(),
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if locked {
                            caption(ui, &policy.reason());
                        }
                        if changed
                            && ui
                                .add_enabled(
                                    !locked,
                                    egui::Button::new(tr("Restore defaults", "기본값으로 복원"))
                                        .small(),
                                )
                                .clicked()
                        {
                            change = Some((name.to_owned(), None));
                        }
                    });
                    if !description.is_empty() {
                        caption(ui, &description.chars().take(350).collect::<String>());
                    }
                })
            });
            if edit {
                t.editor = Some(Editor::new(Some(name), Some(entry.clone())));
            }
            if shown >= 200 {
                caption(
                    ui,
                    tr(
                        "Search to narrow down the list.",
                        "검색어를 입력해 목록을 좁혀 주세요.",
                    ),
                );
                break;
            }
        }
        if shown == 0 && !self.jobs.busy(Job::Agent(List)) {
            card(ui, |ui| {
                if !needle.is_empty() {
                    ui.label(tr("No results found.", "검색 결과가 없습니다."));
                } else if skills {
                    ui.label(tr(
                        "No skills found here.",
                        "이 위치에서 발견한 스킬이 없습니다.",
                    ));
                    caption(
                        ui,
                        tr(
                            "Add SKILL.md to the skills folder for your project or provider, then refresh.",
                            "프로젝트 또는 제공자의 skills 폴더에 SKILL.md를 추가한 뒤 새로고침하세요.",
                        ),
                    );
                } else {
                    ui.label(tr(
                        "No MCP servers configured.",
                        "등록된 MCP 서버가 없습니다.",
                    ));
                    caption(
                        ui,
                        tr(
                            "Add servers under All projects or This project.",
                            "전체 또는 프로젝트 범위에서 서버를 추가할 수 있습니다.",
                        ),
                    );
                }
            });
        }
        if let Some((name, state)) = change {
            return self.switch_agent(key, &name, state);
        }
        if let Some((server, sign_in)) = account {
            if sign_in {
                t.login = Some(Login {
                    server,
                    url: String::new(),
                    callback: String::new(),
                });
                self.load(
                    Job::Agent(Start),
                    "mcpGateway.signIn.start",
                    json!({"server":self.settings.agents.login.as_ref().unwrap().server}),
                );
            } else {
                self.load(
                    Job::Agent(SignOut),
                    "mcpGateway.signOut",
                    json!({"server":server}),
                );
            }
        }
    }
    fn gateway_login(&mut self, ui: &mut Ui, busy: bool) {
        let login = self.settings.agents.login.as_mut().unwrap();
        heading(ui, &message!("Sign in to {}", "{} 로그인", login.server));
        if login.url.is_empty() {
            ui.spinner();
        } else {
            ui.hyperlink_to(
                tr("Open sign-in page", "브라우저에서 로그인"),
                login.url.clone(),
            );
            caption(
                ui,
                tr(
                    "After signing in, paste the full address from your browser below, even if the page fails to load.",
                    "로그인 후 브라우저 주소창에 표시된 전체 주소를 아래에 붙여넣으세요. 연결할 수 없다는 화면이 표시될 수 있습니다.",
                ),
            );
            let mut response = egui::TextEdit::singleline(&mut login.callback)
                .password(true)
                .desired_width(f32::INFINITY)
                .hint_text(tr("Callback URL", "콜백 주소"))
                .char_limit(16384)
                .show(ui);
            response.state.clear_undoer();
            response.state.store(ui.ctx(), response.response.id);
        }
        let mut cancel = false;
        let mut finish = false;
        ui.horizontal(|ui| {
            if !busy && !login.callback.is_empty() {
                finish = primary(ui, Icon::Check, tr("Finish sign-in", "로그인 완료")).clicked();
            }
            cancel = button(ui, Icon::Back, tr("Back", "돌아가기"), false).clicked();
        });
        if finish {
            let input = json!({"server":login.server,"callbackUrl":login.callback});
            self.load(Job::Agent(SignIn), "mcpGateway.signIn.complete", input);
        } else if cancel {
            self.settings.agents.login = None;
            self.settings.agents.error = None;
        }
    }
}

#[cfg(test)]
mod server_action_tests {
    use super::*;
    use crate::locale::{Language, activate};

    #[test]
    fn add_and_import_wrap_together_only_when_the_pair_would_not_fit() {
        for language in [Language::English, Language::Korean] {
            activate(language);
            for (width, reserved) in [
                (376., 304.),
                (376., 360.),
                (489., 360.),
                (750., 304.),
                (750., 360.),
            ] {
                let ctx = egui::Context::default();
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width + 16., 240.),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run(raw, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let bounds = ui.max_rect();
                            let (_, preceding) = ui.allocate_space(egui::vec2(reserved, 24.));
                            let (add, import) = server_actions(ui, false, false);
                            for r in [&add, &import] {
                                assert!(r.rect.width() > 44.);
                                assert!(r.interact_rect.contains_rect(r.rect));
                                assert!(
                                    r.rect.left() >= bounds.left()
                                        && r.rect.right() <= bounds.right()
                                );
                            }
                            assert!(add.rect.right() <= import.rect.left());
                            assert!(import.rect.y_range().contains(add.rect.center().y));
                            assert_eq!(
                                add.rect.top() > preceding.bottom(),
                                width < 750.,
                                "viewport={width} preceding={preceding:?} add={:?} import={:?}",
                                add.rect,
                                import.rect
                            );
                        });
                    });
                });
            }
        }
        activate(Language::English);
    }
}
