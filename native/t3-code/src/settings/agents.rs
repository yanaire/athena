//! The same effective server and skill list is shown at each level.
//! Turning something off for a thread never edits the transport it inherits.
use super::*;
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
    error: String,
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
                t.error.clear();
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
                t.error.clear();
                self.load_agent_tools();
            }
        }
    }
    pub fn agent_error(&mut self, action: Operation, error: String) {
        let t = &mut self.settings.agents;
        t.error = error;
        if action == Start {
            t.login = None;
        }
    }
    fn save_agent_patch(&mut self, value: Value) {
        self.settings.agents.error.clear();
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

impl App {
    pub(super) fn agent_tools_screen(&mut self, ui: &mut Ui) {
        let busy = [Save, Switch, Start, SignIn, SignOut]
            .iter()
            .any(|v| self.jobs.busy(Job::Agent(*v)));
        if !self.settings.agents.error.is_empty() {
            ui.colored_label(error_color(), &self.settings.agents.error);
        }
        if self.settings.agents.editor.is_some() {
            self.server_editor(ui, busy);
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
                for (scope,name) in [(Scope::All,"전체"),(Scope::Project,"이 프로젝트"),(Scope::Thread,"이 대화")]{
                    if scope==Scope::Thread&&self.thread.is_empty(){continue;}
                    ui.selectable_value(&mut t.scope,scope,name);
                }
                ui.separator();
                if button(ui,Icon::Refresh,"새로고침",false).clicked(){refresh=true;}
                if self.jobs.busy(Job::Agent(List)){ui.spinner();}
            });
            if refresh||t.scope!=before{
                t.list=Value::Null;t.candidates=false;t.error.clear();t.query.clear();
                self.load_agent_tools();return;
            }
            caption(ui,match t.scope{
                Scope::All=>"모든 프로젝트에 적용되는 기본 설정입니다. 변경 사항은 다음 메시지부터 적용됩니다.",
                Scope::Project=>"프로젝트에서만 사용할 서버를 추가하거나 전체 설정을 덮어쓸 수 있습니다.",
                Scope::Thread=>"이 대화의 다음 메시지부터 적용됩니다. 기본값을 선택하면 프로젝트 설정을 따릅니다.",
            });
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui|{
                for (skills,label,key) in [(false,"MCP 서버","mcpServers"),(true,"스킬","skills")]{
                    let enabled=rows(&t.list,key).iter().filter(|v|v["enabled"]==true).count();
                    ui.selectable_value(&mut t.skills,skills,format!("{label}  {enabled}/{}",rows(&t.list,key).len()));
                }
                ui.add(egui::TextEdit::singleline(&mut t.query).desired_width(154.).hint_text("이름 또는 설명 검색"));
                if !t.skills&&t.scope!=Scope::Thread{
                    let locked=policy.pinned("mcpServers");
                    if locked{caption(ui,&policy.reason());}
                    if ui.add_enabled_ui(!locked,|ui|primary(ui,Icon::Plus,"서버 추가")).inner.clicked(){t.editor=Some(Editor::new(None,None));}
                    if ui.add_enabled_ui(!locked,|ui|button(ui,Icon::Folder,"가져오기",t.candidates)).inner.clicked(){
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
                        changed=managed_checkbox(ui, &self.config, "mcpGatewayEnabled", &mut active, "T3 Code에서 MCP 로그인 관리");
                        chip(ui,"Labs",muted());
                        if self.jobs.busy(Job::Agent(Gateway)){ui.spinner();}
                    });
                    caption(ui,"로그인한 HTTP 서버의 인증 정보는 이 환경에 암호화해 보관합니다.");
                });
                if changed{self.save_agent_patch(json!({"mcpGatewayEnabled":active}));}
            }
            self.inventory(ui,false);
        });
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
                                    "프로젝트"
                                } else {
                                    "전체"
                                },
                                muted(),
                            );
                            if scope != Scope::Thread
                                && !inherited
                                && ui
                                    .add_enabled(!locked, egui::Button::new("편집").small())
                                    .clicked()
                            {
                                edit = true;
                            }
                            if scope == Scope::All
                                && let Some(row) = login
                            {
                                match s(row, "signIn") {
                                    "signed-in" => {
                                        chip(ui, "로그인됨", success());
                                        if ui.small_button("로그아웃").clicked() {
                                            account = Some((name.into(), false));
                                        }
                                    }
                                    "signed-out" if row["unavailable"].is_null() => {
                                        if ui.small_button("로그인").clicked() {
                                            account = Some((name.into(), true));
                                        }
                                    }
                                    "unreachable" => {
                                        chip(ui, "연결 확인 필요", error_color());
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
                                .add_enabled(!locked, egui::Button::new("기본값으로 복원").small())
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
                caption(ui, "검색어를 입력해 목록을 좁혀 주세요.");
                break;
            }
        }
        if shown == 0 && !self.jobs.busy(Job::Agent(List)) {
            card(ui, |ui| {
                if !needle.is_empty() {
                    ui.label("검색 결과가 없습니다.");
                } else if skills {
                    ui.label("이 위치에서 발견한 스킬이 없습니다.");
                    caption(
                        ui,
                        "프로젝트 또는 제공자의 skills 폴더에 SKILL.md를 추가한 뒤 새로고침하세요.",
                    );
                } else {
                    ui.label("등록된 MCP 서버가 없습니다.");
                    caption(ui, "전체 또는 프로젝트 범위에서 서버를 추가할 수 있습니다.");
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
        heading(ui, &format!("{} 로그인", login.server));
        if login.url.is_empty() {
            ui.spinner();
        } else {
            ui.hyperlink_to("브라우저에서 로그인", login.url.clone());
            caption(
                ui,
                "로그인 후 브라우저 주소창에 표시된 전체 주소를 아래에 붙여넣으세요. 연결할 수 없다는 화면이 표시될 수 있습니다.",
            );
            let mut response = egui::TextEdit::singleline(&mut login.callback)
                .password(true)
                .desired_width(f32::INFINITY)
                .hint_text("콜백 주소")
                .char_limit(16384)
                .show(ui);
            response.state.clear_undoer();
            response.state.store(ui.ctx(), response.response.id);
        }
        let mut cancel = false;
        let mut finish = false;
        ui.horizontal(|ui| {
            if !busy && !login.callback.is_empty() {
                finish = primary(ui, Icon::Check, "로그인 완료").clicked();
            }
            cancel = button(ui, Icon::Back, "돌아가기", false).clicked();
        });
        if finish {
            let input = json!({"server":login.server,"callbackUrl":login.callback});
            self.load(Job::Agent(SignIn), "mcpGateway.signIn.complete", input);
        } else if cancel {
            self.settings.agents.login = None;
            self.settings.agents.error.clear();
        }
    }
}
