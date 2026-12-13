use super::*;
use tokio::sync::watch;
mod controls;
mod options;
mod power;
mod view;
use options::Editor;
use power::{Power, Request};
use view::View;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Operation {
    State,
    Inspect,
    List,
    Setup,
    Save,
    Verify,
    Open,
    Close,
    Detail,
    Action,
    Tool,
}
use Operation::*;
#[derive(Default)]
pub(crate) struct PanelState {
    changes: Option<watch::Receiver<u64>>,
    data: Value,
    target: String,
    thread: String,
    live: Option<View>,
    chooser: bool,
    controls: bool,
    actions: controls::Actions,
    detail: Value,
    editor: Option<Editor>,
    confirm: Option<Request>,
    gesture: power::Gesture,
    error: String,
    host_filter: String,
    query: String,
    tool: &'static str,
}
fn key(v: &Value) -> String {
    format!("{}#{}", s(v, "hostId"), s(v, "deviceId"))
}
fn hosts(data: &Value) -> impl Iterator<Item = &Value> {
    ["hosts", "easHosts", "simlockHosts"]
        .into_iter()
        .flat_map(|k| rows(data, k))
}
fn status(row: &Value) -> (&'static str, egui::Color32) {
    match s(row, "status") {
        "ready" => ("연결됨", success()),
        "failed" => ("연결 실패", error_color()),
        "starting" => ("확인 중", accent()),
        "installing" => ("설치 중", accent()),
        "disabled" => ("꺼짐", muted()),
        _ => ("대기", muted()),
    }
}
fn platform(row: &Value) -> &str {
    if row["platform"] == "ios" {
        "iOS"
    } else {
        "Android"
    }
}
fn host_name(row: &Value) -> &str {
    if row["kind"] == "local" {
        "이 컴퓨터"
    } else {
        s(row, "label")
    }
}
fn device(data: &Value, session: &Value) -> Value {
    rows(data,"devices").iter().find(|d|d["hostId"]==session["hostId"]&&d["id"]==session["deviceId"]).cloned()
        .unwrap_or_else(||json!({"name":session["deviceId"],"id":session["deviceId"],"platform":session["platform"],"hostId":session["hostId"]}))
}
impl PanelState {
    fn choose(&mut self, id: String) {
        if self.target != id {
            self.live = None;
            self.actions = Default::default();
            self.detail = Value::Null;
        }
        self.target = id;
        self.chooser = false;
        self.controls = false;
        self.retire_power();
    }
    fn visit(&mut self, thread: &str) {
        if self.thread != thread {
            self.thread = thread.into();
            self.choose(String::new());
            self.error.clear();
        }
    }
    fn update(&mut self, v: Value) {
        if v["revision"].as_u64() >= self.data["revision"].as_u64() {
            // Even equal-revision responses may have replaced a row.
            self.retire_power();
            self.data = v;
        }
    }
    fn error(&mut self, ui: &mut Ui) {
        if !self.error.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if button(ui, Icon::Close, "", false).clicked() {
                    self.error.clear();
                }
                ui.colored_label(error_color(), &self.error);
            });
        }
    }
}
impl App {
    fn device_job(&mut self, op: Operation, method: &'static str, input: Value) {
        self.tools.device.error.clear();
        self.load(Job::Device(op), method, input);
    }
    fn device_busy(&self) -> bool {
        [
            Setup, List, Save, Open, Close, Tool, Verify, Inspect, Action,
        ]
        .iter()
        .any(|op| self.jobs.busy(Job::Device(*op)))
    }
    pub(crate) fn load_devices(&mut self) {
        self.tools.device.visit(&self.thread);
        if self.config["settings"]["enableDeviceSupport"] == true {
            self.device_job(List, "device.list", json!({}));
        } else {
            self.inspect_devices();
        }
    }
    pub(crate) fn inspect_devices(&mut self) {
        self.device_job(Inspect, "device.list", json!({"inspectOnly":true}));
    }
    pub(crate) fn device_tick(&mut self, ctx: &Context) {
        let open = self.tools.panel == Panel::Device;
        let settings = self.settings.visible && self.settings.tab == 11;
        let page = &mut self.tools.device;
        page.visit(&self.thread);
        if !open
            || self.settings.visible
            || page.controls
            || page.chooser
            || page.confirm.is_some()
            || page.data["hostStatus"] == "disabled"
        {
            page.live = None;
        }
        if !open || self.settings.visible {
            page.retire_power();
        }
        if !settings {
            page.editor = None;
        }
        if !open && !settings {
            return;
        }
        let changes = page
            .changes
            .get_or_insert_with(|| self.jobs.workspace.device_changes());
        if changes.has_changed().unwrap_or(false) && !self.jobs.busy(Job::Device(State)) {
            changes.borrow_and_update();
            self.load(Job::Device(State), "desktop.device.state", json!({}));
        }
        ctx.request_repaint_after(Duration::from_millis(400));
    }
    pub(crate) fn device_reply(&mut self, op: Operation, result: Result<Value, String>) {
        let page = &mut self.tools.device;
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                if matches!(op, State | List | Inspect | Setup | Tool) {
                    page.retire_power();
                }
                page.error = e;
                page.tool = "";
                return;
            }
        };
        match op {
            State | Inspect | List | Tool => {
                page.update(value);
                page.tool = "";
            }
            Setup | Save => {
                if op == Setup {
                    page.update(value);
                } else {
                    page.editor = None;
                }
                self.load(Job::Config, "server.getConfig", json!({}));
                self.device_job(List, "device.list", json!({}));
            }
            Verify => {
                if let Some(editor) = page.editor.as_mut() {
                    editor.receive(value);
                }
            }
            Open => {
                page.choose(key(&value));
                self.load(Job::Device(State), "desktop.device.state", json!({}));
            }
            Close => {
                page.choose(String::new());
                self.load(Job::Device(State), "desktop.device.state", json!({}));
            }
            Detail | Action => {
                if key(&value) == page.target {
                    page.detail = value;
                }
            }
        }
    }
    pub(crate) fn device_panel(&mut self, ui: &mut Ui) {
        use crate::locale::tr;
        let busy = self.device_busy();
        ui.horizontal(|ui|{
            if button(ui,Icon::Settings,tr("Device settings", "기기 설정"),false).clicked(){self.open_settings(11);}
            if busy{ui.spinner();}
            if self.config["settings"]["projectSettingsOverrides"][&self.project]["enableAgentDeviceAccess"].as_bool().unwrap_or(self.tools.device.data["agentAccessEnabled"]==true)&&self.tools.device.data["hostStatus"]!="disabled"{chip(ui,tr("Agent access enabled", "에이전트 허용"),accent());}
        });
        self.tools.device.error(ui);
        let data = &self.tools.device.data;
        if data["hostStatus"] == "disabled"
            || data.is_null() && self.config["settings"]["enableDeviceSupport"] != true
        {
            self.tools.device.retire_power();
            ui.add_space(22.);
            ui.label(
                RichText::new(tr("Test on a device", "기기에서 테스트하기"))
                    .strong()
                    .size(17.),
            );
            ui.add_space(6.);
            ui.label(tr("Open an iOS simulator, an Android emulator or a connected phone in this thread.", "iOS 시뮬레이터와 Android 에뮬레이터, 연결한 휴대전화를 이 대화에서 열 수 있습니다."));
            ui.add_space(10.);
            caption(
                ui,
                tr(
                    "Checks this computer for Xcode and the Android SDK. You can manage agent access to devices separately in Settings.",
                    "이 컴퓨터에서 Xcode와 Android SDK를 확인합니다. 에이전트의 기기 접근은 설정에서 별도로 관리할 수 있습니다.",
                ),
            );
            ui.add_space(10.);
            if !busy
                && primary(
                    ui,
                    Icon::Device,
                    tr("Enable device support", "기기 기능 켜기"),
                )
                .clicked()
            {
                self.device_job(
                    Setup,
                    "device.configure",
                    json!({"enabled":true,"onboardingCompleted":true}),
                );
            }
            return;
        }
        if self.thread.is_empty() {
            self.tools.device.retire_power();
            ui.label(tr(
                "Select a thread to connect a device.",
                "기기를 연결할 대화를 선택하세요.",
            ));
            if primary(ui, Icon::Plus, tr("New thread", "새 대화")).clicked() {
                self.create(self.project.clone());
            }
            return;
        }
        let sessions = rows(data, "sessions")
            .iter()
            .filter(|v| v["threadId"] == self.thread)
            .cloned()
            .collect::<Vec<_>>();
        if !self.jobs.busy(Job::Device(State)) {
            self.tools.device.sync_tab(&sessions);
        }
        let owner = self.power_scope(ui);
        let page = &mut self.tools.device;
        page.observe_power(owner, ui.ctx().cumulative_pass_nr());
        if !sessions.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for session in &sessions {
                    let id = key(session);
                    let d = device(&page.data, session);
                    if ui
                        .selectable_label(!page.chooser && id == page.target, s(&d, "name"))
                        .clicked()
                    {
                        page.choose(id);
                    }
                }
                if button(ui, Icon::Plus, tr("Add", "추가"), page.chooser).clicked() {
                    page.chooser = true;
                    page.retire_power();
                }
            });
            ui.separator();
        }
        if let Some(request) = &page.confirm {
            let Some((host, row)) = request.current(page) else {
                page.retire_power();
                return;
            };
            let closing = request.action == Power::PowerOff;
            ui.add_space(10.);
            ui.strong(if closing {
                tr("Power off device?", "기기를 종료할까요?")
            } else {
                tr("Start remote device?", "원격 기기를 시작할까요?")
            });
            if closing {
                ui.label(tr(
                    "This stops apps on the device and makes it unavailable in other threads.",
                    "기기의 앱 실행이 중단되며 다른 대화에서도 이 기기를 사용할 수 없게 됩니다.",
                ));
            } else {
                ui.label(format!(
                    "{} · {}",
                    options::host_title(host),
                    s(row, "name")
                ));
                if host["kind"] == "eas" {
                    ui.label(tr("Expo may charge your account for the time this device runs. Closing it in the last thread requests a shutdown.", "Expo 계정에 실행 시간만큼 요금이 청구될 수 있습니다. 마지막 대화에서 연결을 닫으면 종료를 요청합니다."));
                } else {
                    ui.label(tr("This leases the device from Simlock. Make sure no other task is using it.", "Simlock에서 이 기기를 임대합니다. 다른 작업에서 사용하지 않는 기기인지 확인하세요."));
                }
            }
            ui.add_space(10.);
            let (cancel, confirm) = ui
                .push_id(("device-power", page.gesture.first), |ui| {
                    ui.horizontal(|ui| {
                        let cancel = ui.button(tr("Cancel", "취소")).clicked();
                        let confirm = primary(
                            ui,
                            Icon::Check,
                            if closing {
                                tr("Power off", "종료")
                            } else {
                                tr("Start", "시작")
                            },
                        );
                        (cancel, confirm)
                    })
                    .inner
                })
                .inner;
            if cancel {
                page.retire_power();
            } else if page.gesture.clicked(confirm) {
                let request = page.confirm.take();
                page.retire_power();
                if owner.is_some()
                    && self.power_scope(ui) == owner
                    && let Some((_, row)) =
                        request.as_ref().and_then(|v| v.current(&self.tools.device))
                {
                    let row = row.clone();
                    if closing {
                        self.device_job(Close, "device.shutdown", row);
                    } else {
                        self.open_device(&row);
                    }
                }
            }
            return;
        }
        let Some(session) = sessions
            .iter()
            .find(|v| key(v) == page.target && !page.chooser)
        else {
            self.device_picker(ui);
            return;
        };
        let session = session.clone();
        let d = device(&page.data, &session);
        let host = hosts(&page.data)
            .find(|h| h["id"] == d["hostId"])
            .cloned()
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            if button(
                ui,
                Icon::Settings,
                tr("Controls", "제어"),
                self.tools.device.controls,
            )
            .clicked()
            {
                let active = !self.tools.device.controls;
                self.tools.device.controls = active;
                if active {
                    self.device_job(Detail, "device.detail", session.clone());
                }
            }
            if !busy
                && ui
                    .button(tr("Close", "닫기"))
                    .on_hover_text(tr("Close device in this thread", "이 대화에서 기기 닫기"))
                    .clicked()
            {
                self.device_job(Close, "device.close", session.clone());
            }
            let page = &mut self.tools.device;
            if d["physical"] != true && !busy {
                let request = Request::new(Power::PowerOff, &d);
                let response = ui
                    .push_id(("device-off", page.gesture.first), |ui| {
                        ui.add_enabled(
                            owner.is_some() && request.current(page).is_some(),
                            egui::Button::new(tr("Power off", "종료")),
                        )
                    })
                    .inner;
                if page.gesture.clicked(response) {
                    page.confirm = Some(request);
                }
            }
        });
        let page = &mut self.tools.device;
        if page.controls {
            let mut command = None;
            egui::ScrollArea::vertical()
                .id_salt("device-control")
                .show(ui, |ui| {
                    command = page.actions.show(ui, &d, &host, &page.detail, busy);
                });
            if let Some(mut cmd) = command {
                cmd["hostId"] = session["hostId"].clone();
                cmd["deviceId"] = session["deviceId"].clone();
                self.device_job(Action, "device.action", cmd);
            }
        } else if !self.settings.visible {
            let live = page
                .live
                .get_or_insert_with(|| View::new(session.clone(), &self.jobs, ui.ctx()));
            if live.session != session {
                page.live = None;
                ui.ctx().request_repaint();
                return;
            }
            live.paint(ui);
        }
    }
    fn open_device(&mut self, d: &Value) {
        self.device_job(Open,"device.open",json!({"threadId":self.thread,"hostId":d["hostId"],"deviceId":d["id"],"platform":d["platform"]}));
    }
    fn device_picker(&mut self, ui: &mut Ui) {
        use crate::locale::tr;
        let busy = self.device_busy();
        let page = &mut self.tools.device;
        ui.add_space(5.);
        ui.add(
            egui::TextEdit::singleline(&mut page.query)
                .hint_text(tr("Search by device name or OS", "기기 이름 또는 OS 검색"))
                .desired_width(f32::INFINITY),
        );
        if hosts(&page.data).count() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut page.host_filter, String::new(), tr("All", "전체"));
                for host in hosts(&page.data) {
                    ui.selectable_value(
                        &mut page.host_filter,
                        s(host, "id").into(),
                        options::host_title(host),
                    );
                }
            });
        }
        let mut request = None;
        let mut refresh = None;
        egui::ScrollArea::vertical()
            .id_salt("device-choices")
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for h in hosts(&page.data) {
                    let id = s(h, "id");
                    if !page.host_filter.is_empty() && page.host_filter != id {
                        continue;
                    }
                    let info = &page.data["hostStatuses"][id];
                    ui.add_space(10.);
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(options::host_title(h));
                        options::status_chip(ui, info);
                        if !busy
                            && button(ui, Icon::Refresh, "", false)
                                .on_hover_text(tr(
                                    "Recheck this host only",
                                    "이 호스트만 다시 확인",
                                ))
                                .clicked()
                        {
                            refresh = Some(id.to_string());
                        }
                    });
                    if let Some(detail) = info["detail"].as_str() {
                        caption(ui, detail);
                    }
                    let mut count = 0;
                    for d in rows(&page.data, "devices")
                        .iter()
                        .filter(|d| d["hostId"] == id)
                    {
                        // Preserve the existing filter text across language changes.
                        let state = if d["physical"] == true {
                            ("Physical", "실물 기기")
                        } else if d["booted"] == true {
                            ("Running", "실행 중")
                        } else {
                            ("Ready to start", "시작 가능")
                        };
                        let describe = |label: &str| {
                            format!("{} · {} {}", label, platform(d), s(d, "version"))
                        };
                        let detail = describe(state.1);
                        if !format!("{} {detail}", s(d, "name"))
                            .to_lowercase()
                            .contains(&page.query.trim().to_lowercase())
                        {
                            continue;
                        }
                        count += 1;
                        let confirm =
                            d["booted"] != true && matches!(s(h, "kind"), "eas" | "simlock");
                        let phase = confirm.then_some(page.gesture.first);
                        ui.push_id((id, s(d, "id"), phase), |ui| {
                            Frame::new()
                                .inner_margin(Margin::symmetric(9, 9))
                                .fill(side())
                                .corner_radius(8)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        icon(
                                            ui,
                                            ui.cursor().min + vec2(10., 16.),
                                            Icon::Device,
                                            if d["booted"] == true {
                                                success()
                                            } else {
                                                muted()
                                            },
                                        );
                                        ui.add_space(25.);
                                        ui.vertical(|ui| {
                                            ui.set_width((ui.available_width() - 58.).max(85.));
                                            ui.label(RichText::new(s(d, "name")).strong());
                                            caption(ui, &describe(tr(state.0, state.1)));
                                        });
                                        let response = ui.add_enabled(
                                            !busy && (!confirm || page.gesture.ready()),
                                            egui::Button::new(if d["booted"] == true {
                                                tr("Open", "열기")
                                            } else {
                                                tr("Start", "시작")
                                            }),
                                        );
                                        let selected = if confirm {
                                            page.gesture.clicked(response)
                                        } else {
                                            response.clicked()
                                        };
                                        if selected {
                                            request = Some((d.clone(), confirm));
                                        }
                                    });
                                });
                        });
                        ui.add_space(3.);
                    }
                    if count == 0 && !busy && info["status"] != "failed" {
                        caption(
                            ui,
                            tr("No matching devices.", "조건에 맞는 기기가 없습니다."),
                        );
                    }
                }
            });
        if let Some(id) = refresh {
            self.device_job(List, "device.list", json!({"retryHostId":id}));
        } else if let Some((d, confirm)) = request {
            if confirm {
                let request = Request::new(Power::Start, &d);
                if request.current(page).is_some() {
                    page.confirm = Some(request);
                }
            } else {
                self.open_device(&d);
            }
        }
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub(crate) fn smoke_device(&mut self, stage: usize) {
        match stage {
            54 => {
                self.settings.visible = false;
                self.commands.maximized = false;
                self.tools.panel = Panel::Device;
                self.device_job(
                    Setup,
                    "device.configure",
                    json!({"enabled":true,"onboardingCompleted":true}),
                );
            }
            55 => self.open_device(&json!({"hostId":"local","platform":"ios","id":"SIM-11"})),
            56 => {
                self.tools.device.controls = true;
                self.device_job(
                    Detail,
                    "device.detail",
                    json!({"hostId":"local","deviceId":"SIM-11"}),
                );
            }
            57 => self.open_settings(11),
            58 => self.tools.device.editor = Some(Editor::new(None, "eas")),
            59 => {
                self.settings.visible = false;
                self.tools.device.controls = false;
            }
            _ => {}
        }
    }
    pub(crate) fn device_test_ready(&self, stage: usize) -> bool {
        let state = &self.tools.device;
        if self.device_busy() || self.jobs.busy(Job::Device(State)) {
            return false;
        }
        match stage {
            54 => rows(&state.data, "devices")
                .iter()
                .any(|v| v["id"] == "SIM-11"),
            55 | 59 => state.live.as_ref().is_some_and(View::ready),
            56 => !state.detail.is_null(),
            57 => self.settings.visible,
            58 => state.editor.is_some(),
            _ => false,
        }
    }
    pub(crate) fn device_test_message(&self) -> &str {
        &self.tools.device.error
    }
}
