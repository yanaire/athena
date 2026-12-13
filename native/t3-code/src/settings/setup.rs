//! Per-instance login, device authorization and managed runtime installation.
use super::*;
use crate::locale::{message, tr};
use forms::card;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use zeroize::Zeroize;

#[derive(Default)]
pub(super) struct Panel {
    instance: String,
    auth: Value,
    package: Value,
    confirm: &'static str,
    answers: BTreeMap<String, String>,
    callback: String,
    version: String,
    error: String,
    next: Option<Instant>,
    device: bool,
    terminal: crate::panels::LoginTerminal,
}
type Request = (&'static str, Value);

impl Drop for Panel {
    fn drop(&mut self) {
        self.erase();
    }
}

impl Panel {
    fn erase(&mut self) {
        for text in self.answers.values_mut() {
            text.zeroize();
        }
        self.answers.clear();
        self.callback.zeroize();
    }
    fn interaction(&mut self, ui: &mut Ui, busy: bool) -> Option<Request> {
        let state = &self.auth;
        let form = &state["interaction"];
        let mut send = None;
        let mut respond = |v: Value| {
            send = Some((
                "provider.auth.respond",
                json!({"flowId":state["flowId"],"interactionId":form["id"],"response":v}),
            ));
        };
        match s(form, "type") {
            "browser" | "deviceCode" => {
                if form["type"] == "deviceCode" {
                    caption(
                        ui,
                        tr(
                            "Enter the code below on the page that opened. Never share this code with anyone.",
                            "열린 페이지에 아래 코드를 입력하세요. 다른 사람에게 코드를 보내지 마세요.",
                        ),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(s(form, "userCode"))
                                .size(23.)
                                .strong()
                                .monospace(),
                        );
                        if ui.button(tr("Copy code", "코드 복사")).clicked() {
                            ui.ctx().copy_text(s(form, "userCode").into());
                        }
                    });
                }
                if form["requiresConsent"] == true {
                    ui.label(s(form, "url"));
                    ui.horizontal(|ui| {
                        for (name, action) in [
                            (tr("Allow", "허용"), "accept"),
                            (tr("Decline", "거절"), "decline"),
                        ] {
                            if ui.button(name).clicked() {
                                if action == "accept" {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(s(form, "url")));
                                }
                                respond(json!({"type":"browser","action":action}));
                            }
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.hyperlink_to(
                            tr("Open browser", "브라우저에서 인증하기"),
                            s(form, "url"),
                        );
                        if ui.button(tr("Copy sign-in link", "링크 복사")).clicked() {
                            ui.ctx().copy_text(s(form, "url").into());
                        }
                    });
                }
                if form["acceptsCallback"] == true {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.callback)
                            .desired_width(f32::INFINITY)
                            .password(true)
                            .hint_text(tr(
                                "Authorization code or redirect URL",
                                "인증 코드 또는 리디렉션 주소",
                            )),
                    );
                    if !self.callback.trim().is_empty()
                        && primary(ui, Icon::Check, tr("Complete sign-in", "인증 완료")).clicked()
                    {
                        send = Some((
                            "provider.auth.complete",
                            json!({"flowId":state["flowId"],"callbackUrl":self.callback.trim()}),
                        ));
                    }
                }
            }
            "terminal" => {
                caption(
                    ui,
                    tr(
                        "The provider opened this terminal for sign-in. Anything you type here goes to the agent.",
                        "제공자가 시작한 로그인 터미널입니다. 이 영역에 입력하면 에이전트로 전달됩니다.",
                    ),
                );
                if let Some(value) = self.terminal.show(ui, form, busy) {
                    respond(value);
                }
            }
            "credentials" => {
                let mut complete = true;
                for field in rows(form, "fields") {
                    ui.label(s(field, "label"));
                    let value = self.answers.entry(s(field, "name").to_owned()).or_default();
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .desired_width(f32::INFINITY)
                            .password(field["secret"] == true)
                            .char_limit(16384)
                            .margin(egui::Margin::symmetric(10, 8))
                            .hint_text(tr("Enter here", "여기에 입력하세요")),
                    );
                    complete &= !value.trim().is_empty();
                }
                caption(
                    ui,
                    tr(
                        "Used only to sign in to the selected provider.",
                        "선택한 제공자의 로그인 절차에만 사용합니다.",
                    ),
                );
                if ui
                    .add_enabled_ui(complete, |ui| {
                        primary(ui, Icon::Check, tr("Sign in", "로그인"))
                    })
                    .inner
                    .clicked()
                {
                    respond(json!({"type":"credentials","values":self.answers}));
                }
            }
            _ => {
                ui.spinner();
            }
        }
        send
    }
    fn login(&mut self, ui: &mut Ui, p: &Value, busy: bool) -> Option<Request> {
        let mut action = None;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("Account", "계정"));
                let account = &p["auth"];
                if account["status"] == "authenticated" {
                    chip(ui, tr("Signed in", "로그인됨"), success());
                    if let Some(address) = account["email"].as_str() {
                        ui.label(address);
                    }
                    if let Some(kind) = account["type"].as_str() {
                        caption(ui, kind);
                    }
                } else if account["status"] == "unauthenticated" {
                    chip(ui, tr("Signed out", "로그아웃됨"), muted());
                }
            });
            ui.add_space(6.);
            if matches!(s(&self.auth, "phase"), "starting" | "waiting" | "verifying") {
                match s(&self.auth, "phase") {
                    "waiting" => action = self.interaction(ui, busy),
                    phase => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(if phase == "starting" {
                                tr("Starting sign-in…", "인증을 준비하는 중")
                            } else {
                                tr("Checking your account…", "계정 확인 중")
                            });
                        });
                    }
                }
                if button(ui, Icon::Stop, tr("Cancel sign-in", "로그인 취소"), false).clicked()
                {
                    action = Some((
                        "provider.auth.cancel",
                        json!({"flowId":self.auth["flowId"]}),
                    ));
                }
                return;
            }
            if let Some(message) = self.auth["message"].as_str() {
                ui.colored_label(error_color(), message);
            }
            if self.auth["phase"] == "cancelled" {
                caption(ui, tr("Sign-in canceled.", "인증을 취소했습니다."));
            }
            if self.auth["credentialOwner"] == "t3" {
                caption(
                    ui,
                    tr(
                        "To connect this app’s copy of Codex, allow ChatGPT to share a token.",
                        "ChatGPT에서 토큰 공유를 허용해 이 앱 전용 Codex로 연결합니다.",
                    ),
                );
            } else if p["driver"] == "codex" {
                ui.checkbox(
                    &mut self.device,
                    tr(
                        "Use a ChatGPT sign-in code on another device",
                        "다른 기기에서 ChatGPT 인증 코드 사용",
                    ),
                );
            }
            ui.horizontal_wrapped(|ui|{
                for method in rows(&self.auth,"methods"){
                    let label=match s(method,"id"){
                        "chatgpt"=>tr("Sign in with ChatGPT", "ChatGPT로 로그인"),"chatgpt-change-account"=>tr("Use a different account", "다른 계정 사용"),"apiKey"=>tr("API key", "API 키"),
                        _=>s(method,"name"),
                    };
                    if button(ui,Icon::Arrow,label,false).clicked(){
                        action=Some(("provider.auth.start",json!({"methodId":method["id"],"callbackMode":if self.device{"client"}else{"server"}})));
                    }
                    if method["canRemove"]==true&&ui.small_button(tr("Remove connection", "연결 삭제")).clicked(){
                        action=Some(("provider.auth.removeMethod",json!({"methodId":method["id"]})));
                    }
                }
                if (p["auth"]["canLogout"]==true||p["auth"]["status"]=="unknown")
                    && ui.button(if self.confirm=="logout"{tr("Confirm sign-out for the shared account", "공유 계정 로그아웃 확인")}else{tr("Sign out", "로그아웃")}).clicked(){
                        if self.confirm=="logout"{action=Some(("provider.auth.logout",json!({})));}
                        else{self.confirm="logout";}
                    }
            });
            if p["driver"] == "acpRegistry" && rows(&self.auth, "methods").is_empty() {
                caption(
                    ui,
                    tr(
                        "This agent has no supported sign-in methods. You can set environment variables in the provider editor.",
                        "에이전트가 지원하는 로그인 방식이 없습니다. 제공자 편집 화면에서 환경 변수를 지정할 수 있습니다.",
                    ),
                );
            } else if self.auth["credentialOwner"] != "t3" {
                caption(
                    ui,
                    tr(
                        "Agents that use the same settings folder share this sign-in.",
                        "같은 설정 폴더를 사용하는 에이전트는 로그인 상태를 공유합니다.",
                    ),
                );
            }
        });
        action
    }

    fn installation(&mut self, ui: &mut Ui, p: &Value) -> Option<Request> {
        let mut action = None;
        let package = &self.package;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("Executable", "실행 파일"));
                match s(package, "source") {
                    "managed" => chip(ui, tr("Managed by the app", "앱에서 관리"), success()),
                    "local" => chip(ui, tr("Installed locally", "로컬 설치"), muted()),
                    _ => chip(ui, tr("Not installed", "설치되지 않음"), muted()),
                };
                if let Some(version) = package["installedVersion"].as_str() {
                    ui.label(version);
                }
            });
            if let Some(path) = package["executablePath"].as_str() {
                caption(ui, path);
            }
            if p["setup"]["canInstall"] != true {
                return;
            }
            ui.add_space(8.);
            let phase = s(package, "phase");
            if matches!(phase, "downloading" | "extracting" | "verifying") {
                let bytes = package["downloadedBytes"].as_u64().unwrap_or_default() as f32;
                let total = package["totalBytes"].as_u64().unwrap_or_default() as f32;
                let label = match phase {
                    "downloading" if total > 0. => {
                        format!("{:.1} / {:.1} MB", bytes / 1e6, total / 1e6)
                    }
                    "downloading" => message!(
                        "Downloading · {:.1} MB",
                        "다운로드 중 · {:.1} MB",
                        bytes / 1e6
                    ),
                    "extracting" => tr("Extracting…", "압축 해제 중").into(),
                    _ => tr("Verifying version…", "버전 확인 중").into(),
                };
                ui.add(
                    egui::ProgressBar::new((bytes / total.max(1.)).min(1.))
                        .animate(true)
                        .text(label),
                );
                if button(
                    ui,
                    Icon::Stop,
                    tr("Cancel installation", "설치 취소"),
                    false,
                )
                .clicked()
                {
                    action = Some((
                        "provider.install.cancel",
                        json!({"operationId":package["operationId"]}),
                    ));
                }
                return;
            }
            match phase {
                "succeeded" => {
                    ui.colored_label(
                        success(),
                        tr("Installation complete.", "설치가 완료되었습니다."),
                    );
                }
                "cancelled" => caption(ui, tr("Installation canceled.", "설치를 취소했습니다.")),
                "failed" => {
                    ui.colored_label(error_color(), s(package, "message"));
                }
                _ => {}
            }
            caption(
                ui,
                tr(
                    "The app checks the official download’s checksum and version, then installs it in a separate folder. Your local installation stays unchanged.",
                    "공식 배포 파일의 체크섬과 버전을 검증해 이 앱 전용 폴더에 설치합니다. 로컬 설치는 그대로 유지됩니다.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if p["versionAdvisory"]["canInstallVersion"] == true {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.version)
                            .desired_width(148.)
                            .hint_text(tr("Version (default: latest)", "버전 · 기본값은 최신")),
                    );
                }
                let label = if self.confirm == "install" {
                    tr("Confirm installation", "설치 확인")
                } else if package["canRemove"] == true {
                    tr("Update", "업데이트")
                } else {
                    tr("Install for this app", "앱 전용 설치")
                };
                if button(ui, Icon::Plus, label, false).clicked() {
                    if self.confirm == "install" {
                        let mut fields = json!({});
                        if !self.version.trim().is_empty() {
                            fields["targetVersion"] = json!(self.version.trim());
                        }
                        action = Some(("provider.install.start", fields));
                    } else {
                        self.confirm = "install";
                    }
                }
                if package["canRemove"] == true
                    && ui
                        .button(if self.confirm == "remove" {
                            tr("Confirm removal", "삭제 확인")
                        } else {
                            tr("Remove managed version", "관리 버전 삭제")
                        })
                        .clicked()
                {
                    if self.confirm == "remove" {
                        action = Some(("provider.install.remove", json!({})));
                    } else {
                        self.confirm = "remove";
                    }
                }
                if !self.confirm.is_empty() && ui.button(tr("Cancel", "취소")).clicked() {
                    self.confirm = "";
                }
            });
        });
        action
    }
}

impl App {
    pub(super) fn open_provider_setup(&mut self, p: &Value) {
        self.settings
            .provider_setup
            .insert(Panel::default())
            .instance = s(p, "instanceId").into();
        self.load(
            Job::ProviderSignIn,
            "provider.auth.subscribe",
            json!({"instanceId":p["instanceId"]}),
        );
        if p["driver"] != "acpRegistry" {
            self.load(
                Job::ProviderInstall,
                "provider.install.subscribe",
                json!({"instanceId":p["instanceId"]}),
            );
        }
    }

    pub(crate) fn setup_error(&mut self, error: String) {
        if let Some(panel) = &mut self.settings.provider_setup {
            panel.error = error;
        }
    }

    pub(crate) fn receive_provider_setup(&mut self, job: Job, data: Value) {
        if let Some(panel) = &mut self.settings.provider_setup {
            let refreshed = matches!(s(&data, "phase"), "succeeded" | "failed" | "cancelled");
            if job == Job::ProviderSignIn {
                if data["instanceId"] != panel.instance {
                    return;
                }
                if data["interaction"]["id"] != panel.auth["interaction"]["id"]
                    || data["flowId"] != panel.auth["flowId"]
                {
                    panel.erase();
                    panel.terminal = Default::default();
                }
                panel.auth = data;
            } else {
                panel.package = data;
            }
            panel.next = Some(Instant::now() + Duration::from_millis(320));
            if refreshed || job == Job::ProviderInstall {
                self.load(Job::Config, "server.getConfig", json!({}));
            }
        }
    }

    pub(super) fn provider_setup_screen(&mut self, ui: &mut Ui) -> bool {
        let Some(panel) = self.settings.provider_setup.as_mut() else {
            return false;
        };
        let Some(p) = rows(&self.config, "providers")
            .iter()
            .find(|p| p["instanceId"] == panel.instance)
        else {
            self.settings.provider_setup = None;
            return false;
        };
        let back = ui
            .horizontal_wrapped(|ui| {
                let back = button(ui, Icon::Back, tr("Providers", "제공자"), false).clicked();
                ui.strong(s(p, "displayName"));
                caption(ui, &panel.instance);
                back
            })
            .inner;
        if back {
            self.settings.provider_setup = None;
            return true;
        }
        if !panel.error.is_empty() {
            ui.colored_label(error_color(), &panel.error);
        }
        let mut action = None;
        if p["setup"]["canAuthenticate"] == true {
            if panel.auth.is_null() {
                ui.spinner();
            } else {
                action = panel.login(ui, p, self.jobs.busy(Job::ProviderSignIn));
            }
        }
        if p["driver"] != "acpRegistry" {
            if panel.package.is_null() {
                ui.spinner();
            } else if let Some(request) = panel.installation(ui, p) {
                action = Some(request);
            }
        }
        if let Some((method, mut data)) = action {
            panel.error.clear();
            panel.erase();
            panel.confirm = "";
            panel.next = None;
            data["instanceId"] = json!(panel.instance);
            let job = if method.starts_with("provider.auth.") {
                Job::ProviderSignIn
            } else {
                Job::ProviderInstall
            };
            self.load(job, method, data);
        } else {
            let auth = matches!(
                s(&panel.auth, "phase"),
                "starting" | "waiting" | "verifying"
            );
            let install = matches!(
                s(&panel.package, "phase"),
                "downloading" | "extracting" | "verifying"
            );
            if auth || install {
                let wait = panel
                    .next
                    .unwrap_or_else(Instant::now)
                    .saturating_duration_since(Instant::now());
                ui.ctx()
                    .request_repaint_after(wait.max(Duration::from_millis(75)));
                if wait.is_zero() {
                    let input = json!({"instanceId":panel.instance});
                    if auth && !self.jobs.busy(Job::ProviderSignIn) {
                        self.load(
                            Job::ProviderSignIn,
                            "provider.auth.subscribe",
                            input.clone(),
                        );
                    }
                    if install && !self.jobs.busy(Job::ProviderInstall) {
                        self.load(Job::ProviderInstall, "provider.install.subscribe", input);
                    }
                }
            }
        }
        true
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn login_input_ready(&self) -> bool {
        self.settings
            .provider_setup
            .as_ref()
            .is_some_and(|p| p.auth["interaction"]["type"] == "credentials")
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn test_login(&mut self, proceed: bool) {
        if !proceed {
            self.open_settings(2);
            self.settings.provider_edit = None;
            let p = rows(&self.config, "providers")
                .iter()
                .find(|p| p["instanceId"] == "codex")
                .unwrap()
                .clone();
            self.open_provider_setup(&p);
        } else {
            self.load(
                Job::ProviderSignIn,
                "provider.auth.start",
                json!({"instanceId":"codex","methodId":"apiKey"}),
            );
        }
    }
}
