//! Native host enrollment. Only safe summaries are kept by the view.
use super::*;
use forms::{card, date};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Page {
    pub(super) show: bool,
    info: Value,
    client: Value,
    next: Option<Instant>,
    address: String,
    relay: String,
    error: String,
    login: Value,
    starting: bool,
    logout: bool,
    check: Option<Instant>,
    confirm: bool,
    installing: bool,
}
type Request = (&'static str, Value);

fn stage(progress: &Value) -> &'static str {
    match s(progress, "stage") {
        "waiting_for_lock" => "다른 설치가 끝나기를 기다리는 중",
        "downloading" => "다운로드 중",
        "verifying" => "파일 해시 확인 중",
        "extracting" => "압축 해제 중",
        "installing" => "설치 중",
        _ => "터널 프로그램 확인 중",
    }
}
impl Page {
    fn prerequisites(&self, ui: &mut Ui, policy: Policy<'_>) -> Option<Request> {
        let mut action = None;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("로컬 서버");
                if let Some(origin) = self.info["origin"].as_str() {
                    chip(ui, "실행 중", success());
                    caption(ui, origin);
                } else {
                    chip(ui, "꺼짐", muted());
                    let denied = lock_note(ui, policy.denial("local-browser"));
                    if ui.add_enabled(!denied, egui::Button::new("시작")).clicked() {
                        action = Some(("desktop.listener", json!({"enabled":true,"port":0})));
                    }
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.strong("cloudflared");
                if self.client.is_null() {
                    ui.spinner();
                } else if self.client["status"] == "available" {
                    chip(ui, s(&self.client, "version"), success());
                    caption(
                        ui,
                        match s(&self.client, "source") {
                            "managed" => "앱에서 관리",
                            "override" => "사용자 지정 경로",
                            _ => "시스템에 설치됨",
                        },
                    );
                } else if self.client["status"] == "missing" {
                    if ui
                        .button(format!("{} 설치", s(&self.client, "version")))
                        .clicked()
                    {
                        action = Some(("cloud.installRelayClient", json!({})));
                    }
                } else {
                    ui.colored_label(error_color(), "이 시스템에 맞는 설치 파일이 없습니다.");
                }
            });
            if self.client["status"] == "missing" {
                caption(
                    ui,
                    "설치 시 이 프로필에 터널 프로그램을 내려받고 배포본의 해시를 확인합니다.",
                );
            }
        });
        action
    }
    fn enroll(&mut self, ui: &mut Ui) -> Option<Request> {
        let mut action = None;
        let r = &self.info["hostRequest"];
        if matches!(s(r, "status"), "pending" | "approved") {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    chip(
                        ui,
                        if r["status"] == "approved" {
                            "승인됨"
                        } else {
                            "승인 대기 중"
                        },
                        accent(),
                    );
                    ui.strong(s(r, "for"));
                });
                ui.label("계정으로 로그인한 기기에서 이 코드가 일치하는지 확인한 후 승인하세요.");
                ui.label(RichText::new(s(r, "code")).monospace().size(25.).strong());
                caption(
                    ui,
                    &format!("{} 만료  ·  자동으로 확인합니다.", date(&r["expiresAt"])),
                );
                if let Some(msg) = r["lastError"].as_str() {
                    ui.colored_label(error_color(), msg);
                }
                ui.horizontal_wrapped(|ui| {
                    let data = json!({"requestId":r["requestId"]});
                    if ui.button("지금 확인").clicked() {
                        action = Some(("desktop.connect.poll", data.clone()));
                    }
                    if ui.button("요청 취소").clicked() {
                        action = Some(("desktop.connect.cancel", data));
                    }
                });
            });
            return action;
        }
        heading(ui, "계정 연결");
        card(ui, |ui| {
            if r.is_object() {
                let status = match s(r, "status") {
                    "rejected" => "승인이 거절되었습니다.",
                    "cancelled" => "요청을 취소했습니다.",
                    "expired" => "승인 시간이 지났습니다.",
                    _ => "연결 요청을 다시 보내주세요.",
                };
                caption(ui, status);
            }
            ui.label("릴레이 주소");
            ui.add(
                egui::TextEdit::singleline(&mut self.relay)
                    .hint_text("https://")
                    .desired_width(f32::INFINITY),
            );
            ui.label("계정 이메일");
            ui.add(
                egui::TextEdit::singleline(&mut self.address)
                    .hint_text("name@example.com")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(5.);
            caption(
                ui,
                "요청을 보내면 위 릴레이에 이메일, 기기 이름과 환경 정보가 전달됩니다. 승인하면 이 컴퓨터에 원격으로 접속할 수 있는 터널이 열립니다.",
            );
            let ready = self.info["origin"].is_string() && self.client["status"] == "available";
            if ui
                .add_enabled(
                    ready && !self.address.trim().is_empty() && !self.relay.trim().is_empty(),
                    egui::Button::new("연결 요청 보내기"),
                )
                .clicked()
            {
                action = Some((
                    "desktop.connect.enroll",
                    json!({"relayUrl":self.relay.trim(),"address":self.address.trim()}),
                ));
            }
        });
        action
    }
    fn linked(&mut self, ui: &mut Ui, policy: Policy<'_>) -> Option<Request> {
        let mut action = None;
        let info = &self.info;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if info["linkRevoked"] == true {
                    chip(ui, "권한 해제됨", error_color());
                } else if info["tunnelHostname"].is_string() {
                    chip(ui, "온라인", success());
                } else {
                    chip(ui, "계정 연결됨", accent());
                }
                ui.strong(s(info, "cloudUserId"));
            });
            caption(ui, s(info, "relayUrl"));
            if let Some(hostname) = info["tunnelHostname"].as_str() {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(hostname);
                    if button(ui, Icon::Clone, "주소 복사", false).clicked() {
                        ui.ctx().copy_text(format!("https://{hostname}"));
                    }
                });
                caption(
                    ui,
                    &format!(
                        "터널 연결 {}개   {}",
                        info["runtime"]["readyConnections"]
                            .as_u64()
                            .unwrap_or_default(),
                        s(&info["runtime"], "protocol")
                    ),
                );
            } else if info["managedTunnelActive"] == true {
                caption(ui, "터널에서 로컬 서버로 연결되기를 기다리고 있습니다.");
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("외부 접속 확인").clicked() {
                    action = Some(("desktop.connect.reachability", json!({})));
                }
                match s(&info["reachability"], "status") {
                    "reachable" => {
                        chip(ui, "접속 가능", success());
                    }
                    "unreachable" => {
                        ui.colored_label(error_color(), s(&info["reachability"], "reason"));
                    }
                    _ => {}
                }
            });
            if let Some(fix) = info["reachability"]["fix"].as_str() {
                caption(ui, fix);
            }
        });
        card(ui, |ui| {
            let mut events = info["publishAgentActivity"] == true;
            let mut hold = info["holdWebhooksWhileOffline"] == true;
            let mut live = info["liveActivitiesEnabled"] == true;
            if ui
                .checkbox(&mut events, "에이전트 활동 알림 보내기")
                .changed()
            {
                action = Some((
                    "desktop.connect.preferences",
                    json!({"publishAgentActivity":events}),
                ));
            }
            let blocked = lock_note(ui, policy.denial("webhookTasks"));
            if ui
                .add_enabled(
                    !blocked,
                    egui::Checkbox::new(&mut hold, "오프라인 동안 웹훅 보관"),
                )
                .changed()
            {
                action = Some((
                    "desktop.connect.preferences",
                    json!({"publishAgentActivity":events,"holdWebhooksWhileOffline":hold}),
                ));
            }
            if ui.checkbox(&mut live, "실시간 활동 표시").changed() {
                action = Some((
                    "desktop.connect.live-activity-preference",
                    json!({"liveActivitiesEnabled":live}),
                ));
            }
        });
        self.disconnect(ui).or(action)
    }
    fn disconnect(&mut self, ui: &mut Ui) -> Option<Request> {
        let mut action = None;
        if self.confirm {
            ui.colored_label(
                error_color(),
                "이 기기의 터널을 닫고 Connect로 로그인한 세션을 종료합니다.",
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("연결 해제 확인").clicked() {
                    action = Some(("desktop.connect.disconnect", json!({})));
                }
                if ui.button("돌아가기").clicked() {
                    self.confirm = false;
                }
            });
        } else if ui.button("계정 연결 해제").clicked() {
            self.confirm = true;
        }
        action
    }
}

impl App {
    pub(crate) fn show_connect(&mut self) {
        self.settings.connect.show = true;
        self.load(Job::RelayInfo, "desktop.connect.overview", json!({}));
        self.load(Job::RelayClient, "cloud.getRelayClientStatus", json!({}));
    }
    pub(crate) fn receive_connect(&mut self, job: Job, result: Result<Value, String>) {
        if job == Job::RelayLogin {
            self.login_result(result);
            return;
        }
        let page = &mut self.settings.connect;
        if !page.show {
            return;
        }
        let Ok(result) = result else {
            page.error = result.unwrap_err();
            page.installing = false;
            return;
        };
        match job {
            Job::RelayInfo => {
                if page.info.is_null() {
                    page.relay = result["relayUrl"]
                        .as_str()
                        .or(result["configuredUrl"].as_str())
                        .unwrap_or("")
                        .into();
                }
                page.info = result;
                page.next = Some(Instant::now() + Duration::from_secs(3));
            }
            Job::RelayClient => page.client = result,
            _ => {
                page.installing = false;
                page.address.clear();
                page.confirm = false;
                page.logout = false;
                if result["relay"] == "check-account" {
                    page.error="이 컴퓨터에서 연결을 종료했습니다. 계정의 기기 목록에서도 연결 상태를 확인하세요.".into();
                }
                if result["status"] == "available" {
                    page.client = result;
                }
                self.load(Job::RelayInfo, "desktop.connect.overview", json!({}));
            }
        }
    }
    pub(super) fn connect_screen(&mut self, ui: &mut Ui) {
        let mut busy = self.jobs.busy(Job::RelayAction) || self.jobs.busy(Job::RelayLogin);
        if !busy && let Some(when) = self.settings.connect.check {
            let wait = when.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.settings.connect.check = None;
                self.load(
                    Job::RelayLogin,
                    "desktop.connect.login-check",
                    json!({"id":self.settings.connect.login["id"]}),
                );
                busy = true;
            } else {
                ui.ctx().request_repaint_after(wait);
            }
        }
        if !busy
            && !self.jobs.busy(Job::RelayInfo)
            && self
                .settings
                .connect
                .next
                .is_some_and(|v| Instant::now() >= v)
        {
            self.settings.connect.next = None;
            self.load(Job::RelayInfo, "desktop.connect.overview", json!({}));
        }
        ui.ctx()
            .request_repaint_after(Duration::from_secs(if busy { 1 } else { 3 }));
        ui.horizontal_wrapped(|ui| {
            heading(ui, "T3 Connect");
            if busy {
                ui.spinner();
            } else if button(ui, Icon::Refresh, "새로고침", false).clicked() {
                self.settings.connect.error.clear();
                self.show_connect();
            }
        });
        let view = &mut self.settings.connect;
        if !view.error.is_empty() {
            ui.colored_label(error_color(), &view.error);
        }
        if busy && view.installing {
            caption(ui, stage(&self.jobs.workspace.relay_progress().borrow()));
        }
        if view.info.is_null() {
            return;
        }
        let mut action = None;
        let mut patch = Value::Null;
        ui.add_enabled_ui(!busy,|ui|{
            let policy=Policy::from_config(&self.config);
            if lock_note(ui,policy.denial("connect")){
                if view.info["linked"]==true || view.info["desiredLinkMode"].is_string(){action=view.disconnect(ui);}
                if view.info["authorized"]==true{action=Page::logout_button(ui, &mut view.logout).or_else(||action.take());}
            }else{
            action=view.prerequisites(ui,policy);
            let enrolling=matches!(s(&view.info["hostRequest"],"status"),"pending"|"approved");
            if !enrolling{action=view.account(ui).or_else(||action.take());}
            let next=if view.info["linked"]==true{view.linked(ui,policy)}
                else if enrolling||view.login.is_null()&&view.info["authorized"]!=true{view.enroll(ui)}
                else{None};
            action=next.or_else(||action.take());
            }
            heading(ui,"기기 승인");
            let mut approve=self.config["settings"]["requireConnectDeviceApproval"]==true;
            if managed_checkbox(ui, &self.config, "requireConnectDeviceApproval", &mut approve, "새 기기를 연결하기 전에 이 컴퓨터에서 승인"){patch=json!({"requireConnectDeviceApproval":approve});}
            caption(ui,"승인 요청과 연결된 기기는 ‘기기와 앱’에서 관리합니다.");
            heading(ui,"게스트 공유");
            let mut guests=self.config["settings"]["guestSharingEnabled"]==true;
            if managed_checkbox(ui, &self.config, "guestSharingEnabled", &mut guests, "대화별 게스트 초대 허용"){patch=json!({"guestSharingEnabled":guests});}
            caption(ui,"대화 메뉴에서 24시간 동안 사용할 초대 링크를 만들 수 있습니다. 게스트의 메시지는 내가 승인해야 전송됩니다.");
        });
        if let Some((op, input)) = action {
            view.error.clear();
            view.installing = op == "cloud.installRelayClient";
            let job = if op.starts_with("desktop.connect.login-") {
                view.starting = op.ends_with("-start");
                Job::RelayLogin
            } else {
                Job::RelayAction
            };
            self.load(job, op, input);
        }
        if patch.is_object() {
            self.load(
                Job::Settings,
                "server.updateSettings",
                json!({"patch":patch}),
            );
        }
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn test_connect(&mut self) {
        self.open_settings(10);
        self.settings.peers.leave();
        self.show_connect();
    }
}

impl Page {
    fn account(&mut self, ui: &mut Ui) -> Option<Request> {
        let mut action = None;
        let info = &self.info;
        let signed_in = info["authorized"] == true;
        let scheduled = info["desiredLinkMode"].is_string();
        let linked = info["linked"] == true;
        if !signed_in && info["loginConfigured"] != true {
            ui.collapsing("로그인 설정", |ui| {
                caption(
                    ui,
                    "브라우저와 기기 코드 로그인을 사용하려면 시작 환경에 다음 값을 지정하세요.",
                );
                for key in [
                    "T3CODE_RELAY_URL",
                    "T3CODE_CLERK_PUBLISHABLE_KEY",
                    "T3CODE_CLERK_CLI_OAUTH_CLIENT_ID",
                ] {
                    ui.monospace(key);
                }
                caption(
                    ui,
                    "아래에서 이메일로 기존 계정에 연결을 요청할 수도 있습니다.",
                );
            });
            return action;
        }
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("T3 계정");
                if signed_in {
                    chip(ui, "로그인됨", success());
                }
                if let Some(site) = info["configuredUrl"].as_str() {
                    caption(ui, site);
                }
            });
            if self.login.is_object() {
                let link = s(&self.login, "url");
                if let Some(code) = self.login["userCode"].as_str() {
                    caption(ui, "다른 기기에서 아래 주소를 열고 코드를 입력하세요.");
                    ui.hyperlink(s(&self.login, "verificationUri"));
                    ui.label(RichText::new(code).monospace().size(23.).strong());
                } else {
                    caption(ui, "브라우저에서 로그인한 뒤 이 창으로 돌아오세요.");
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("로그인 페이지 열기").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                    }
                    if button(ui, Icon::Clone, "주소 복사", false).clicked() {
                        ui.ctx().copy_text(link.to_owned());
                    }
                    if ui.button("취소").clicked() {
                        action = Some((
                            "desktop.connect.login-abort",
                            json!({"id":self.login["id"]}),
                        ));
                    }
                });
                return;
            }
            if !signed_in {
                caption(
                    ui,
                    "로그인한 뒤 이 컴퓨터의 원격 접속과 알림 설정을 선택할 수 있습니다.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.button("브라우저로 로그인").clicked() {
                        action = Some(("desktop.connect.login-start", json!({})));
                    }
                    if ui.button("기기 코드로 로그인").clicked() {
                        action = Some(("desktop.connect.login-start", json!({"headless":true})));
                    }
                });
                return;
            }
            if scheduled {
                let text = if info["desiredLinkMode"] == "publish_only" {
                    "알림을 보냅니다."
                } else {
                    "원격 접속을 허용합니다."
                };
                caption(ui, &format!("서버가 시작되면 {text}"));
                if ui.button("연결 예약 취소").clicked() {
                    action = Some(("desktop.connect.disconnect", json!({})));
                }
            } else if info["managedTunnelActive"] != true {
                caption(
                    ui,
                    "원격 접속을 허용하면 터널을 통해 이 컴퓨터에 연결할 수 있습니다. 알림만 선택하면 활동 정보만 보냅니다.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.client["status"] == "available",
                            egui::Button::new("원격 접속 허용"),
                        )
                        .clicked()
                    {
                        action = Some(("desktop.connect.link", json!({})));
                    }
                    if !linked && ui.button("알림만 보내기").clicked() {
                        action = Some(("desktop.connect.link", json!({"publishOnly":true})));
                    }
                });
            }
            action = Page::logout_button(ui, &mut self.logout).or_else(|| action.take());
        });
        action
    }
    fn logout_button(ui: &mut Ui, logout: &mut bool) -> Option<Request> {
        let mut action = None;
        if *logout {
            ui.colored_label(
                error_color(),
                "이 컴퓨터의 계정 연결과 원격 세션을 종료하고 로그인 정보를 삭제합니다.",
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("로그아웃 확인").clicked() {
                    action = Some(("desktop.connect.logout", json!({})));
                }
                if ui.button("취소").clicked() {
                    *logout = false;
                }
            });
        } else if ui.button("로그아웃").clicked() {
            *logout = true;
        }
        action
    }
}
impl App {
    fn cancel_connect_login(&self, request: &Value) {
        let Some(id) = request["id"].as_str() else {
            return;
        };
        let workspace = self.jobs.workspace.clone();
        let args = json!({"id":id});
        self.jobs.runtime.spawn(async move {
            let _ = workspace.call("desktop.connect.login-abort", args).await;
        });
    }
    pub(super) fn leave_connect(&mut self) {
        self.cancel_connect_login(&self.settings.connect.login);
        self.settings.connect = Default::default();
    }
    fn login_result(&mut self, result: Result<Value, String>) {
        let page = &mut self.settings.connect;
        if !page.starting && page.login.is_null() {
            if let Ok(data) = result {
                self.cancel_connect_login(&data);
            }
            return;
        }
        let starting = std::mem::take(&mut page.starting);
        if let Ok(data) = &result
            && data["status"] == "pending"
        {
            if starting {
                page.login = data.clone();
            }
            let delay = Duration::from_millis(
                data["retryAfterMs"]
                    .as_u64()
                    .unwrap_or(900)
                    .clamp(100, 300000),
            );
            page.check = Some(Instant::now() + delay);
            return;
        }
        page.login = Value::Null;
        page.check = None;
        if let Err(e) = result {
            page.error = e;
        }
        self.load(Job::RelayInfo, "desktop.connect.overview", json!({}));
    }
}
