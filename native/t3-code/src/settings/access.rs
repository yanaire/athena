//! Credentials are displayed once and deliberately excluded from window state.
use super::*;
use crate::locale::{message, tr};
use forms::{card, date};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

pub(super) const LEVELS: &[(&str, &str)] = &[
    ("read-only", "읽기 전용"),
    ("approval-required", "승인 필요"),
    ("auto-accept-edits", "편집 자동 승인"),
    ("auto", "자동"),
    ("full-access", "전체 접근"),
];
const PERMISSIONS: &[(&str, &str, &str)] = &[
    ("orchestration:read", "View environment", "대화 읽기"),
    ("orchestration:operate", "Operate tasks", "대화 실행"),
    ("filesystem:read", "Read files", "파일 읽기"),
    ("filesystem:write", "Write files", "파일 쓰기"),
    ("terminal:read", "View terminals", "터미널 읽기"),
    ("terminal:operate", "Use terminals", "터미널 제어"),
    ("settings:write", "Change environment settings", "설정 변경"),
    ("providers:manage", "Manage providers", "제공자 관리"),
    (
        "diagnostics:read",
        "View diagnostics and usage",
        "진단 보기",
    ),
    ("source-control:write", "Change source control", "소스 제어"),
    ("preview:operate", "Control previews", "미리보기 제어"),
    ("environment:maintain", "Maintain environment", "서버 관리"),
    ("access:read", "View access", "기기 보기"),
    ("access:write", "Manage access", "권한 관리"),
    ("relay:read", "View relay", "릴레이 보기"),
    ("relay:write", "Manage relay", "릴레이 관리"),
];

#[derive(Default)]
pub(super) struct Page {
    snapshot: Value,
    message: String,
    code: Option<Code>,
    port: String,
    confirm: Confirmation,
    form: bool,
    label: String,
    peer: usize,
    level: usize,
    custom: Vec<String>,
    permissions: usize,
    check: Option<Instant>,
}

// Row numbers are valid only inside one immutable access snapshot. Never
// retain a device key, session ID, pairing code or address as a confirmation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Listener,
    AllSessions,
    Device(usize),
    Session(usize),
}

#[derive(Default)]
struct Confirmation {
    last: Option<(egui::Id, u64)>,
    ready: bool,
    armed: Option<Target>,
    pressed: Option<egui::Id>,
}

impl Confirmation {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn observe(&mut self, ui: &Ui, owner: Option<egui::Id>) {
        let pass = ui.ctx().cumulative_pass_nr();
        self.ready = self.last.is_some_and(|(key, previous)| {
            Some(key) == owner && pass.checked_sub(previous) == Some(1)
        });
        if !self.ready {
            self.clear();
            if owner.is_some() {
                ui.ctx().request_repaint();
            }
        }
        self.last = owner.map(|key| (key, pass));
        if ui.input(|i| {
            i.pointer.primary_pressed()
                || !(i.pointer.primary_down() || i.pointer.primary_released())
        }) {
            self.pressed = None;
        }
    }

    fn button(&mut self, ui: &mut Ui, target: Target, title: &str, confirm: &str) -> bool {
        let armed = self.armed == Some(target);
        let response = ui.add_enabled(
            self.ready,
            egui::Button::new(if armed { confirm } else { title }),
        );
        if !super::confirmation::clicked(response, &mut self.pressed) {
            return false;
        }
        self.armed = (!armed).then_some(target);
        armed
    }
}

struct Code {
    value: String,
    id: String,
    expires: chrono::DateTime<chrono::Utc>,
    level: bool,
    qr: bool,
}
impl Drop for Code {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

type Action = (&'static str, Value);

fn qr(ui: &mut Ui, content: &str) {
    let Ok(data) = qrcode::QrCode::new(content.as_bytes()) else {
        return;
    };
    let count = data.width();
    let pixel = ui
        .available_width()
        .min(176.)
        .div_euclid((count + 8) as f32)
        .clamp(1., 6.);
    let size = pixel * (count + 8) as f32;
    let (area, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(area, 3., egui::Color32::WHITE);
    for y in 0..count {
        for x in 0..count {
            if data[(x, y)] == qrcode::Color::Dark {
                let offset = vec2((x + 4) as f32, (y + 4) as f32) * pixel;
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(area.min + offset, vec2(pixel, pixel)),
                    0.,
                    egui::Color32::BLACK,
                );
            }
        }
    }
}

fn scope_names(row: &Value) -> String {
    rows(row, "permissions")
        .iter()
        .filter_map(Value::as_str)
        .map(|key| {
            PERMISSIONS
                .iter()
                .find_map(|&(name, en, ko)| (name == key).then_some(tr(en, ko)))
                .unwrap_or(key)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Page {
    pub(super) fn leave(&mut self) {
        self.form = false;
        self.code = None;
        self.confirm.clear();
        self.message.clear();
    }

    fn pairing(&mut self, ui: &mut Ui, policy: Policy<'_>) -> Option<Action> {
        let mut action = None;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("Create pairing code", "연결 코드 만들기"));
                for (n, title) in [
                    tr("T3 client", "T3 클라이언트"),
                    tr("Link an environment", "환경 연결"),
                    tr("MCP app", "MCP 앱"),
                ]
                .iter()
                .enumerate()
                {
                    ui.selectable_value(&mut self.peer, n, *title);
                }
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.label)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(10, 7))
                    .char_limit(48)
                    .hint_text(tr("Client label (optional)", "기기나 앱 이름 (선택)")),
            );
            let mut data = json!({});
            if !self.label.trim().is_empty() {
                data["label"] = json!(self.label.trim());
            }
            if self.peer == 0 {
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in [
                        tr("Read only", "읽기 전용"),
                        tr("Standard", "기본 권한"),
                        tr("Custom", "직접 선택"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.selectable_value(&mut self.permissions, i, *name);
                    }
                });
                match self.permissions {
                    0 => {
                        data["scopes"] = json!(["orchestration:read"]);
                        caption(
                            ui,
                            tr(
                                "This client can view projects and threads.",
                                "프로젝트와 대화를 볼 수 있습니다.",
                            ),
                        );
                    }
                    1 => {
                        caption(
                            ui,
                            tr(
                                "This client can change files, run commands, and manage providers and other devices. Only share this code with a device you trust.",
                                "파일 변경, 명령 실행, 제공자와 다른 기기 관리까지 허용합니다. 신뢰하는 기기에만 공유하세요.",
                            ),
                        );
                    }
                    _ => {
                        ui.horizontal_wrapped(|ui| {
                            for &(key, en, ko) in PERMISSIONS {
                                let mut active = self.custom.iter().any(|v| v == key);
                                if ui.checkbox(&mut active, tr(en, ko)).changed() {
                                    if active {
                                        self.custom.push(key.into());
                                    } else {
                                        self.custom.retain(|v| v != key);
                                    }
                                }
                            }
                        });
                        data["scopes"] = json!(self.custom);
                    }
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (n, (mode, name)) in LEVELS.iter().enumerate() {
                        ui.add_enabled_ui(n == 0 || !policy.mode_denied(mode), |ui| {
                            let english = if *mode == "read-only" {
                                "Read only"
                            } else {
                                crate::chat::known_mode_label(mode).unwrap_or("Unknown")
                            };
                            ui.selectable_value(&mut self.level, n, tr(english, name));
                        });
                    }
                });
                lock_note(ui, policy.ceiling());
                data["access"] = json!(LEVELS[self.level].0);
                if self.peer == 1 {
                    data["purpose"] = json!("peer-link");
                }
                caption(
                    ui,
                    tr(
                        "Choose the highest permission level the other environment or app can use when starting a task.",
                        "상대 환경이나 앱에서 작업을 시작할 때 허용할 최고 권한을 선택하세요.",
                    ),
                );
            }
            let ready = if self.peer == 0 {
                self.permissions != 2 || !self.custom.is_empty()
            } else {
                self.level == 0 || !policy.mode_denied(LEVELS[self.level].0)
            };
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(ready, |ui| {
                        primary(
                            ui,
                            Icon::Plus,
                            tr(
                                "Create code (valid for 5 minutes)",
                                "5분간 유효한 코드 발급",
                            ),
                        )
                    })
                    .inner
                    .clicked()
                {
                    action = Some(("desktop.access.pairing-token", data));
                }
                if ui.button(tr("Cancel", "취소")).clicked() {
                    self.leave();
                }
            });
        });
        action
    }

    fn issued(&mut self, ui: &mut Ui) -> Option<Action> {
        let code = self.code.as_mut()?;
        let remaining = (code.expires - chrono::Utc::now()).num_seconds();
        if remaining < 0 {
            self.code = None;
            return None;
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let mut action = None;
        let mut close = false;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&code.value).monospace().size(21.).strong());
                caption(
                    ui,
                    &message!(
                        "{}:{:02} left",
                        "{}:{:02} 남음",
                        remaining / 60,
                        remaining % 60
                    ),
                );
                if ui.button(tr("Copy code", "코드 복사")).clicked() {
                    ui.ctx().copy_text(code.value.clone());
                }
            });
            let origin = s(&self.snapshot, "origin");
            let link = format!("{origin}/pair#token={}", code.value);
            caption(
                ui,
                tr(
                    "This code works only once. Do not paste it into a chat or share it publicly.",
                    "이 코드는 한 번만 사용할 수 있습니다. 채팅이나 공개된 장소에 붙여넣지 마세요.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if !code.level {
                    if ui.button(tr("Copy link", "연결 링크 복사")).clicked() {
                        ui.ctx().copy_text(link.clone());
                    }
                    ui.toggle_value(&mut code.qr, tr("QR code", "QR 코드"));
                }
                if ui.button(tr("Revoke code", "코드 폐기")).clicked() {
                    action = Some(("desktop.access.pairing-links/revoke", json!({"id":code.id})));
                }
                close = ui.button(tr("Hide", "숨기기")).clicked();
            });
            if code.qr {
                qr(ui, &link);
            }
        });
        if close || action.is_some() {
            self.code = None;
        }
        action
    }

    fn listener(&mut self, ui: &mut Ui, policy: Policy<'_>) -> Option<Action> {
        let mut action = None;
        let active = self.snapshot["origin"].is_string();
        let local_blocked = lock_note(ui, policy.denial("local-browser"));
        let remote_blocked = lock_note(ui, policy.denial("remote"));
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("Local server", "로컬 서버"));
                if active {
                    chip(ui, tr("Running", "실행 중"), success());
                    ui.monospace(s(&self.snapshot, "origin"));
                    if ui.button(tr("Copy address", "주소 복사")).clicked() {
                        ui.ctx().copy_text(s(&self.snapshot, "origin").into());
                    }
                    if self.confirm.button(
                        ui,
                        Target::Listener,
                        tr("Stop", "중지"),
                        tr("Confirm stop", "연결 중지 확인"),
                    ) {
                        action = Some(("desktop.listener", json!({"enabled":false})));
                        self.leave();
                    }
                } else {
                    chip(ui, tr("Off", "꺼짐"), muted());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.port)
                            .hint_text(tr("Auto port", "자동 포트"))
                            .desired_width(95.)
                            .char_limit(5),
                    );
                    let port = if self.port.is_empty() {
                        Some(0)
                    } else {
                        self.port.parse::<u16>().ok().filter(|v| *v >= 1024)
                    };
                    if ui
                        .add_enabled_ui(!local_blocked && port.is_some(), |ui| {
                            button(ui, Icon::Arrow, tr("Start server", "서버 시작"), false)
                        })
                        .inner
                        .clicked()
                    {
                        action = Some(("desktop.listener", json!({"enabled":true,"port":port})));
                    }
                }
            });
            caption(
                ui,
                tr(
                    "The server listens only on this computer’s loopback address. To connect from another device, set up SSH forwarding on the same port. This setting persists when you reopen the app.",
                    "이 컴퓨터의 루프백 주소에서만 연결을 받습니다. 다른 기기에서는 같은 포트로 SSH 포워딩을 설정해야 합니다. 앱을 다시 열면 설정이 유지됩니다.",
                ),
            );
            if active {
                if !self.form
                    && self.code.is_none()
                    && ui
                        .add_enabled_ui(!remote_blocked, |ui| {
                            button(
                                ui,
                                Icon::Plus,
                                tr("Pair a device or app", "새 기기 또는 앱 연결"),
                                false,
                            )
                        })
                        .inner
                        .clicked()
                {
                    self.form = true;
                    self.label.clear();
                    self.confirm.clear();
                    self.custom = vec!["orchestration:read".into()];
                }
                if self.confirm.armed == Some(Target::Listener) {
                    caption(
                        ui,
                        tr(
                            "Stopping the server closes active remote connections without revoking existing permissions.",
                            "열려 있는 원격 연결이 종료되며 발급된 권한은 유지됩니다.",
                        ),
                    );
                }
            }
        });
        if active && self.form && !remote_blocked {
            return self.pairing(ui, policy);
        }
        if active && self.code.is_some() {
            return self.issued(ui).or(action);
        }
        action
    }

    fn devices(&mut self, ui: &mut Ui, policy: Policy<'_>) -> Option<Action> {
        let mut action = None;
        let state = &self.snapshot["payload"];
        let links = rows(state, "pairingLinks");
        if !links.is_empty() {
            heading(ui, tr("Pending connections", "연결 대기 중"));
            for row in links {
                let id = s(row, "id");
                ui.push_id(id, |ui| {
                    card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(
                                row["label"]
                                    .as_str()
                                    .unwrap_or(tr("One-time code", "일회용 코드")),
                            );
                            caption(
                                ui,
                                &message!("Expires {}", "{} 만료", date(&row["expiresAt"])),
                            );
                            if let Some(code) =
                                row["connectDeviceRequest"]["verificationCode"].as_str()
                            {
                                ui.monospace(code);
                                if ui
                                    .add_enabled(
                                        policy.denial("remote").is_none(),
                                        egui::Button::new(tr(
                                            "Codes match · Approve",
                                            "코드 일치 · 승인",
                                        )),
                                    )
                                    .clicked()
                                {
                                    action = Some((
                                        "desktop.access.connect-devices/approve",
                                        json!({"pairingLinkId":id}),
                                    ));
                                }
                            }
                            if ui.button(tr("Revoke", "폐기")).clicked() {
                                action =
                                    Some(("desktop.access.pairing-links/revoke", json!({"id":id})));
                            }
                        });
                        caption(ui, &scope_names(row));
                    })
                });
            }
        }
        let devices = rows(state, "connectDevices");
        if !devices.is_empty() {
            heading(ui, tr("Approved devices", "승인한 기기"));
            for (index, row) in devices.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(s(&row["client"], "label"));
                    ui.monospace(s(row, "verificationCode"));
                    caption(ui, &date(&row["approvedAt"]));
                    let key = s(row, "proofKeyThumbprint");
                    if self.confirm.button(
                        ui,
                        Target::Device(index),
                        tr("Revoke approval", "승인 취소"),
                        tr("Confirm revocation", "승인 취소 확인"),
                    ) && !key.trim().is_empty()
                    {
                        action = Some((
                            "desktop.access.connect-devices/revoke",
                            json!({"proofKeyThumbprint":key}),
                        ));
                    }
                });
            }
        }
        let sessions = rows(state, "clientSessions");
        ui.horizontal_wrapped(|ui| {
            heading(
                ui,
                &message!(
                    "Authorized clients ({})",
                    "로그인한 기기와 앱 {}",
                    sessions.len()
                ),
            );
            if sessions.len() > 1
                && self.confirm.button(
                    ui,
                    Target::AllSessions,
                    tr("Sign out all", "모두 로그아웃"),
                    tr("Confirm sign out of all sessions", "모든 세션 종료 확인"),
                )
            {
                action = Some(("desktop.access.clients/revoke-others", json!({})));
            }
        });
        if sessions.is_empty() {
            caption(
                ui,
                tr("No devices connected yet.", "아직 연결된 기기가 없습니다."),
            );
        }
        for (index, row) in sessions.iter().enumerate() {
            let client = &row["client"];
            let id = s(row, "sessionId");
            ui.push_id(id, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let label = client["label"]
                            .as_str()
                            .or(client["browser"].as_str())
                            .or(client["os"].as_str())
                            .unwrap_or(tr("Unnamed device", "이름 없는 기기"));
                        ui.strong(label);
                        if row["connected"] == true {
                            chip(ui, tr("Connected", "연결됨"), success());
                        } else {
                            chip(ui, tr("Offline", "오프라인"), muted());
                        }
                        if row["current"] == true {
                            chip(ui, tr("This device", "현재 기기"), accent());
                        } else if self.confirm.button(
                            ui,
                            Target::Session(index),
                            tr("Disconnect", "연결 해제"),
                            tr("Confirm disconnect", "연결 해제 확인"),
                        ) && !id.trim().is_empty()
                        {
                            action =
                                Some(("desktop.access.clients/revoke", json!({"sessionId":id})));
                        }
                    });
                    caption(
                        ui,
                        &message!(
                            "Last connected {}   ·   Expires {}",
                            "최근 접속 {}   ·   {} 만료",
                            date(
                                row.get("lastConnectedAt")
                                    .filter(|v| v.is_string())
                                    .unwrap_or(&row["issuedAt"])
                            ),
                            date(&row["expiresAt"])
                        ),
                    );
                    let scopes = scope_names(row);
                    egui::CollapsingHeader::new(tr(
                        "Permissions and device details",
                        "권한과 기기 정보",
                    ))
                    .id_salt("권한과 기기 정보")
                    .show(ui, |ui| {
                        ui.label(scopes);
                        caption(ui, s(client, "userAgent"));
                        caption(ui, s(row, "method"));
                    });
                })
            });
        }
        action
    }
}

impl App {
    pub(super) fn refresh_access(&mut self) {
        self.settings.access.confirm.clear();
        self.jobs.access_changed();
        self.load(Job::Connections, "desktop.access.list", json!({}));
    }
    pub(crate) fn receive_access(&mut self, job: Job, result: Result<Value, String>) {
        let view = &mut self.settings.access;
        // Also clear on errors and on identical or A-B-A responses received
        // before the next paint. No old press can authorize a new list.
        view.confirm.clear();
        let data = match result {
            Ok(v) => v,
            Err(e) => {
                view.message = e;
                return;
            }
        };
        if job == Job::Connections {
            if let Some(code) = &view.code
                && !code.level
                && !rows(&data["payload"], "pairingLinks")
                    .iter()
                    .any(|v| v["id"] == code.id)
            {
                view.code = None;
            }
            view.snapshot = data;
            view.check = Some(Instant::now() + Duration::from_secs(15));
            return;
        }
        view.message.clear();
        if let Some(code) = data["credential"].as_str()
            && self.settings.visible
            && self.settings.tab == 10
            && let Ok(expires) = chrono::DateTime::parse_from_rfc3339(s(&data, "expiresAt"))
        {
            view.form = false;
            view.code = Some(Code {
                value: code.into(),
                id: s(&data, "id").into(),
                expires: expires.to_utc(),
                level: data["access"].is_string(),
                qr: false,
            });
        }
        self.refresh_access();
    }
    pub(super) fn connections_screen(&mut self, ui: &mut Ui) {
        if self.peer_switch(ui) {
            return;
        }
        let busy = self.jobs.busy(Job::Access);
        if !busy
            && !self.jobs.busy(Job::Connections)
            && (self.jobs.access_changed()
                || self
                    .settings
                    .access
                    .check
                    .is_some_and(|t| Instant::now() >= t))
        {
            self.refresh_access();
        }
        ui.ctx().request_repaint_after(Duration::from_secs(15));
        ui.horizontal_wrapped(|ui| {
            heading(ui, tr("Sharing & access", "기기 연결"));
            if self.jobs.busy(Job::Connections) || busy {
                ui.spinner();
            } else if button(ui, Icon::Refresh, tr("Refresh", "새로고침"), false).clicked() {
                self.refresh_access();
            }
        });
        let view = &mut self.settings.access;
        if !view.message.is_empty() {
            ui.colored_label(error_color(), &view.message);
        }
        if view.snapshot.is_null() {
            return;
        }
        let clock = self.jobs.provider_clock();
        let policy = Policy::from_config(&self.config);
        let environment = s(&self.config["environment"], "environmentId");
        // The desktop snapshot revision and access watch use the same counter.
        let current = !busy
            && !self.jobs.busy(Job::Connections)
            && !self.jobs.busy(Job::Config)
            && view.snapshot["revision"].as_u64() == Some(clock.1)
            && !environment.trim().is_empty();
        view.confirm.observe(
            ui,
            current.then(|| {
                egui::Id::new((
                    self.generation,
                    environment,
                    clock,
                    policy.denial("remote").is_some(),
                    policy.denial("local-browser").is_some(),
                    policy.denial("connect").is_some(),
                ))
            }),
        );
        let mut request = ui
            .add_enabled_ui(!busy, |ui| {
                let listener = view.listener(ui, policy);
                let devices = view.devices(ui, policy);
                listener.or(devices)
            })
            .inner;
        let mut enabled = self.config["settings"]["enablePreviewTunnel"] != false;
        let changed = managed_checkbox(
            ui,
            &self.config,
            "enablePreviewTunnel",
            &mut enabled,
            tr(
                "Allow remote devices to preview local servers",
                "원격 기기에서 로컬 서버 미리보기 허용",
            ),
        );
        if Policy::from_config(&self.config)
            .denial("previewTunnel")
            .is_none()
        {
            caption(
                ui,
                tr(
                    "Only devices with terminal access can connect to local ports on this computer. Turning this off closes active connections.",
                    "터미널 사용 권한이 있는 기기만 이 컴퓨터의 로컬 포트에 접속할 수 있습니다. 끄면 열린 연결도 종료됩니다.",
                ),
            );
        }
        if self.jobs.provider_clock() != clock {
            view.confirm.clear();
            request = request.filter(|(op, input)| match *op {
                "desktop.listener" => input["enabled"] != false,
                "desktop.access.clients/revoke"
                | "desktop.access.clients/revoke-others"
                | "desktop.access.connect-devices/revoke" => false,
                _ => true,
            });
        }
        if let Some((op, input)) = request {
            view.message.clear();
            self.load(Job::Access, op, input);
        }
        if changed {
            self.load(
                Job::Settings,
                "server.updateSettings",
                json!({"patch":{"enablePreviewTunnel":enabled}}),
            );
        }
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn test_access(&mut self, form: bool) {
        if !form {
            self.open_settings(10);
        }
        if form {
            self.settings.access.snapshot["origin"] = json!("http://127.0.0.1:8123");
            self.settings.access.form = true;
            self.settings.access.permissions = 2;
            self.settings.access.custom = vec!["orchestration:read".into()];
        }
    }
}
