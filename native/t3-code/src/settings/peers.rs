//! A linked server never becomes a local project. The peer's thread preview
//! owns its event stream, and dropping the preview cancels the request.
use super::access::LEVELS;
use super::*;
use forms::{card, date};
use std::time::Duration;
use tokio::sync::mpsc;
use zeroize::Zeroize;

#[derive(Default)]
pub(super) struct Page {
    show: bool,
    form: Option<Form>,
    links: Value,
    error: String,
    notice: String,
    confirm: String,
    target: Value,
    threads: Value,
    filter: String,
    conversation: Option<Conversation>,
    create: bool,
    projects: Value,
    project: String,
    draft: String,
    draft_id: String,
    grant: Option<Grant>,
    pending_thread: Value,
    grant_mode: usize,
    operation: &'static str,
}

#[derive(Default)]
struct Form {
    code: String,
    level: usize,
    url: String,
    alternate: String,
    card: Value,
}
impl Drop for Form {
    fn drop(&mut self) {
        self.code.zeroize();
    }
}
struct Grant {
    code: String,
    expires: chrono::DateTime<chrono::Utc>,
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.code.zeroize();
    }
}
struct Conversation {
    target: Value,
    events: mpsc::Receiver<Result<Value, String>>,
    latest: Value,
    earlier: Vec<Value>,
    cursor: Value,
    disconnected: bool,
}

type Action = (&'static str, Value);
fn level_label(access: &str) -> &'static str {
    LEVELS
        .iter()
        .find_map(|(key, name)| (*key == access).then_some(*name))
        .unwrap_or("알 수 없음")
}
fn choose(ui: &mut Ui, selected: &mut usize) {
    ui.horizontal_wrapped(|ui| {
        for (index, (_, label)) in LEVELS.iter().enumerate() {
            ui.selectable_value(selected, index, *label);
        }
    });
    if *selected == 4 {
        ui.colored_label(
            error_color(),
            "명령 실행과 다른 기기 연결을 별도 승인 없이 허용합니다.",
        );
    }
}

impl Form {
    fn view(&mut self, ui: &mut Ui, links: &Value) -> (Option<Action>, bool) {
        let mut result = None;
        let mut close = false;
        card(ui, |ui| {
            let requested = self.card["id"].is_string();
            let request = |answer: Value| {
                (
                    "peerLinks.answerRequest",
                    json!({"threadId":self.card["threadId"],"turnItemId":self.card["id"],"answer":answer}),
                )
            };
            ui.strong(if requested {
                "에이전트의 환경 연결 요청"
            } else {
                "다른 T3 환경 연결"
            });
            if requested {
                ui.label(s(&self.card, "reason"));
                caption(
                    ui,
                    "주소를 확인하고 허용할 권한을 직접 선택하세요. 코드는 에이전트에 전달되지 않습니다.",
                );
                for link in rows(links, "links")
                    .iter()
                    .filter(|v| v["status"] == "reachable")
                {
                    if ui
                        .button(format!(
                            "기존 연결 사용 · {} · {}",
                            s(link, "label"),
                            level_label(s(link, "access"))
                        ))
                        .clicked()
                    {
                        result = Some(request(
                            json!({"type":"use-existing","environmentId":link["environmentId"]}),
                        ));
                    }
                }
            }
            caption(ui, "상대 환경 주소");
            ui.add(
                egui::TextEdit::singleline(&mut self.url)
                    .desired_width(f32::INFINITY)
                    .hint_text("https://… 또는 http://127.0.0.1:포트")
                    .char_limit(2048),
            );
            ui.collapsing("추가 주소", |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.alternate)
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .hint_text("한 줄에 한 주소")
                        .char_limit(4096),
                );
                caption(ui, "같은 환경으로 확인된 주소만 사용합니다.");
            });
            caption(ui, "상대 환경에서 발급한 코드");
            ui.add(
                egui::TextEdit::singleline(&mut self.code)
                    .password(true)
                    .desired_width(226.)
                    .hint_text("일회용 코드")
                    .char_limit(64),
            );
            caption(ui, "코드를 발급할 때 선택한 권한");
            choose(ui, &mut self.level);
            let access = LEVELS[self.level].0;
            let ready = !self.url.trim().is_empty() && !self.code.trim().is_empty();
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled_ui(ready,|ui|primary(ui,Icon::Check,"연결 허용")).inner.clicked(){
                    let url=self.url.trim();
                    let alternate=self.alternate.lines().map(str::trim).filter(|l|!l.is_empty()).collect::<Vec<_>>();
                    result=Some(if requested{
                        let mut urls=vec![url];urls.extend(alternate);
                        let mut answer=json!({"type":"link","urls":urls,"pairingCode":self.code.trim(),"access":access});
                        if let Some(env)=self.card.get("environmentId").filter(|_|!self.card["url"].is_string()){answer["environmentId"]=env.clone();}
                        request(answer)
                    }else{
                        ("peerLinks.link",json!({"url":url,"alternateUrls":alternate,"pairingCode":self.code.trim(),"access":access}))
                    });
                }
                if requested&&ui.button("거절").clicked(){result=Some(request(json!({"type":"decline"})));}
                if ui.button("닫기").clicked(){close=true;}
            });
            if result.is_some() {
                self.code.zeroize();
            }
        });
        (result, close)
    }
}
impl Page {
    pub(super) fn leave(&mut self) {
        *self = Self::default();
    }
    fn reset_view(&mut self) {
        self.target = Value::Null;
        self.threads = Value::Null;
        self.conversation = None;
        self.grant = None;
        self.projects = Value::Null;
        self.project.clear();
        self.create = false;
        self.filter.clear();
        self.confirm.clear();
        self.draft.clear();
        self.draft_id.clear();
    }
    fn list(&mut self, ui: &mut Ui, enabled: bool) -> Option<Action> {
        let mut action = None;
        if let Some(form) = &mut self.form {
            let (request, close) = form.view(ui, &self.links);
            if close {
                self.form = None;
            }
            return request;
        }
        ui.horizontal_wrapped(|ui| {
            if enabled && primary(ui, Icon::Plus, "환경 연결").clicked() {
                self.form = Some(Form::default());
            }
            if button(ui, Icon::Refresh, "새로고침", false).clicked() {
                action = Some(("peerLinks.list", json!({})));
            }
        });
        let entries = rows(&self.links, "links");
        if entries.is_empty() && self.links.is_object() {
            card(ui, |ui| {
                ui.strong("아직 연결된 환경이 없습니다");
                caption(
                    ui,
                    "상대 컴퓨터에서 환경 연결을 켜고 기기와 앱 화면에서 환경 연결 코드를 발급하세요. 연결하면 이곳의 에이전트도 허용한 범위에서 그 환경을 사용할 수 있습니다.",
                );
            });
        }
        for link in entries {
            let id = s(link, "environmentId");
            let accessible = enabled && link["status"] == "reachable";
            ui.push_id(id, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(s(link, "label"));
                        let (state, color) = match s(link, "status") {
                            "reachable" => ("온라인", success()),
                            "expired" => ("만료", error_color()),
                            _ => ("연결 안 됨", muted()),
                        };
                        chip(ui, state, color);
                        chip(ui, level_label(s(link, "access")), accent());
                    });
                    let host = rows(link, "urls")
                        .first()
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    ui.label(host);
                    caption(
                        ui,
                        &format!(
                            "최근 접속 {}   ·   {} 만료",
                            date(&link["lastReachedAt"]),
                            date(&link["expiresAt"])
                        ),
                    );
                    if link["lastError"].is_string() {
                        ui.colored_label(error_color(), s(link, "lastError"));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled_ui(accessible, |ui| {
                                button(ui, Icon::Chat, "대화 열기", false)
                            })
                            .inner
                            .clicked()
                        {
                            self.target = link.clone();
                            action = Some(("desktop.peer.threads", json!({"environmentId":id})));
                        }
                        if ui.button("ID 복사").clicked() {
                            ui.ctx().copy_text(id.to_string());
                        }
                        if ui
                            .button(if self.confirm == id {
                                "연결 해제 확인"
                            } else {
                                "연결 해제"
                            })
                            .clicked()
                        {
                            if self.confirm == id {
                                action = Some(("peerLinks.unlink", json!({"environmentId":id})));
                            } else {
                                self.confirm = id.into();
                            }
                        }
                    });
                    if enabled && link["access"] == "full-access" {
                        ui.collapsing("이 환경에서 일회용 코드 받기", |ui| {
                            if ui.button("새 기기용 코드").clicked() {
                                action =
                                    Some(("peerLinks.pairClient", json!({"environmentId":id})));
                            }
                            caption(ui, "다른 T3 환경을 연결할 권한");
                            choose(ui, &mut self.grant_mode);
                            if ui.button("환경 연결용 코드").clicked() {
                                action = Some((
                                    "peerLinks.pairLink",
                                    json!({"environmentId":id,"access":LEVELS[self.grant_mode].0}),
                                ));
                            }
                        });
                    }
                })
            });
        }
        action
    }
    fn code(&mut self, ui: &mut Ui) {
        let Some(grant) = self.grant.as_ref() else {
            return;
        };
        let mut close = grant.expires <= chrono::Utc::now();
        if !close {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(&grant.code);
                    if ui.button("코드 복사").clicked() {
                        ui.ctx().copy_text(grant.code.clone());
                    }
                    if ui.button("숨기기").clicked() {
                        close = true;
                    }
                });
                caption(
                    ui,
                    &format!(
                        "{}초 후 만료 · 한 번만 사용 가능합니다.",
                        (grant.expires - chrono::Utc::now()).num_seconds()
                    ),
                );
            });
        }
        if close {
            self.grant = None;
        }
    }
}

fn render_item(ui: &mut Ui, row: &Value) {
    let item = &row["item"];
    match s(item, "type") {
        "user_message" | "assistant_message" | "proposed_plan" => {
            ui.horizontal_wrapped(|ui| {
                let author = if item["type"] == "user_message" {
                    match s(item, "createdBy") {
                        "agent" => "에이전트",
                        "system" => "시스템",
                        _ => "사용자",
                    }
                } else {
                    "도우미"
                };
                ui.label(RichText::new(author).strong().color(accent()));
                if item["streaming"] == true {
                    ui.spinner();
                }
                if item["linkedSender"].is_object() {
                    caption(ui, s(&item["linkedSender"], "title"));
                }
            });
            ui.label(
                item["text"]
                    .as_str()
                    .or(item["markdown"].as_str())
                    .unwrap_or_default(),
            );
            ui.add_space(8.);
        }
        "error" => {
            ui.colored_label(error_color(), s(&item["failure"], "message"));
        }
        _ => {
            let name = item["title"].as_str().unwrap_or_else(|| s(item, "type"));
            let text = item["text"]
                .as_str()
                .or(item["output"].as_str())
                .or(item["description"].as_str());
            if let Some(text) = text {
                ui.push_id(s(item, "id"), |ui| {
                    ui.collapsing(name, |ui| {
                        ui.monospace(text);
                    })
                });
            } else {
                caption(ui, name);
            }
        }
    }
}

impl Conversation {
    fn show(&mut self, ui: &mut Ui, write: bool) -> Option<Action> {
        let mut result = None;
        if !self.disconnected {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            match self.events.try_recv() {
                Ok(Ok(value)) => {
                    if self.earlier.is_empty() {
                        self.cursor = value["historyCursor"].clone();
                    }
                    self.latest = value;
                }
                Ok(Err(message)) => {
                    self.disconnected = true;
                    ui.colored_label(error_color(), message);
                }
                Err(mpsc::error::TryRecvError::Disconnected) => self.disconnected = true,
                Err(mpsc::error::TryRecvError::Empty) => {}
            }
        }
        if self.disconnected {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(error_color(), "원격 대화 연결이 종료됐습니다.");
                if ui.button("다시 연결").clicked() {
                    result = Some(("peerLinks.subscribeThread", self.target.clone()));
                }
            });
        } else if self.latest.is_null() {
            ui.spinner();
            return result;
        }
        let p = &self.latest["projection"];
        ui.horizontal_wrapped(|ui| {
            ui.strong(s(&p["thread"], "title"));
            chip(ui, level_label(s(&p["thread"], "runtimeMode")), muted());
            if rows(p, "runs").iter().any(|r| r["completedAt"].is_null()) {
                ui.spinner();
                if write && button(ui, Icon::Stop, "작업 중지", false).clicked() {
                    result = Some(("desktop.peer.stop", self.target.clone()));
                }
            }
        });
        if self.cursor.is_string() && ui.button("이전 기록 불러오기").clicked() {
            let mut request = self.target.clone();
            request["cursor"] = self.cursor.clone();
            result = Some(("peerLinks.threadHistoryPage", request));
        }
        let height = (ui.ctx().content_rect().height() * 0.35).clamp(170., 330.);
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .id_salt(("peer", s(&self.target, "threadId")))
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 3.);
                let items = rows(p, "visibleTurnItems");
                let first = items
                    .first()
                    .and_then(|v| v["position"].as_u64())
                    .unwrap_or_default();
                for row in self
                    .earlier
                    .iter()
                    .filter(|v| v["position"].as_u64().unwrap_or_default() < first)
                    .chain(items)
                {
                    render_item(ui, row);
                }
            });
        result
    }
}
impl Page {
    fn browse(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let env = s(&self.target, "environmentId").to_owned();
        let write = self.target["access"] != "read-only";
        let in_thread = self.create || self.conversation.is_some();
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            close = button(
                ui,
                Icon::Back,
                if in_thread {
                    "대화 목록"
                } else {
                    "환경 목록"
                },
                false,
            )
            .clicked();
            ui.strong(s(&self.target, "label"));
            chip(ui, level_label(s(&self.target, "access")), accent());
            if !in_thread {
                if button(ui, Icon::Refresh, "새로고침", false).clicked() {
                    self.threads = Value::Null;
                    action = Some(("desktop.peer.threads", json!({"environmentId":env})));
                }
                if write && primary(ui, Icon::Plus, "새 대화").clicked() {
                    self.create = true;
                    self.projects = Value::Null;
                    action = Some(("desktop.peer.projects", json!({"environmentId":env})));
                }
            }
        });
        if close {
            if in_thread {
                self.conversation = None;
                self.create = false;
                self.draft.clear();
                self.draft_id.clear();
                self.threads = Value::Null;
                return Some(("desktop.peer.threads", json!({"environmentId":env})));
            }
            self.reset_view();
            return Some(("peerLinks.list", json!({})));
        }
        if self.create {
            caption(
                ui,
                "프로젝트를 선택하세요. 새 원격 대화는 승인 필요 모드로 시작합니다.",
            );
            for row in rows(&self.projects, "projects") {
                ui.selectable_value(&mut self.project, s(row, "id").to_owned(), s(row, "title"));
            }
        } else if let Some(chat) = &mut self.conversation {
            action = chat.show(ui, write);
            if chat.disconnected {
                return action;
            }
        } else {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("대화 제목 검색")
                    .desired_width(f32::INFINITY),
            );
            let term = self.filter.to_lowercase();
            let threads = rows(&self.threads, "threads");
            if threads.is_empty() && self.threads.is_object() {
                caption(ui, "표시할 대화가 없습니다.");
            }
            for row in threads
                .iter()
                .filter(|r| s(r, "title").to_lowercase().contains(&term))
            {
                ui.push_id(s(row, "threadId"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, Icon::Chat, s(row, "title"), false).clicked() {
                            action = Some((
                                "peerLinks.subscribeThread",
                                json!({"environmentId":env,"threadId":row["threadId"]}),
                            ));
                        }
                        if let Some(v) = row["status"].as_str() {
                            caption(ui, v);
                        }
                        caption(ui, &date(&row["updatedAt"]));
                    });
                });
            }
            if self.threads["nextCursor"].is_number() && ui.button("더 보기").clicked() {
                action = Some((
                    "desktop.peer.threads",
                    json!({"environmentId":env,"cursor":self.threads["nextCursor"]}),
                ));
            }
            return action;
        }
        if write {
            let response = ui.add(
                egui::TextEdit::multiline(&mut self.draft)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3)
                    .hint_text("이 환경에 보낼 메시지"),
            );
            if response.changed() {
                self.draft_id = id();
            }
            let enabled =
                !self.draft.trim().is_empty() && (!self.create || !self.project.is_empty());
            if ui
                .add_enabled_ui(enabled, |ui| {
                    primary(
                        ui,
                        Icon::Send,
                        if self.create {
                            "대화 시작"
                        } else {
                            "메시지 보내기"
                        },
                    )
                })
                .inner
                .clicked()
            {
                if self.draft_id.is_empty() {
                    self.draft_id = id();
                }
                let mut body = json!({"environmentId":env,"message":self.draft.trim(),"clientRequestId":self.draft_id});
                if let Some(current) = &self.conversation {
                    body["threadId"] = current.target["threadId"].clone();
                    action = Some(("desktop.peer.send", body));
                } else {
                    body["projectId"] = json!(self.project);
                    body["title"] = json!(
                        self.draft
                            .trim()
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .chars()
                            .take(65)
                            .collect::<String>()
                    );
                    action = Some(("desktop.peer.launch", body));
                }
            }
        }
        action
    }
}

impl App {
    fn follow_remote(&mut self, target: Value) {
        let events = self.jobs.follow_peer(target.clone());
        self.settings.peers.conversation = Some(Conversation {
            target,
            events,
            latest: Value::Null,
            cursor: Value::Null,
            earlier: vec![],
            disconnected: false,
        });
    }
    fn peer_command(&mut self, op: &'static str, input: Value) {
        let view = &mut self.settings.peers;
        view.error.clear();
        view.notice.clear();
        view.operation = op;
        if op == "peerLinks.subscribeThread" {
            self.follow_remote(input);
        } else {
            self.load(Job::Peer, op, input);
        }
    }
    pub(crate) fn peer_reply(&mut self, result: Result<Value, String>) {
        if !self.settings.visible || self.settings.tab != 10 || !self.settings.peers.show {
            return;
        }
        let view = &mut self.settings.peers;
        let data = match result {
            Ok(v) => v,
            Err(e) => {
                view.error = e;
                return;
            }
        };
        match view.operation {
            "peerLinks.list" => {
                view.links = data;
                if view.pending_thread.is_object() {
                    let target = view.pending_thread.take();
                    if let Some(link) = rows(&view.links, "links")
                        .iter()
                        .find(|v| v["environmentId"] == target["environmentId"])
                    {
                        view.target = link.clone();
                        self.follow_remote(target);
                    } else {
                        view.error = "대화가 이동한 환경을 다시 연결해 주세요.".into();
                    }
                }
            }
            "desktop.peer.threads" => {
                if view.threads.is_null() {
                    view.threads = data;
                } else {
                    if let Some(entries) = view.threads["threads"].as_array_mut() {
                        entries.extend_from_slice(rows(&data, "threads"));
                    }
                    view.threads["nextCursor"] = data["nextCursor"].clone();
                }
            }
            "desktop.peer.projects" => {
                view.project.clear();
                view.projects = data;
            }
            "desktop.peer.launch" => {
                let target = json!({"environmentId":view.target["environmentId"],"threadId":data["threadId"]});
                view.create = false;
                view.draft.clear();
                view.draft_id.clear();
                self.follow_remote(target);
            }
            "desktop.peer.send" => {
                view.draft.clear();
                view.draft_id.clear();
            }
            "peerLinks.threadHistoryPage" => {
                if let Some(chat) = &mut view.conversation {
                    let mut items = rows(&data, "items").to_vec();
                    items.append(&mut chat.earlier);
                    chat.earlier = items;
                    chat.cursor = data["nextCursor"].clone();
                }
            }
            "peerLinks.pairClient" | "peerLinks.pairLink" => {
                if let Some(code) = data["credential"].as_str()
                    && let Ok(expires) = chrono::DateTime::parse_from_rfc3339(s(&data, "expiresAt"))
                {
                    view.grant = Some(Grant {
                        code: code.to_string(),
                        expires: expires.to_utc(),
                    });
                } else {
                    view.error = "상대 환경에서 코드 발급을 허용하지 않았습니다.".into();
                }
            }
            "peerLinks.answerRequest" => {
                view.leave();
                self.settings.visible = false;
                self.pending_sync = true;
            }
            "peerLinks.link" | "peerLinks.unlink" | "server.updateSettings" => {
                let op = view.operation;
                view.form = None;
                view.grant = None;
                view.confirm.clear();
                if op == "server.updateSettings" {
                    view.reset_view();
                    self.config["settings"] = data.clone();
                }
                view.operation = "peerLinks.list";
                if op == "peerLinks.unlink" && data["endedThere"] == false {
                    view.notice="이 기기에서는 연결을 삭제했습니다. 상대 환경의 연결 설정에서 세션을 직접 종료하세요.".into();
                }
                self.load(Job::Peer, "peerLinks.list", json!({}));
            }
            _ => {}
        }
    }
    pub(super) fn peer_switch(&mut self, ui: &mut Ui) -> bool {
        let current = if self.settings.connect.show {
            2
        } else {
            usize::from(self.settings.peers.show)
        };
        let mut selected = current;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut selected, 0, "기기와 앱");
            ui.selectable_value(&mut selected, 1, "연결된 환경");
            ui.selectable_value(&mut selected, 2, "T3 Connect");
        });
        if selected != current {
            self.settings.peers.leave();
            self.settings.access.leave();
            self.leave_connect();
            match selected {
                1 => {
                    self.settings.peers.show = true;
                    self.peer_command("peerLinks.list", json!({}));
                }
                2 => self.show_connect(),
                _ => self.refresh_access(),
            }
        }
        if selected == 1 {
            self.peer_screen(ui);
        }
        if selected == 2 {
            self.connect_screen(ui);
        }
        selected != 0
    }
    fn peer_screen(&mut self, ui: &mut Ui) {
        let busy = self.jobs.busy(Job::Peer);
        let mut enabled = self.config["settings"]["linkedEnvironmentsEnabled"] == true;
        let view = &mut self.settings.peers;
        let mut action = None;
        if !view.error.is_empty() {
            ui.colored_label(error_color(), &view.error);
        }
        if !view.notice.is_empty() {
            ui.label(&view.notice);
        }
        if busy {
            ui.spinner();
        }
        ui.add_enabled_ui(!busy,|ui|{
            if managed_checkbox(ui, &self.config, "linkedEnvironmentsEnabled", &mut enabled, "환경 간 연결 허용"){
                action=Some(("server.updateSettings",json!({"patch":{"linkedEnvironmentsEnabled":enabled}})));
                return;
            }
            if !enabled{
                caption(ui,"연결할 두 환경에서 모두 이 기능을 켜세요. 끄면 원격 대화 접근이 중지되며 등록한 연결은 유지됩니다.");
                view.reset_view();view.grant=None;
            }
            if enabled||view.form.is_none(){
                view.code(ui);
                action=if view.target.is_object(){view.browse(ui)}else{view.list(ui,enabled)};
            }
        });
        if let Some((op, input)) = action {
            self.peer_command(op, input);
        }
    }
    pub(crate) fn open_peer_thread(&mut self, target: &Value) {
        self.open_settings(10);
        self.settings.peers.leave();
        self.settings.peers.show = true;
        self.settings.peers.pending_thread =
            json!({"environmentId":target["environmentId"],"threadId":target["threadId"]});
        self.peer_command("peerLinks.list", json!({}));
    }
    pub(crate) fn review_link(&mut self, card: Value) {
        self.open_settings(10);
        self.settings.peers.leave();
        self.settings.peers.show = true;
        let mut form = Form::default();
        form.url = s(&card, "url").to_owned();
        form.card = card;
        self.settings.peers.form = Some(form);
        self.peer_command("peerLinks.list", json!({}));
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn test_peer(&mut self) {
        self.config["settings"]["linkedEnvironmentsEnabled"] = json!(true);
        self.settings.access.leave();
        self.settings.peers.show = true;
        self.settings.peers.form = Some(Form::default());
    }
}
