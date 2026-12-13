use super::*;
use crate::locale::{message, tr};
pub(crate) mod surface;
use surface::Surface;

const ZOOM: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3., 4., 5.,
];
#[derive(Default)]
pub(crate) struct PanelState {
    tabs: Value,
    current: String,
    profiles: Value,
    profile: String,
    servers: Value,
    address: String,
    address_focus: bool,
    editing: bool,
    reload: bool,
    viewer: Option<Surface>,
    take: bool,
    pub focused: bool,
    find: bool,
    query: String,
    find_focus: bool,
    profile_name: String,
    confirm_clear: bool,
    custom: [u32; 2],
    manage: bool,
}

impl PanelState {
    fn switch(&mut self, row: &Value) {
        let id = s(row, "tabId");
        if self.current != id {
            self.current = id.to_owned();
            self.viewer = None;
            self.take = false;
            self.editing = false;
            self.find = false;
            self.address = s(&row["navStatus"], "url").to_owned();
        }
        if !self.editing {
            self.address = s(&row["navStatus"], "url").to_owned();
        }
    }
    fn selected(&self) -> Value {
        rows(&self.tabs, "sessions")
            .iter()
            .find(|row| row["tabId"] == self.current)
            .cloned()
            .unwrap_or_default()
    }
    fn send(&self, event: Value) {
        if let Some(surface) = &self.viewer {
            surface.event(event);
        }
    }
    fn adjust(&self, mut v: Value) {
        v["type"] = json!("adjust");
        self.send(v);
    }
    fn zoom(&self, change: i8) {
        let current = self.selected()["zoomFactor"].as_f64().unwrap_or(1.);
        let next = if change == 0 {
            1.
        } else {
            let pos = ZOOM.iter().position(|v| *v == current).unwrap_or(7);
            ZOOM[pos
                .saturating_add_signed(change as isize)
                .min(ZOOM.len() - 1)]
        };
        self.adjust(json!({"zoomFactor":next}));
    }
    fn show_address(&mut self) {
        self.address_focus = true;
        self.editing = true;
    }
    fn accept(&mut self, rows: Value) {
        if rows["revision"].as_u64() < self.tabs["revision"].as_u64()
            && rows["serverEpoch"] == self.tabs["serverEpoch"]
        {
            return;
        }
        self.tabs = rows;
        let current = self.selected();
        let next = if current.is_object() {
            current
        } else {
            crate::app::rows(&self.tabs, "sessions")
                .last()
                .cloned()
                .unwrap_or_default()
        };
        self.switch(&next);
    }
    fn view(&mut self, ctx: &Context, jobs: &crate::jobs::Jobs, thread: &str) {
        if self.current.is_empty() {
            return;
        }
        if self.viewer.is_none() {
            let _enter = jobs.runtime.enter();
            if let Ok(view) = jobs.workspace.browser_view(thread, &self.current) {
                self.viewer = Some(Surface::new(view, &jobs.runtime, ctx));
            }
        }
        if let Some(view) = &mut self.viewer {
            view.tick(ctx);
            if !view.active() {
                self.take |= view.mine();
                self.viewer = None;
                self.reload = true;
                return;
            }
            if self.take && view.control.is_object() {
                if view.control["controller"] == "unclaimed" {
                    view.event(json!({"type":"takeControl"}));
                }
                self.take = false;
            }
        }
    }
}

impl App {
    pub(super) fn load_browser(&mut self) {
        self.load(
            Job::BrowserList,
            "preview.list",
            json!({"threadId":self.thread}),
        );
        self.load(Job::BrowserProfiles, "desktop.browser.profiles", json!({}));
        self.load(Job::BrowserServers, "desktop.browser.servers", json!({}));
    }
    pub(crate) fn browser_tick(&mut self) {
        let mut refresh = false;
        loop {
            match self.jobs.browser.try_recv() {
                Ok(event) if event["threadId"] == self.thread => {
                    if matches!(s(&event, "type"), "opened" | "resized")
                        && (event["snapshot"]["reveal"] == true
                            || event["snapshot"]["revealRequest"]["force"] == true)
                        && event["snapshot"]["runtime"] == "server"
                    {
                        self.tools.panel = Panel::Browser;
                        self.tools.browser.switch(&event["snapshot"]);
                        if event["snapshot"]["openerTabId"].is_string() {
                            self.tools.browser.take = true;
                        }
                        if self.tools.browser.profiles.is_null() {
                            self.load_browser();
                        }
                    }
                    refresh = true;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => refresh = true,
                Err(_) => break,
            }
        }
        if self.tools.panel != Panel::Browser || self.forge.open() {
            self.tools.browser.viewer = None;
            self.tools.browser.focused = false;
            return;
        }
        self.tools.browser.reload |= refresh;
        if self.tools.browser.reload && !self.jobs.busy(Job::BrowserList) {
            self.tools.browser.reload = false;
            self.load(
                Job::BrowserList,
                "preview.list",
                json!({"threadId":self.thread}),
            );
        }
    }
    pub(super) fn browser_response(&mut self, job: Job, data: Value) {
        let p = &mut self.tools.browser;
        match job {
            Job::BrowserList => p.accept(data),
            Job::BrowserServers => p.servers = data,
            Job::BrowserProfiles => {
                if !rows(&data, "profiles").iter().any(|v| v["id"] == p.profile) {
                    p.profile = s(&data, "defaultProfileId").into();
                }
                p.profiles = data;
            }
            Job::BrowserStore => {
                self.load(Job::BrowserProfiles, "desktop.browser.profiles", json!({}))
            }
            Job::BrowserOpen => {
                p.switch(&data);
                p.take = true;
                if data["navStatus"]["_tag"] == "Idle" {
                    p.show_address();
                }
                self.load(
                    Job::BrowserList,
                    "preview.list",
                    json!({"threadId":self.thread}),
                );
            }
            Job::BrowserClose => p.reload = true,
            _ => {}
        }
    }
    pub(crate) fn browser_command(&mut self, cmd: &str) {
        if self.tools.panel != Panel::Browser {
            self.toggle_panel(Panel::Browser);
        }
        let p = &mut self.tools.browser;
        match cmd {
            "preview.focusUrl" => p.show_address(),
            "preview.find" => {
                p.find = true;
                p.find_focus = true;
            }
            "preview.refresh" => p.send(json!({"type":"reload"})),
            "preview.resetZoom" => p.zoom(0),
            "preview.zoomIn" => p.zoom(1),
            "preview.zoomOut" => p.zoom(-1),
            _ => {}
        }
    }
    fn browser_open(&mut self, url: Option<String>) {
        let p = &self.tools.browser;
        let profile = if p.profile.is_empty() {
            "default"
        } else {
            &p.profile
        };
        self.load(
            Job::BrowserOpen,
            "preview.open",
            json!({"threadId":self.thread,"runtime":"server","url":url,"profileId":profile}),
        );
    }

    pub(super) fn browser_panel(&mut self, ui: &mut Ui) {
        if self.config["environment"]["capabilities"]["serverBrowser"] != true {
            ui.strong(tr("Browser not found", "브라우저를 찾을 수 없습니다"));
            caption(
                ui,
                tr(
                    "Install Chrome or Chromium, then reopen the app.",
                    "Chrome 또는 Chromium을 설치한 뒤 앱을 다시 열어 주세요.",
                ),
            );
            return;
        }
        let opening = self.jobs.busy(Job::BrowserOpen);
        let mut create = false;
        let mut open = None;
        let mut close = None;
        let mut save_profiles = None;
        let mut clear = None;
        let mut agent = None;
        let p = &mut self.tools.browser;
        p.view(ui.ctx(), &self.jobs, &self.thread);
        let mut choose = None;
        ui.horizontal(|ui| {
            if button(ui, Icon::Plus, "", false)
                .on_hover_text(tr("New tab", "새 탭"))
                .clicked()
            {
                create = true;
            }
            if button(ui, Icon::Settings, "", p.manage)
                .on_hover_text(tr("Profiles and access", "프로필과 접근 권한"))
                .clicked()
            {
                p.manage = !p.manage;
            }
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for tab in rows(&p.tabs, "sessions") {
                            let nav = &tab["navStatus"];
                            let title = if s(nav, "title").is_empty() {
                                if nav["_tag"] == "Loading" {
                                    tr("Loading…", "불러오는 중")
                                } else {
                                    tr("New tab", "새 탭")
                                }
                            } else {
                                s(nav, "title")
                            };
                            let name = if title.chars().count() > 16 {
                                format!("{}…", title.chars().take(15).collect::<String>())
                            } else {
                                title.to_owned()
                            };
                            if ui
                                .selectable_label(tab["tabId"] == p.current, name)
                                .on_hover_text(s(nav, "url"))
                                .clicked()
                            {
                                choose = Some(tab.clone());
                            }
                            if button(ui, Icon::Close, "", false)
                                .on_hover_text(tr("Close tab", "탭 닫기"))
                                .clicked()
                            {
                                close = Some(tab["tabId"].clone());
                            }
                        }
                    });
                });
        });
        if let Some(tab) = choose {
            p.switch(&tab);
            p.take = true;
        }
        let selected = p.selected();
        if p.manage {
            let mut enabled = self.config["settings"]["enableAgentBrowserAccess"] != false;
            if crate::settings::managed_checkbox(
                ui,
                &self.config,
                "enableAgentBrowserAccess",
                &mut enabled,
                tr(
                    "Allow agent browser access",
                    "에이전트의 브라우저 도구 허용",
                ),
            ) {
                agent = Some(enabled);
            }
            p.profile_tools(ui, &mut save_profiles, &mut clear);
        }
        let mine = p.viewer.as_ref().is_some_and(Surface::mine);
        let blank = p.current.is_empty();
        if !blank
            && !mine
            && let Some(v) = &p.viewer
        {
            ui.horizontal_wrapped(|ui| {
                let status = match s(&v.control, "controller") {
                    "agent" => tr("Agent has control", "에이전트 조작 중"),
                    "another-viewer" => tr("Another viewer has control", "다른 기기에서 조작 중"),
                    _ => tr("Watching", "보기 모드"),
                };
                chip(ui, status, muted());
                if ui.button(tr("Take control", "제어권 가져오기")).clicked() {
                    v.event(json!({"type":"takeControl"}));
                }
            });
        }
        let address = ui
            .horizontal(|ui| {
                if !blank {
                    ui.add_enabled_ui(mine, |ui| {
                        if ui
                            .add_enabled(selected["canGoBack"] == true, egui::Button::new("←"))
                            .clicked()
                        {
                            p.send(json!({"type":"history","delta":-1}));
                        }
                        if ui
                            .add_enabled(selected["canGoForward"] == true, egui::Button::new("→"))
                            .clicked()
                        {
                            p.send(json!({"type":"history","delta":1}));
                        }
                        if selected["navStatus"]["_tag"] == "Loading" {
                            if button(ui, Icon::Stop, "", false).clicked() {
                                p.send(json!({"type":"stopLoading"}));
                            }
                        } else if button(ui, Icon::Refresh, "", false)
                            .on_hover_text(tr("Refresh", "새로고침"))
                            .clicked()
                        {
                            p.send(json!({"type":"reload"}));
                        }
                    });
                }
                let field = ui.add_enabled(
                    blank || mine,
                    egui::TextEdit::singleline(&mut p.address)
                        .desired_width((ui.available_width() - 39.).max(50.))
                        .hint_text(tr("URL or localhost:5173", "주소 또는 localhost:5173")),
                );
                if p.address_focus && (mine || blank) {
                    field.request_focus();
                    p.address_focus = false;
                }
                if field.has_focus() {
                    p.editing = true;
                }
                let submit = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    || button(ui, Icon::Arrow, "", false)
                        .on_hover_text(tr("Go", "이동"))
                        .clicked();
                if submit && (mine || blank) && !p.address.trim().is_empty() {
                    p.editing = false;
                    if blank {
                        open = Some(p.address.trim().to_string());
                    } else {
                        p.send(json!({"type":"navigate","url":p.address.trim()}));
                    }
                }
                field.has_focus()
            })
            .inner;
        if mine {
            p.options(ui, &selected);
        }
        p.focused = address;
        if p.find && mine {
            p.find_text(ui);
        }
        if opening {
            ui.spinner();
        }
        if blank {
            p.home(ui, &mut open);
        } else if let Some(v) = &mut p.viewer {
            v.files(ui);
            v.dialog(ui);
            if !v.error.is_empty() {
                ui.colored_label(error_color(), &v.error);
            }
            if selected["navStatus"]["_tag"] == "LoadFailed" {
                ui.colored_label(error_color(), s(&selected["navStatus"], "description"));
            }
            v.zoom = selected["zoomFactor"].as_f64().unwrap_or(1.) as f32;
            v.show(
                ui,
                ui.available_size(),
                selected["viewport"]["_tag"] == "fill",
            );
            p.focused |= v.focused;
        } else {
            ui.spinner();
        }
        if !opening && (create || open.is_some()) {
            self.browser_open(open);
        }
        if let Some(tab) = close {
            self.load(
                Job::BrowserClose,
                "preview.close",
                json!({"threadId":self.thread,"tabId":tab}),
            );
        }
        if let Some(enabled) = agent {
            self.load(
                Job::Settings,
                "server.updateSettings",
                json!({"patch":{"enableAgentBrowserAccess":enabled}}),
            );
        }
        if let Some(data) = save_profiles {
            self.load(Job::BrowserStore, "preview.reportProfiles", data);
        }
        if let Some(key) = clear {
            self.load(
                Job::BrowserStore,
                "preview.clearProfile",
                json!({"profileId":key}),
            );
        }
    }
}

impl PanelState {
    fn home(&mut self, ui: &mut Ui, open: &mut Option<String>) {
        ui.add_space(16.);
        ui.strong(tr("Local servers", "로컬 개발 서버"));
        caption(
            ui,
            tr(
                "Open an app running in your terminal.",
                "터미널에서 실행한 앱을 바로 열 수 있습니다.",
            ),
        );
        if rows(&self.servers, "servers").is_empty() {
            ui.add_space(16.);
            ui.vertical_centered(|ui| {
                ui.weak(tr("No servers detected.", "감지된 서버가 없습니다."));
            });
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for server in rows(&self.servers, "servers") {
                let name = server["processName"]
                    .as_str()
                    .unwrap_or(tr("Dev server", "개발 서버"));
                let url = s(server, "url");
                if row(ui, Icon::Globe, &format!("{name}   {url}"), false).clicked() {
                    *open = Some(url.to_owned());
                }
            }
        });
    }
    fn profile_tools(&mut self, ui: &mut Ui, save: &mut Option<Value>, clear: &mut Option<String>) {
        let label = rows(&self.profiles, "profiles")
            .iter()
            .find(|p| p["id"] == self.profile)
            .map(|p| s(p, "name"))
            .unwrap_or(tr("Default", "기본"));
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("New tab profile", "새 탭 프로필"));
            egui::ComboBox::from_id_salt("browser-profile")
                .selected_text(label)
                .width(118.)
                .show_ui(ui, |ui| {
                    for entry in rows(&self.profiles, "profiles") {
                        let name = if entry["kind"] == "incognito" {
                            message!("{} · Incognito", "{} · 비공개", s(entry, "name"))
                        } else {
                            s(entry, "name").to_string()
                        };
                        if ui
                            .selectable_value(&mut self.profile, s(entry, "id").to_string(), name)
                            .clicked()
                        {
                            self.confirm_clear = false;
                        }
                    }
                });
            if self.confirm_clear {
                if ui
                    .button(tr("Confirm clearing data", "데이터 삭제 확인"))
                    .clicked()
                {
                    *clear = Some(self.profile.clone());
                    self.confirm_clear = false;
                }
                if ui.button(tr("Cancel", "취소")).clicked() {
                    self.confirm_clear = false;
                }
            } else if ui.button(tr("Clear data…", "초기화…")).clicked() {
                self.confirm_clear = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Recording", "녹화"));
            for fps in [30u64, 60] {
                if ui
                    .selectable_label(
                        self.profiles["recordingFrameRate"].as_u64().unwrap_or(30) == fps,
                        format!("{fps} fps"),
                    )
                    .clicked()
                {
                    self.profiles["recordingFrameRate"] = json!(fps);
                    *save = Some(self.profiles.clone());
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.profile_name)
                    .hint_text(tr("New profile name", "새 프로필 이름"))
                    .char_limit(48)
                    .desired_width(150.),
            );
            if ui
                .add_enabled(
                    !self.profile_name.trim().is_empty(),
                    egui::Button::new(tr("Add", "추가")),
                )
                .clicked()
            {
                let mut profiles = self.profiles.clone();
                let id = crate::app::id();
                if let Some(values) = profiles["profiles"].as_array_mut() {
                    values
                        .push(json!({"name":self.profile_name.trim(),"id":id,"kind":"persistent"}));
                    self.profile = id;
                    self.profile_name.clear();
                    *save = Some(profiles);
                }
            }
        });
    }
    fn options(&mut self, ui: &mut Ui, current: &Value) {
        let size = &current["viewport"];
        let label = if size["_tag"] == "fill" {
            tr("Auto", "자동").to_string()
        } else {
            format!("{} × {}", size["width"], size["height"])
        };
        ui.horizontal_wrapped(|ui|{
            ui.menu_button(label,|ui|{
                if ui.selectable_label(size["_tag"]=="fill",tr("Fit to panel", "패널에 맞춤")).clicked(){
                    self.send(json!({"type":"viewport","setting":{"_tag":"fill"}}));ui.close();
                }
                if size["_tag"]!="fill"&&ui.button(tr("Rotate viewport", "가로 · 세로 전환")).clicked(){
                    let mut setting=size.clone();
                    setting["width"]=size["height"].clone();setting["height"]=size["width"].clone();
                    self.send(json!({"type":"viewport","setting":setting}));ui.close();
                }
                egui::ScrollArea::vertical().max_height(238.).show(ui,|ui|{
                    for &(preset,title,w,h) in t3_server::BROWSER_PRESETS{
                        if ui.selectable_label(size["presetId"]==preset,format!("{title}  ·  {w} × {h}")).clicked(){
                            self.send(json!({"type":"viewport","setting":{"_tag":"preset","presetId":preset,"width":w,"height":h}}));ui.close();
                        }
                    }
                });
                ui.horizontal(|ui|{
                    if self.custom[0]==0{self.custom=[1280,800];}
                    ui.add(egui::DragValue::new(&mut self.custom[0]).range(240..=3840));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut self.custom[1]).range(240..=3840));
                    if ui.button(tr("Apply", "적용")).clicked(){
                        self.send(json!({"type":"viewport","setting":{"_tag":"freeform","width":self.custom[0],"height":self.custom[1]}}));ui.close();
                    }
                });
            });
            let zoom=current["zoomFactor"].as_f64().unwrap_or(1.);
            ui.menu_button(format!("{:.0}%",zoom*100.),|ui|{
                for factor in ZOOM{
                    if ui.selectable_label(zoom==factor,format!("{:.0}%",factor*100.)).clicked(){
                        self.adjust(json!({"zoomFactor":factor}));ui.close();
                    }
                }
            });
            let scheme=current["colorScheme"].as_str().unwrap_or("system");
            ui.menu_button(match scheme{"dark"=>tr("Dark", "어둡게"),"light"=>tr("Light", "밝게"),_=>tr("System", "시스템")},|ui|{
                for (name,id) in [(tr("System", "시스템"),"system"),(tr("Light", "밝게"),"light"),(tr("Dark", "어둡게"),"dark")]{
                    if ui.selectable_label(scheme==id,name).clicked(){self.adjust(json!({"colorScheme":id}));ui.close();}
                }
            });
            ui.menu_button("•••",|ui|{
                if ui.button(tr("Release control", "제어권 놓기")).clicked(){self.send(json!({"type":"releaseControl"}));ui.close();}
                if ui.button(tr("Find on page", "페이지에서 찾기")).clicked(){self.find=true;self.find_focus=true;ui.close();}
                if ui.button(tr("Copy URL", "주소 복사")).clicked(){ui.ctx().copy_text(s(&current["navStatus"],"url").to_owned());ui.close();}
                if ui.button(tr("Clear cache and reload", "캐시를 비우고 새로고침")).clicked(){self.adjust(json!({"hardReload":true,"clear":"cache"}));ui.close();}
                if ui.button(tr("Clear cookies for this profile", "이 프로필 쿠키 삭제")).clicked(){self.adjust(json!({"clear":"cookies"}));ui.close();}
            });
        });
    }
    fn find_text(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let text = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Find in page", "페이지에서 찾기"))
                    .desired_width((ui.available_width() - 112.).max(90.)),
            );
            if self.find_focus {
                text.request_focus();
                self.find_focus = false;
            }
            let enter = text.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            for (label, backwards) in [("↑", true), ("↓", false)] {
                if ui.button(label).clicked() || enter && !backwards {
                    self.send(json!({"type":"find","text":self.query,"backwards":backwards}));
                    self.find_focus = true;
                }
            }
            if button(ui, Icon::Close, "", false).clicked() {
                self.find = false;
            }
        });
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub(crate) fn smoke_browser(&mut self) {
        use std::io::{Read, Write};
        self.settings.visible = false;
        self.tools.panel = Panel::Browser;
        self.load_browser();
        if self.config["environment"]["capabilities"]["serverBrowser"] != true {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        self.jobs.runtime.spawn_blocking(move||{
            let body="<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Local preview</title><style>body{margin:0;font:15px system-ui;background:#f4f7fa;color:#193d37;padding:24px}small{letter-spacing:1px;color:#526b62}main{padding:14px;border-radius:12px;background:white}button{padding:8px 16px;border:none;border-radius:6px;background:#287b66;color:white;font-size:15px}h2{font-size:20px}</style><small>LOCAL BUILD</small><h2>미리보기</h2><main><p>개발 서버가 연결되었습니다.</p><button onclick='this.textContent=\"확인됨\"'>확인</button></main>";
            listener.set_nonblocking(true).unwrap();
            let until=std::time::Instant::now()+Duration::from_secs(8);
            while std::time::Instant::now()<until{
                if let Ok((mut stream,_))=listener.accept(){
                    let _=stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buffer=[0;4096];
                    if stream.read(&mut buffer).is_ok_and(|n|n>0){
                        let _=write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                    }
                }else{std::thread::park_timeout(Duration::from_millis(20));}
            }
        });
        self.browser_open(Some(base));
    }
    pub(crate) fn browser_report(&self) {
        let p = &self.tools.browser;
        eprintln!(
            "Browser readiness timeout. Tab count {}, status {}, controller {:?}",
            rows(&p.tabs, "sessions").len(),
            p.selected()["navStatus"]["_tag"],
            p.viewer.as_ref().map(Surface::report)
        );
    }
    pub(crate) fn smoke_browser_ready(&self) -> bool {
        if self.config["environment"]["capabilities"]["serverBrowser"] != true {
            return true;
        }
        let p = &self.tools.browser;
        p.selected()["navStatus"]["_tag"] == "Success"
            && p.viewer.as_ref().is_some_and(|v| v.mine() && v.ready())
    }
}
