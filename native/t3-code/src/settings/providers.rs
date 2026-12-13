use super::*;

mod check;
pub(crate) use check::Check;

const DRIVERS: &[(&str, &str)] = &[
    ("codex", "Codex"),
    ("claudeAgent", "Claude Code"),
    ("cursor", "Grok Build"),
    ("opencode", "OpenCode"),
    ("antigravity", "Antigravity"),
    ("kiro", "Kiro"),
    ("pi", "Pi"),
    ("muse", "Muse Code"),
    ("fx", "fx"),
    ("acpRegistry", "ACP"),
];

pub(super) struct Editor {
    new: bool,
    id: String,
    name: String,
    driver: String,
    enabled: bool,
    models: String,
    command: String,
    managed: bool,
    home: String,
    args: String,
    env: Vec<(String, String, bool)>,
    existing: Value,
    confirm: bool,
}

fn title(driver: &str) -> &str {
    DRIVERS
        .iter()
        .find_map(|(key, label)| (*key == driver).then_some(*label))
        .unwrap_or(driver)
}

impl Editor {
    fn open(config: &Value, p: &Value) -> Self {
        let instance = s(p, "instanceId");
        let policy = Policy::from_config(config);
        let driver = p["driver"].as_str().unwrap_or_else(|| {
            if policy.driver_denied("acpRegistry") {
                DRIVERS
                    .iter()
                    .find(|(key, _)| !policy.driver_denied(key))
                    .map_or("acpRegistry", |(key, _)| *key)
            } else {
                "acpRegistry"
            }
        });
        let existing = config["settings"]["providerInstances"][instance].clone();
        let source = &existing["config"];
        let lines = |key: &str| {
            rows(source, key)
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let env = rows(&existing, "environment")
            .iter()
            .map(|item| {
                let secret = item["secret"].is_object();
                (
                    s(item, "name").to_owned(),
                    if secret {
                        s(&item["secret"], "reference")
                    } else {
                        s(item, "value")
                    }
                    .to_owned(),
                    secret,
                )
            })
            .collect();
        Self {
            new: instance.is_empty(),
            id: instance.to_string(),
            name: s(&existing, "displayName").to_owned(),
            driver: driver.to_owned(),
            enabled: p["enabled"] != false,
            models: lines("customModels"),
            command: source["commandPath"]
                .as_str()
                .or(source["binaryPath"].as_str())
                .unwrap_or_default()
                .into(),
            managed: source["setupMode"]
                .as_str()
                .unwrap_or(s(&config["settings"]["providers"]["codex"], "setupMode"))
                == "managed",
            home: s(source, "homePath").to_owned(),
            args: lines("commandArgs"),
            env,
            existing,
            confirm: false,
        }
    }

    fn request(&self, remove: bool, policy: Policy<'_>) -> Value {
        let id = self.id.trim();
        if remove {
            return json!({"patch":{},"providerInstanceMutation":{"operation":"remove","instanceId":id}});
        }
        let mut details = if self.existing.is_object() {
            self.existing.clone()
        } else {
            json!({})
        };
        details["driver"] = json!(self.driver);
        details["enabled"] = json!(self.enabled);
        if self.name.trim().is_empty() {
            details.as_object_mut().unwrap().remove("displayName");
        } else {
            details["displayName"] = json!(self.name.trim());
        }
        let config = &mut details["config"];
        if !config.is_object() {
            *config = json!({});
        }
        for field in ["binaryPath", "commandPath", "homePath"] {
            config.as_object_mut().unwrap().remove(field);
        }
        let managed = self.driver == "codex" && self.managed;
        if self.driver == "codex" {
            config["setupMode"] = json!(if managed { "managed" } else { "existing" });
        }
        if !managed && !self.command.trim().is_empty() {
            config[if self.driver == "acpRegistry" {
                "commandPath"
            } else {
                "binaryPath"
            }] = json!(self.command.trim());
        }
        if self.driver == "acpRegistry" {
            if config.get("source").is_none() {
                config["source"] = json!("local");
            }
            config["commandArgs"] = json!(
                self.args
                    .lines()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            );
        }
        if !managed && !self.home.trim().is_empty() {
            config["homePath"] = json!(self.home.trim());
        }
        let mut models = rows(config, "customModels")
            .iter()
            .filter(|v| v.is_object())
            .cloned()
            .collect::<Vec<_>>();
        models.extend(
            self.models
                .lines()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| json!(v)),
        );
        config["customModels"] = json!(models);
        // Don't synthesize setup flags, paths or args from a disabled editor.
        // Echo the effective field unchanged so the host can keep its private
        // stored value even when an admin has replaced it for this session.
        for key in [
            "setupMode",
            "binaryPath",
            "commandPath",
            "homePath",
            "commandArgs",
        ] {
            if policy.provider_locked(&self.driver, &format!("config.{key}")) {
                if let Some(value) = self.existing["config"].get(key) {
                    config[key] = value.clone();
                } else {
                    config.as_object_mut().unwrap().remove(key);
                }
            }
        }
        let environment=self.env.iter().filter(|(name,_,_)|!name.trim().is_empty()).map(|(name,value,secret)|{
            if *secret{json!({"name":name.trim(),"value":"","sensitive":true,"secret":{"provider":"env","reference":value.trim()}})}
            else{json!({"name":name.trim(),"value":value,"sensitive":false})}
        }).collect::<Vec<_>>();
        details["environment"] = if managed {
            json!([])
        } else {
            json!(environment)
        };
        json!({"patch":{},"providerInstanceMutation":{"operation":if self.new{"create"}else{"upsert"},"instanceId":id,"instance":details}})
    }

    fn form(&mut self, ui: &mut Ui, policy: Policy<'_>) -> Option<Action> {
        heading(
            ui,
            if self.new {
                "제공자 추가"
            } else {
                "제공자 편집"
            },
        );
        ui.horizontal_wrapped(|ui| {
            if self.new {
                egui::ComboBox::from_id_salt("driver")
                    .selected_text(title(&self.driver))
                    .show_ui(ui, |ui| {
                        for (key, name) in DRIVERS {
                            let blocked = policy.driver_denied(key);
                            ui.add_enabled_ui(!blocked, |ui| {
                                ui.selectable_value(&mut self.driver, (*key).into(), *name);
                            });
                            if blocked {
                                caption(ui, &policy.reason());
                            }
                        }
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut self.id)
                        .hint_text("고유 ID (예: work-codex)")
                        .desired_width(240.),
                );
            } else {
                ui.strong(format!("{} · {}", title(&self.driver), self.id));
            }
            ui.add_enabled(
                !policy.driver_denied(&self.driver),
                egui::Checkbox::new(&mut self.enabled, "사용"),
            );
        });
        let locked = |field: &str| policy.provider_locked(&self.driver, field);
        if self.driver == "codex" {
            ui.add_enabled(
                !locked("config.setupMode"),
                egui::Checkbox::new(
                    &mut self.managed,
                    "T3에서 ChatGPT 연결과 Codex 실행 파일 관리",
                ),
            );
            if locked("config.setupMode") {
                caption(ui, &policy.reason());
            }
            if self.managed {
                caption(
                    ui,
                    "앱에서 관리하는 버전을 설치하고 ChatGPT에 로그인하세요. 계정마다 설정을 분리합니다. 저장하면 이 인스턴스의 사용자 지정 경로와 환경 변수가 해제됩니다.",
                );
            }
        }
        let managed = self.driver == "codex" && self.managed;
        let mut edit = |label: &str, field: &mut String, picker: Option<bool>, readonly: bool| {
            ui.horizontal_wrapped(|ui| {
                if readonly {
                    ui.disable();
                }
                ui.add_sized([100., 27.], egui::Label::new(label));
                let width =
                    (ui.available_width() - if picker.is_some() { 100. } else { 5. }).max(90.);
                ui.add(egui::TextEdit::singleline(field).desired_width(width));
                if let Some(dir) = picker
                    && ui.button("찾기").clicked()
                {
                    let dialog = rfd::FileDialog::new();
                    if let Some(path) = if dir {
                        dialog.pick_folder()
                    } else {
                        dialog.pick_file()
                    } {
                        *field = path.display().to_string();
                    }
                }
            });
            if readonly {
                caption(ui, &policy.reason());
            }
        };
        edit("표시 이름", &mut self.name, None, false);
        if !managed {
            edit(
                "실행 파일",
                &mut self.command,
                Some(false),
                locked("config.binaryPath") || locked("config.commandPath"),
            );
        }
        if !managed
            && matches!(
                self.driver.as_str(),
                "codex" | "claudeAgent" | "pi" | "opencode" | "muse"
            )
        {
            edit(
                "설정 폴더",
                &mut self.home,
                Some(true),
                locked("config.homePath"),
            );
        }
        if self.driver == "acpRegistry" {
            caption(
                ui,
                "실행 인수를 한 줄에 하나씩 입력하세요. 셸을 거치지 않고 그대로 전달됩니다.",
            );
            let args_locked = locked("config.commandArgs") || locked("config.launchArgs");
            if args_locked {
                caption(ui, &policy.reason());
            }
            ui.add_enabled(
                !args_locked,
                egui::TextEdit::multiline(&mut self.args)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .code_editor(),
            );
        }
        caption(ui, "추가 모델 ID를 한 줄에 하나씩 입력하세요.");
        ui.add(
            egui::TextEdit::multiline(&mut self.models)
                .desired_width(f32::INFINITY)
                .desired_rows(2)
                .code_editor(),
        );
        let mut collision = false;
        if !managed {
            let all_env = locked("environment");
            ui.horizontal_wrapped(|ui| {
                ui.label("환경 변수");
                if all_env {
                    caption(ui, &policy.reason());
                }
                if ui
                    .add_enabled_ui(!all_env, |ui| button(ui, Icon::Plus, "추가", false))
                    .inner
                    .clicked()
                {
                    self.env.push((String::new(), String::new(), true));
                }
            });
            if !self.env.is_empty() {
                caption(
                    ui,
                    "비밀 값은 시스템 환경 변수의 이름으로 참조합니다. 일반 값은 로컬 설정에 저장됩니다.",
                );
                let mut remove = None;
                for (i, (name, value, secret)) in self.env.iter_mut().enumerate() {
                    if all_env
                        || (locked(&format!("environment.{name}"))
                            && rows(&self.existing, "environment")
                                .iter()
                                .any(|v| s(v, "name") == name && s(v, "value") == value))
                    {
                        ui.horizontal_wrapped(|ui| {
                            ui.monospace(name.as_str());
                            caption(ui, &policy.reason());
                        });
                        continue;
                    }
                    ui.push_id(i, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .hint_text("이름")
                                    .desired_width(142.),
                            );
                            ui.checkbox(secret, "참조");
                            ui.add(
                                egui::TextEdit::singleline(value)
                                    .desired_width(214.)
                                    .hint_text(if *secret {
                                        "시스템 환경 변수 이름"
                                    } else {
                                        "일반 값"
                                    }),
                            );
                            if button(ui, Icon::Close, "", false).clicked() {
                                remove = Some(i);
                            }
                        })
                    });
                    if locked(&format!("environment.{}", name.trim())) {
                        caption(
                            ui,
                            "관리자가 사용하는 변수 이름입니다. 다른 이름을 지정하세요.",
                        );
                        collision = true;
                    }
                }
                if let Some(i) = remove {
                    self.env.remove(i);
                }
            }
        }
        ui.separator();
        let mut action = None;
        let pinned = lock_note(
            ui,
            policy.setting(&format!("providerInstances.{}", self.id.trim())),
        );
        ui.horizontal_wrapped(|ui| {
            let valid = !pinned
                && !collision
                && !policy.driver_denied(&self.driver)
                && !self.id.trim().is_empty()
                && (!self.new || self.driver != "acpRegistry" || !self.command.trim().is_empty());
            if ui
                .add_enabled_ui(valid, |ui| primary(ui, Icon::Check, "저장"))
                .inner
                .clicked()
            {
                action = Some(Action::Save(self.request(false, policy)));
            }
            if ui.button("취소").clicked() {
                action = Some(Action::Close);
            }
            if !self.new && self.existing.is_object() {
                let label = if self.id == self.driver {
                    "설정 초기화"
                } else {
                    "등록 해제"
                };
                if ui
                    .button(if self.confirm {
                        "확인 후 진행"
                    } else {
                        label
                    })
                    .clicked()
                {
                    if self.confirm {
                        action = Some(Action::Save(self.request(true, policy)));
                    } else {
                        self.confirm = true;
                    }
                }
            }
        });
        action
    }
}

enum Action {
    Close,
    Save(Value),
}

impl App {
    pub(super) fn provider_settings(&mut self, ui: &mut Ui) {
        if self.provider_setup_screen(ui) || self.registry_screen(ui) || self.writing_screen(ui) {
            self.settings.codex_check.clear();
            return;
        }
        if let Some(edit) = &mut self.settings.provider_edit {
            self.settings.codex_check.clear();
            if self.jobs.busy(Job::ProviderSettings) {
                ui.spinner();
                return;
            }
            match edit.form(ui, Policy::from_config(&self.config)) {
                Some(Action::Save(value)) => {
                    self.load(Job::ProviderSettings, "server.updateSettings", value)
                }
                Some(Action::Close) => self.settings.provider_edit = None,
                None => {}
            }
            if let Some(error) = &self.error {
                ui.colored_label(error_color(), error);
            }
            return;
        }
        let mut edit = None;
        let mut preferred = None;
        let mut setup = None;
        let mut registry = None;
        let policy = Policy::from_config(&self.config);
        let all_pinned = policy.pinned("providerInstances");
        let acp_denied = policy.driver_denied("acpRegistry");
        let can_add = !all_pinned && DRIVERS.iter().any(|(key, _)| !policy.driver_denied(key));
        ui.horizontal_wrapped(|ui| {
            heading(ui, "코딩 에이전트");
            if ui
                .add_enabled_ui(!all_pinned && !acp_denied, |ui| {
                    button(ui, Icon::Search, "ACP 찾기", false)
                })
                .inner
                .clicked()
            {
                registry = Some(Value::Null);
            }
            if button(ui, Icon::Chat, "텍스트 생성", false).clicked() {
                self.open_writing();
            }
            if ui
                .add_enabled_ui(can_add, |ui| button(ui, Icon::Plus, "제공자 추가", false))
                .inner
                .clicked()
            {
                edit = Some(Value::Null);
            }
            if self.jobs.busy(Job::CheckProviders) {
                ui.spinner();
            } else if button(ui, Icon::Refresh, "다시 확인", false).clicked() {
                self.refresh_accounts();
            }
            if ui.button("사용 한도").clicked() {
                self.open_limits();
            }
        });
        caption(
            ui,
            "CLI 로그인은 각 제공자의 환경을 사용합니다. 계정을 분리하려면 다른 설정 폴더를 지정하세요.",
        );
        let policy = Policy::from_config(&self.config);
        if !can_add || acp_denied {
            caption(ui, &policy.reason());
        }
        let default_locked = lock_note(ui, policy.setting("defaultModelSelection"));
        let clock = self.jobs.provider_clock();
        let view = check::View {
            config: &self.config,
            generation: self.generation,
            clock,
            ready: self.jobs.provider_catalog_ready(clock),
        };
        self.settings
            .codex_check
            .retain(&self.config, self.generation, clock);
        let mut request = None;
        let initial = &self.config["settings"]["defaultModelSelection"];
        for p in rows(&self.config, "providers") {
            let instance = s(p, "instanceId");
            let denied = policy.driver_denied(s(p, "driver"));
            let pinned = policy.locked(&format!("providerInstances.{instance}"));
            ui.push_id(instance,|ui|{
                ui.separator();
                ui.horizontal_wrapped(|ui|{
                    ui.label(RichText::new(s(p,"displayName")).strong());
                    if denied{chip(ui,"조직 정책으로 사용 불가",muted());}
                    else if p["enabled"]==false{chip(ui,"사용 안 함",muted());}
                    else if p["installed"]==true{chip(ui,"설치됨",success());}
                    else{chip(ui,"실행 파일 없음",muted());}
                    if !denied && p["enabled"]==true&&p["installed"]==true{
                        ui.menu_button(format!("모델 {}개",rows(p,"models").len()),|ui|{
                            caption(ui,"새 대화의 기본 모델");
                            if default_locked {caption(ui,&policy.reason());ui.disable();}
                            egui::ScrollArea::vertical().max_height(240.).show(ui,|ui|{
                                for model in rows(p,"models"){
                                    if ui.selectable_label(initial["instanceId"]==instance&&initial["model"]==model["slug"],s(model,"name")).clicked(){
                                        preferred=Some(json!({"instanceId":instance,"model":model["slug"]}));
                                        ui.close();
                                    }
                                }
                            });
                        });
                    }
                    if initial["instanceId"]==instance{caption(ui,&format!("기본 모델 · {}",s(initial,"model")));}
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                        if denied {ui.disable();}
                        if p["driver"]=="acpRegistry"&&ui.button("ACP 관리").clicked(){registry=Some(p.clone());}
                        if ui.add_enabled(!pinned,egui::Button::new("편집")).clicked(){edit=Some(p.clone());}
                        if (p["setup"]["canAuthenticate"]==true||p["setup"]["canInstall"]==true)&&ui.button(
                            if p["installed"]!=true{"설치"}else if p["auth"]["status"]=="authenticated"{"계정 관리"}else if p["setup"]["canAuthenticate"]==true{"로그인"}else{"설치 관리"}
                        ).clicked(){setup=Some(p.clone());}
                    });
                });
                self.settings.codex_check.card(ui, view, instance, |value| request = Some(value));
                if pinned{caption(ui,&policy.reason());}
                if let Some(message)=p["message"].as_str(){caption(ui,message);}
            });
        }
        if let Some(input) = request {
            if self.jobs.provider_catalog_ready(clock) {
                self.load(Job::CheckCodex(clock), "server.refreshProviders", input);
            } else {
                self.settings.codex_check.clear();
            }
        }
        if let Some(p) = registry {
            self.open_registry(p.is_object().then_some(&p));
        }
        if let Some(p) = setup {
            self.open_provider_setup(&p);
        }
        if let Some(p) = edit {
            self.settings.provider_edit = Some(Editor::open(&self.config, &p));
        }
        if let Some(choice) = preferred {
            self.load(
                Job::Settings,
                "server.updateSettings",
                json!({"patch":{"defaultModelSelection":choice}}),
            );
        }
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub fn test_provider_form(&mut self) {
        self.settings.provider_edit = Some(Editor::open(&self.config, &Value::Null));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_name_never_rewrites_managed_launch_fields() {
        let config = json!({
            "managedPolicy":{"organization":"Lab","lockedSettings":[],"limits":{"providers":{
                "allowedDrivers":["codex"],
                "lockedInstanceFields":{"codex":["config.binaryPath","config.setupMode","config.homePath","environment.PATH"]}
            }}},
            "settings":{"providerInstances":{"work":{
                "driver":"codex",
                "config":{"binaryPath":"/approved/bin","homePath":"/approved/home"},
                "environment":[{"name":"PATH","value":"/approved/path","sensitive":false}]
            }}}
        });
        let policy = Policy::from_config(&config);
        let mut editor = Editor::open(&config, &json!({"driver":"codex","instanceId":"work"}));
        editor.name = "New name".into();
        editor.command = "/stale".into();
        editor.home = "/stale".into();
        let input = editor.request(false, policy);
        let saved = &input["providerInstanceMutation"]["instance"];
        assert_eq!(saved["displayName"], "New name");
        assert_eq!(saved["config"]["binaryPath"], "/approved/bin");
        assert_eq!(saved["config"]["homePath"], "/approved/home");
        assert!(saved["config"].get("setupMode").is_none());
        assert_eq!(
            saved["environment"],
            config["settings"]["providerInstances"]["work"]["environment"]
        );
        assert_eq!(Editor::open(&config, &Value::Null).driver, "codex");
    }
}
