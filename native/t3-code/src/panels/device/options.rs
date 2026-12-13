use super::*;
use crate::app::id;
use crate::locale::{message, tr};
use crate::settings::{Policy, lock_note, managed_checkbox};

mod intent;

fn collection(kind: &str) -> &'static str {
    match kind {
        "ssh" => "deviceHosts",
        "eas" => "easDeviceHosts",
        _ => "simlockDeviceHosts",
    }
}
fn label(kind: &str) -> &'static str {
    match kind {
        "ssh" => "SSH",
        "eas" => "Expo Simulators",
        "simlock" => "Simlock",
        _ => "로컬",
    }
}
// These are presentation-only. Keep the default host label used in the
// settings payload, user-supplied names and raw diagnostic messages intact.
fn kind_title(kind: &str) -> &'static str {
    match label(kind) {
        "로컬" => tr("Local", "로컬"),
        other => other,
    }
}
pub(super) fn host_title(host: &Value) -> &str {
    let name = host_name(host);
    if host["kind"] == "local" {
        tr("This computer", name)
    } else {
        name
    }
}
pub(super) fn status_chip(ui: &mut Ui, state: &Value) {
    let (name, color) = status(state);
    let english = match name {
        "연결됨" => "Connected",
        "연결 실패" => "Connection failed",
        "확인 중" => "Checking",
        "설치 중" => "Installing",
        "꺼짐" => "Disabled",
        "대기" => "Waiting",
        _ => name,
    };
    chip(ui, tr(english, name), color);
}

pub(super) struct Editor {
    host: Value,
    check: Value,
    token: String,
    clear: bool,
    remove: bool,
    key: &'static str,
    existing: bool,
    intent: intent::Intent,
}
impl Editor {
    pub(super) fn new(config: Option<&Value>, kind: &str) -> Self {
        let mut host = config
            .cloned()
            .unwrap_or_else(|| json!({"kind":kind,"label":label(kind),"id":id()}));
        host["kind"] = json!(kind);
        Self {
            host,
            token: String::new(),
            check: Value::Null,
            clear: false,
            remove: false,
            key: if kind == "eas" {
                "accessToken"
            } else {
                "agentToken"
            },
            existing: config.is_some(),
            intent: Default::default(),
        }
    }
    pub(super) fn receive(&mut self, v: Value) {
        self.check = v;
    }
    fn token_field(&mut self, ui: &mut Ui) {
        let saved = self.host[self.key].is_object() || !s(&self.host, self.key).is_empty();
        ui.label(if self.key == "agentToken" {
            tr("Agent token", "에이전트 토큰")
        } else {
            tr("Expo access token", "Expo 액세스 토큰")
        });
        let hint = if saved {
            tr("Keep the saved token", "저장된 토큰 유지")
        } else if self.key == "agentToken" {
            tr(
                "Use the environment variable for this address",
                "같은 주소의 환경 변수 사용",
            )
        } else {
            tr(
                "Use EXPO_TOKEN or eas login",
                "EXPO_TOKEN 또는 eas login 사용",
            )
        };
        ui.add_enabled(
            !self.clear,
            egui::TextEdit::singleline(&mut self.token)
                .password(true)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        if saved
            && ui
                .checkbox(
                    &mut self.clear,
                    tr("Clear saved credentials", "저장한 인증 정보 지우기"),
                )
                .changed()
        {
            self.token.clear();
        }
        if self.clear {
            self.check = Value::Null;
        }
    }
    fn test(&self) -> (&'static str, Value) {
        if self.host["kind"] == "ssh" {
            return ("device.testHost", self.host.clone());
        }
        let mut input = json!({});
        if !self.clear && self.existing {
            input["hostId"] = self.host["id"].clone();
        }
        if !self.token.trim().is_empty() {
            input[self.key] = json!(self.token.trim());
        }
        if self.host["kind"] == "eas" {
            ("device.easAccount", input)
        } else {
            input["gatewayUrl"] = self.host["gatewayUrl"].clone();
            ("device.simlockIdentity", input)
        }
    }
    fn patch(&self, settings: &Value) -> Value {
        let list = collection(s(&self.host, "kind"));
        let mut entries = rows(settings, list).to_vec();
        let mut value = self.host.clone();
        if self.clear || !self.token.is_empty() {
            value[self.key] = json!(self.token.trim());
        }
        if self.remove {
            entries.retain(|v| v["id"] != value["id"]);
        } else if let Some(old) = entries.iter_mut().find(|v| v["id"] == value["id"]) {
            *old = value;
        } else {
            entries.push(value);
        }
        let mut patch = json!({(list):entries});
        if self.host["kind"] == "simlock" && !self.remove {
            patch["simlockDeviceHostsEnabled"] = json!(true);
        }
        patch
    }
    fn ui(&mut self, ui: &mut Ui) -> Decision {
        let kind = s(&self.host, "kind").to_string();
        let old = self.host.clone();
        let clearing = self.clear;
        let token = self.token.clone();
        let mut decision = Decision::None;
        ui.horizontal_wrapped(|ui| {
            if button(ui, Icon::Back, tr("Device hosts", "호스트 목록"), false).clicked() {
                decision = Decision::Back;
            }
            ui.strong(kind_title(&kind));
        });
        ui.add_space(8.);
        self.enable_actions(ui);
        entry(
            ui,
            &mut self.host,
            "label",
            tr("Name", "표시 이름"),
            tr("Host name", "호스트 이름"),
        );
        match kind.as_str() {
            "ssh" => {
                entry(
                    ui,
                    &mut self.host,
                    "target",
                    tr("SSH target", "SSH 주소"),
                    tr("user@host or SSH alias", "user@host 또는 SSH 별칭"),
                );
                entry(
                    ui,
                    &mut self.host,
                    "identityFile",
                    tr("Identity file", "키 파일 경로"),
                    tr("SSH config default", "기본 SSH 설정 사용"),
                );
                ui.horizontal_wrapped(|ui| {
                    let mut custom = self.host["port"].is_number();
                    if ui
                        .checkbox(&mut custom, tr("Custom port", "포트 지정"))
                        .changed()
                    {
                        if custom {
                            self.host["port"] = json!(22);
                        } else {
                            self.host.as_object_mut().unwrap().remove("port");
                        }
                    }
                    if custom {
                        number(ui, &mut self.host, "port", tr("Port", "포트"), 22, 1, 65535);
                    }
                });
                caption(
                    ui,
                    tr(
                        "Uses the SSH host key registered on the server and non-interactive authentication. The remote computer must have the SDK installed.",
                        "서버에 등록한 SSH 호스트 키와 비대화형 인증을 사용합니다. 원격 컴퓨터에 SDK가 설치되어 있어야 합니다.",
                    ),
                );
            }
            "eas" => {
                self.token_field(ui);
                entry(
                    ui,
                    &mut self.host,
                    "appId",
                    tr("Default Expo project ID", "기본 Expo 프로젝트 ID"),
                    tr(
                        "Detect from the project's app.json",
                        "프로젝트의 app.json에서 자동 감지",
                    ),
                );
                ui.horizontal_wrapped(|ui| {
                    let minutes = number(
                        ui,
                        &mut self.host,
                        "maxSessionMinutes",
                        tr("Session minutes", "최대 실행 시간(분)"),
                        30,
                        2,
                        115,
                    );
                    number(
                        ui,
                        &mut self.host,
                        "idleMinutes",
                        tr("Idle minutes", "유휴 제한(분)"),
                        10,
                        1,
                        (minutes - 1).min(60),
                    );
                    number(
                        ui,
                        &mut self.host,
                        "maxConcurrentSessions",
                        tr("Concurrent sessions", "동시 실행"),
                        2,
                        1,
                        20,
                    );
                });
                caption(
                    ui,
                    tr(
                        "Starting a device may incur Expo charges. Checking your account or viewing the device list does not start a session.",
                        "기기를 시작하면 Expo 사용료가 발생할 수 있습니다. 계정 조회와 기기 목록 확인으로 세션을 시작하지 않습니다.",
                    ),
                );
            }
            _ => {
                entry(
                    ui,
                    &mut self.host,
                    "gatewayUrl",
                    tr("Gateway URL", "게이트웨이 주소"),
                    "https://gateway.example.net",
                );
                self.token_field(ui);
                ui.horizontal_wrapped(|ui| {
                    number(
                        ui,
                        &mut self.host,
                        "maxLeaseMinutes",
                        tr("Max lease (minutes)", "최대 임대 시간(분)"),
                        60,
                        5,
                        240,
                    );
                    number(
                        ui,
                        &mut self.host,
                        "maxLeases",
                        tr("Concurrent leases", "동시 임대"),
                        2,
                        1,
                        20,
                    );
                });
                caption(
                    ui,
                    tr(
                        "You need a token with the agent role for your own gateway. Saving enables Simlock hosts.",
                        "직접 운영하는 게이트웨이의 agent 역할 토큰이 필요합니다. 저장 시 Simlock 호스트를 활성화합니다.",
                    ),
                );
            }
        }
        if old != self.host || token != self.token {
            self.check = Value::Null;
        }
        ui.add_space(8.);
        if let Some(name) = self.check["signedInAs"].as_str() {
            ui.horizontal(|ui| {
                chip(ui, tr("Authenticated", "인증됨"), success());
                ui.strong(name);
            });
            if self.check["apps"].is_array() {
                egui::ScrollArea::vertical()
                    .id_salt("expo-projects")
                    .max_height(128.)
                    .show(ui, |ui| {
                        for app in rows(&self.check, "apps") {
                            if ui
                                .selectable_label(
                                    self.host["appId"] == app["id"],
                                    s(app, "fullName"),
                                )
                                .clicked()
                            {
                                self.host["appId"] = app["id"].clone();
                            }
                        }
                    });
            }
        } else if self.check["platforms"].is_array() {
            ui.horizontal_wrapped(|ui| {
                chip(ui, tr("SSH connected", "SSH 연결됨"), success());
                for p in rows(&self.check, "platforms") {
                    chip(
                        ui,
                        platform(p),
                        if p["available"] == true {
                            success()
                        } else {
                            muted()
                        },
                    );
                }
            });
        }
        if old != self.host || token != self.token || clearing != self.clear {
            self.edited();
        }
        ui.add_space(10.);
        let confirming = self.remove;
        if self.remove {
            ui.label(tr(
                "Remove this host and its saved credentials?",
                "호스트와 저장된 인증 정보를 삭제할까요?",
            ));
            ui.horizontal(|ui| {
                if ui.button(tr("Cancel", "취소")).clicked() {
                    self.remove = false;
                }
                if self.clicked(
                    ui.button(
                        RichText::new(tr("Confirm removal", "삭제 확인")).color(error_color()),
                    ),
                ) {
                    decision = Decision::Save;
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                if self.clicked(button(
                    ui,
                    Icon::Refresh,
                    if kind == "ssh" {
                        tr("Test connection", "연결 테스트")
                    } else {
                        tr("Check account", "계정 확인")
                    },
                    false,
                )) {
                    decision = Decision::Verify;
                }
                if self.clicked(primary(ui, Icon::Check, tr("Save host", "저장"))) {
                    decision = Decision::Save;
                }
                if self.existing && self.clicked(ui.button(tr("Remove host", "호스트 삭제"))) {
                    self.remove = true;
                }
            });
        }
        // One gesture must not change Save into Remove, or Cancel into Save.
        if matches!(decision, Decision::Save) && confirming != self.remove {
            self.edited();
            return Decision::None;
        }
        decision
    }
}
fn number(
    ui: &mut Ui,
    v: &mut Value,
    key: &str,
    label: &str,
    default: u64,
    low: u64,
    high: u64,
) -> u64 {
    let mut n = v[key].as_u64().unwrap_or(default).clamp(low, high);
    ui.label(label);
    ui.add(egui::DragValue::new(&mut n).range(low..=high));
    v[key] = json!(n);
    n
}
fn entry(ui: &mut Ui, row: &mut Value, key: &str, label: &str, hint: &str) {
    ui.label(label);
    let mut text = s(row, key).to_owned();
    if ui
        .add(
            egui::TextEdit::singleline(&mut text)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .changed()
    {
        if text.is_empty() {
            row.as_object_mut().unwrap().remove(key);
        } else {
            row[key] = json!(text);
        }
    }
}
enum Decision {
    None,
    Back,
    Save,
    Verify,
}

impl App {
    pub(crate) fn leave_device_settings(&mut self) {
        self.tools.device.editor = None;
    }
    pub(crate) fn device_options(&mut self, ui: &mut Ui) {
        let busy = self.device_busy();
        let clock = self.jobs.provider_clock();
        let ready = !busy && self.device_form_ready(clock);
        let settings = &self.config["settings"];
        let policy = Policy::from_config(&self.config);
        let page = &mut self.tools.device;
        page.error(ui);
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if page.tool.is_empty() {
                    tr("Checking devices…", "기기를 확인하고 있습니다.")
                } else {
                    tr("Installing device tools…", "기기 도구를 설치하고 있습니다.")
                });
            });
        }
        if let Some(editor) = &mut page.editor {
            editor.begin(ui, &self.config, self.generation, clock, ready);
            let decision = ui.add_enabled_ui(!busy, |ui| editor.ui(ui)).inner;
            if (editor.remove || matches!(decision, Decision::Verify | Decision::Save))
                && !self.jobs.provider_catalog_ready(clock)
            {
                editor.retire();
                return;
            }
            match decision {
                Decision::None => {}
                Decision::Back => {
                    page.editor = None;
                }
                Decision::Verify => {
                    let (method, input) = editor.test();
                    self.device_job(Verify, method, input);
                }
                Decision::Save => {
                    let mut patch = editor.patch(settings);
                    if policy.locked("simlockDeviceHostsEnabled") {
                        patch
                            .as_object_mut()
                            .unwrap()
                            .remove("simlockDeviceHostsEnabled");
                    }
                    editor.retire();
                    self.device_job(Save, "server.updateSettings", json!({"patch":patch}));
                }
            }
            return;
        }
        let mut job = None;
        let mut opening = false;
        let mut enabled = settings["enableDeviceSupport"] == true;
        let mut agents = settings["enableAgentDeviceAccess"] == true;
        ui.add_enabled_ui(!busy,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.heading(tr("Devices", "기기"));
                if enabled&&button(ui,Icon::Device,tr("Open panel", "패널 열기"),false).clicked(){opening=true;}
            });
            if managed_checkbox(ui,&self.config,"enableDeviceSupport",&mut enabled,tr("Enable device support", "기기 기능 사용")){
                let mut data=json!({"enabled":enabled});
                if !policy.locked("deviceOnboardingCompleted"){data["onboardingCompleted"]=json!(enabled);}
                job=Some((Setup,"device.configure",data));
            }
            ui.add_enabled_ui(enabled,|ui|{
                if managed_checkbox(ui,&self.config,"enableAgentDeviceAccess",&mut agents,tr("Allow agents to inspect and control devices", "에이전트의 기기 조회와 제어 허용")){
                    job=Some((Setup,"device.configure",json!({"agentAccessEnabled":agents})));
                }
                if !self.project.is_empty(){
                    let mut mode=settings["projectSettingsOverrides"][&self.project]["enableAgentDeviceAccess"].as_bool();
                    let before=mode;
                    ui.horizontal_wrapped(|ui|{
                        ui.label(tr("Current project", "현재 프로젝트"));
                        let reason=policy.setting("enableAgentDeviceAccess").or_else(||policy.setting(&format!("projectSettingsOverrides.{}", self.project)));
                        if lock_note(ui,reason){ui.disable();}
                        for (choice,title) in [(None,tr("Use default", "기본 설정")),(Some(true),tr("Allow", "허용")),(Some(false),tr("Block", "차단"))]{ui.selectable_value(&mut mode,choice,title);}
                    });
                    if before!=mode{
                        let mut data=settings["projectSettingsOverrides"][&self.project].clone();
                        if mode.is_none(){if let Some(v)=data.as_object_mut(){v.remove("enableAgentDeviceAccess");}}else{data["enableAgentDeviceAccess"]=json!(mode);}
                        job=Some((Save,"server.updateSettings",json!({"patch":{"projectSettingsOverrides":{(&self.project):data}}})));
                    }
                }
            });
            caption(ui,tr("If you allow access, agents can read the screen and control apps. Start paid remote sessions in the device panel first.", "허용하면 에이전트가 화면을 읽고 앱을 제어할 수 있습니다. 유료 원격 세션은 기기 패널에서 먼저 시작하세요."));
            ui.add_space(9.);ui.separator();
            ui.horizontal_wrapped(|ui|{
                ui.strong(tr("Device hosts", "기기 호스트"));
                if button(ui,Icon::Refresh,tr("Check", "확인"),false).clicked(){job=Some((Inspect,"device.list",json!({"inspectOnly":true})));}
                for kind in ["ssh","eas","simlock"]{
                    let lock=policy.setting(collection(kind));
                    if ui.add_enabled_ui(ready&&lock.is_none(),|ui|button(ui,Icon::Plus,label(kind),false)).inner.clicked(){page.editor=Some(Editor::new(None,kind));}
                    lock_note(ui,lock);
                }
            });
            let mut simlock=settings["simlockDeviceHostsEnabled"]==true;
            if !rows(settings,"simlockDeviceHosts").is_empty()&&managed_checkbox(ui,&self.config,"simlockDeviceHostsEnabled",&mut simlock,tr("Enable Simlock hosts", "Simlock 호스트 사용")){
                job=Some((Save,"server.updateSettings",json!({"patch":{"simlockDeviceHostsEnabled":simlock}})));
            }
            let local=json!({"kind":"local","id":"local","label":"이 컴퓨터"});
            for host in std::iter::once(&local).chain(["deviceHosts","easDeviceHosts","simlockDeviceHosts"].into_iter().flat_map(|k|rows(settings,k))){
                let kind=host["kind"].as_str().unwrap_or("ssh");
                let info=hosts(&page.data).find(|v|v["id"]==host["id"]).cloned().unwrap_or_default();
                let state=&page.data["hostStatuses"][s(host,"id")];
                ui.push_id(s(host,"id"),|ui|{
                    Frame::new().fill(side()).inner_margin(10).corner_radius(8).show(ui,|ui|{
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui|{
                            ui.strong(host_title(host));
                            caption(ui,kind_title(kind));
                            for p in rows(&info,"platforms"){
                                chip(ui,platform(p),if p["available"]==true{success()}else{muted()});
                            }
                            if state["status"]!="idle"{
                                status_chip(ui,state);
                            }
                            if kind!="local"&&ui.add_enabled(ready&&!policy.locked(collection(kind)),egui::Button::new(tr("Edit", "편집"))).clicked(){page.editor=Some(Editor::new(Some(host),kind));}
                            if enabled&&ui.button(tr("Reconnect", "다시 연결")).clicked(){job=Some((List,"device.list",json!({"retryHostId":host["id"]})));}
                        });
                        if let Some(detail)=state["detail"].as_str(){caption(ui,detail);}
                        if kind!="local"{return;}
                        for (key,name) in [("agent","agent-device"),("hub","expo-device-hub")]{
                            let tool=&info["tools"][key];
                            if tool.is_null(){continue;}
                            let installed=rows(tool,"installedVersions").iter().filter_map(Value::as_str).collect::<Vec<_>>();
                            ui.horizontal_wrapped(|ui|{
                                ui.monospace(name);
                                caption(ui,if installed.is_empty(){tr("Not installed", "미설치")}else{installed[0]});
                                if !installed.contains(&s(tool,"requiredVersion")){
                                    let text=message!("Install {}", "{} 설치", s(tool,"requiredVersion"));
                                    if ui.add_enabled(enabled,egui::Button::new(text)).on_hover_text(tr("Installs via npm for this profile only.", "npm을 통해 이 프로필에만 설치합니다.")).clicked(){
                                        page.tool=key;
                                        job=Some((Tool,"device.list",json!({"updateTool":key,"retryHostId":"local"})));
                                    }
                                }
                            });
                        }
                    });
                });
                ui.add_space(5.);
            }
            caption(ui,tr("Local iOS devices require Xcode, and Android devices require the Android SDK. agent-device handles agent and iOS input. expo-device-hub provides the live view for remote web clients.", "로컬 iOS는 Xcode, Android는 SDK가 필요합니다. agent-device는 에이전트와 iOS 입력에, expo-device-hub는 원격 웹 클라이언트의 실시간 보기에 사용됩니다."));
        });
        if let Some((op, method, params)) = job {
            self.device_job(op, method, params);
        }
        if opening {
            self.settings.visible = false;
            self.tools.panel = Panel::Device;
            self.load_devices();
        }
    }
}
