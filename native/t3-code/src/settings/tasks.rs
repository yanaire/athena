use super::forms::{card, checkbox, date, model, multiline, text};
use super::*;

#[derive(Default)]
pub struct Tasks {
    snapshot: Value,
    pub editor: Option<Value>,
    removing: Option<String>,
    rotating: Option<String>,
    inspecting: Option<String>,
    deliveries: Value,
    detail: Value,
    listener: Value,
    port: u16,
}

fn description(schedule: &Value) -> String {
    match schedule["type"].as_str() {
        Some("once") => date(&schedule["runAt"]),
        Some("interval") => format!(
            "{}분마다",
            schedule["everyMs"].as_u64().unwrap_or(0) / 60_000
        ),
        Some("fixed_time") => {
            let days = rows(schedule, "weekdays");
            let labels = if days.is_empty() {
                "매일".into()
            } else {
                ["일", "월", "화", "수", "목", "금", "토"]
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, d)| days.iter().any(|v| v == i).then_some(d))
                    .collect::<Vec<_>>()
                    .join("·")
            };
            format!("{labels} {}", s(schedule, "timeOfDay"))
        }
        _ => "웹훅".into(),
    }
}
fn choose_schedule(ui: &mut Ui, schedule: &mut Value, hooks: bool) {
    ui.horizontal_wrapped(|ui|{
        for (key,label) in [("interval","일정 간격"),("fixed_time","요일과 시각"),("once","한 번"),("webhook","웹훅")]{
            if ui.add_enabled_ui(hooks || key!="webhook",|ui|ui.selectable_label(schedule["type"]==key,label)).inner.clicked()&&schedule["type"]!=key{
                *schedule=match key{
                    "interval"=>json!({"type":key,"everyMs":3600000}),
                    "fixed_time"=>json!({"type":key,"timeOfDay":"09:00","weekdays":[]}),
                    "once"=>json!({"type":key,"runAt":(chrono::Local::now()+chrono::Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs,true)}),
                    _=>json!({"type":"webhook","signature":null,"filters":[],"dedupe":{}}),
                };
            }
        }
    });
    match schedule["type"].as_str() {
        Some("interval") => {
            let mut min = schedule["everyMs"].as_f64().unwrap_or(3600000.) / 60000.;
            if ui
                .add(
                    egui::DragValue::new(&mut min)
                        .range(1.0..=5256000.0)
                        .speed(1.)
                        .suffix("분마다 실행"),
                )
                .changed()
            {
                schedule["everyMs"] = json!((min * 60000.).round() as u64);
            }
        }
        Some("fixed_time") => {
            ui.horizontal_wrapped(|ui| {
                text(ui, schedule, "timeOfDay", "09:00", 72.);
                let mut days = rows(schedule, "weekdays").to_vec();
                if ui.selectable_label(days.is_empty(), "매일").clicked() {
                    days.clear();
                }
                for (i, label) in ["일", "월", "화", "수", "목", "금", "토"]
                    .iter()
                    .enumerate()
                {
                    let selected = days.iter().any(|v| v == i);
                    if ui.selectable_label(selected, *label).clicked() {
                        if selected {
                            days.retain(|x| x != i);
                        } else {
                            days.push(json!(i));
                        }
                    }
                }
                schedule["weekdays"] = json!(days);
            });
        }
        Some("once") => {
            ui.horizontal_wrapped(|ui| {
                text(ui, schedule, "runAt", "2026-12-31T09:00:00+09:00", 285.);
                caption(ui, &format!("현지 시간  {}", date(&schedule["runAt"])));
            });
        }
        Some("webhook") if hooks => edit_webhook(ui, schedule),
        _ => {}
    }
}

fn edit_webhook(ui: &mut Ui, schedule: &mut Value) {
    caption(
        ui,
        "본문과 헤더를 {{body.id}}, {{headers.x-event}}, {{query.ref}}, {{request}}로 참조할 수 있습니다.",
    );
    let mut signed = schedule["signature"].is_object();
    if ui.checkbox(&mut signed, "HMAC-SHA256 서명 확인").changed() {
        schedule["signature"] = if signed {
            json!({"header":"x-hub-signature-256","encoding":"hex","prefix":"sha256="})
        } else {
            Value::Null
        };
    }
    if signed {
        let v = &mut schedule["signature"];
        ui.horizontal_wrapped(|ui| {
            text(ui, v, "header", "HTTP 헤더", 183.);
            text(ui, v, "prefix", "접두사", 98.);
            ui.selectable_value(&mut v["encoding"], json!("hex"), "hex");
            ui.selectable_value(&mut v["encoding"], json!("base64"), "base64");
        });
        let mut secret = s(v, "secret").to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut secret)
                    .password(true)
                    .hint_text("서명 키 · 비워 두면 기존 키 유지")
                    .desired_width(328.),
            )
            .changed()
        {
            if secret.is_empty() {
                v.as_object_mut().unwrap().remove("secret");
            } else {
                v["secret"] = json!(secret);
            }
        }
    }
    let mut filters = rows(schedule, "filters").to_vec();
    let mut delete = None;
    ui.horizontal_wrapped(|ui| {
        ui.strong("필터");
        caption(ui, "모두 일치할 때 실행");
        if filters.len() < 16 && ui.small_button("조건 추가").clicked() {
            filters.push(json!({"path":"body.action","op":"equals","value":""}));
        }
    });
    for (i, f) in filters.iter_mut().enumerate() {
        ui.push_id(("filter", i), |ui| {
            ui.horizontal_wrapped(|ui| {
                text(ui, f, "path", "body.path", 168.);
                let before = f["op"].clone();
                egui::ComboBox::from_id_salt("op")
                    .selected_text(s(f, "op"))
                    .show_ui(ui, |ui| {
                        for op in ["equals", "notEquals", "startsWith", "in", "exists"] {
                            ui.selectable_value(&mut f["op"], json!(op), op);
                        }
                    });
                if before != f["op"] {
                    if f["op"] == "exists" {
                        f.as_object_mut().unwrap().remove("value");
                    } else {
                        f["value"] = if f["op"] == "in" {
                            json!([])
                        } else {
                            json!("")
                        };
                    }
                }
                if f["op"] == "in" {
                    let mut list = rows(f, "value")
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut list)
                                .hint_text("쉼표로 구분")
                                .desired_width(170.),
                        )
                        .changed()
                    {
                        f["value"] = json!(list.split(',').map(str::trim).collect::<Vec<_>>());
                    }
                } else if f["op"] != "exists" {
                    text(ui, f, "value", "비교할 값", 170.);
                }
                if ui.small_button("삭제").clicked() {
                    delete = Some(i);
                }
            })
        });
    }
    if let Some(i) = delete {
        filters.remove(i);
    }
    schedule["filters"] = json!(filters);
    if !schedule["dedupe"].is_object() {
        schedule["dedupe"] = json!({});
    }
    let d = &mut schedule["dedupe"];
    ui.horizontal_wrapped(|ui| {
        for (key, hint) in [
            ("replayKey", "중복 방지 키 · {{body.id}}"),
            ("coalesceKey", "묶음 키 · {{body.branch}}"),
        ] {
            if text(ui, d, key, hint, 214.).changed() && d[key] == "" {
                d.as_object_mut().unwrap().remove(key);
            }
        }
        if d["coalesceKey"].is_string() {
            let mut window = d["coalesceWindowSeconds"].as_u64().unwrap_or(120);
            if ui
                .add(
                    egui::DragValue::new(&mut window)
                        .range(10..=3600)
                        .suffix("초 동안 묶기"),
                )
                .changed()
            {
                d["coalesceWindowSeconds"] = json!(window);
            }
        }
    });
}

fn destination(ui: &mut Ui, item: &mut Value, shell: &Value) {
    ui.horizontal_wrapped(|ui| {
        ui.label("프로젝트");
        let name = rows(shell, "projects")
            .iter()
            .find(|p| p["id"] == item["projectId"])
            .map_or("프로젝트 선택", |p| s(p, "title"));
        egui::ComboBox::from_id_salt("task-project")
            .selected_text(name)
            .show_ui(ui, |ui| {
                for p in rows(shell, "projects") {
                    if ui
                        .selectable_value(&mut item["projectId"], p["id"].clone(), s(p, "title"))
                        .changed()
                    {
                        item["threadId"] = Value::Null;
                        item["unbindThread"] = json!(true);
                        item["workspaceStrategy"] = json!({"type":"root"});
                    }
                }
            });
        if item["threadId"].is_null() {
            let strategy = &mut item["workspaceStrategy"];
            if ui
                .selectable_label(strategy["type"] == "root", "기본 폴더")
                .clicked()
            {
                *strategy = json!({"type":"root"});
            }
            if ui
                .selectable_label(strategy["type"] == "worktree", "새 워크트리")
                .clicked()
            {
                *strategy = json!({"type":"worktree","baseRef":"HEAD","startFromOrigin":false});
            }
            if strategy["type"] == "worktree" {
                text(ui, strategy, "baseRef", "기준 브랜치", 115.);
                checkbox(ui, strategy, "startFromOrigin", "원격 기준");
            } else if strategy["type"] == "existing_worktree" {
                ui.label(s(strategy, "worktreePath"));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("대화");
        for (key, label) in [
            ("new_thread", "매번 새 대화"),
            ("continue", "이어서 진행"),
            ("fresh_session", "같은 대화에서 새 세션"),
        ] {
            if ui
                .selectable_value(&mut item["threadMode"], json!(key), label)
                .changed()
                && key == "new_thread"
            {
                item["threadId"] = Value::Null;
                item["unbindThread"] = json!(true);
            }
        }
        if item["threadMode"] != "new_thread" {
            let threads = rows(shell, "threads");
            let name = threads
                .iter()
                .find(|t| t["id"] == item["threadId"])
                .map_or("첫 실행에 생성", |t| s(t, "title"));
            egui::ComboBox::from_id_salt("bound")
                .width(174.)
                .selected_text(name)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(item["threadId"].is_null(), "첫 실행에 생성")
                        .clicked()
                    {
                        item["threadId"] = Value::Null;
                        item["unbindThread"] = json!(true);
                    }
                    for t in threads {
                        if t["projectId"] != item["projectId"] || !t["archivedAt"].is_null() {
                            continue;
                        }
                        if ui
                            .selectable_value(&mut item["threadId"], t["id"].clone(), s(t, "title"))
                            .clicked()
                        {
                            item["unbindThread"] = json!(false);
                            if t["runtimeMode"].is_string() {
                                item["runtimeMode"] = t["runtimeMode"].clone();
                            }
                        }
                    }
                });
        }
    });
}

impl App {
    pub fn refresh_tasks(&mut self) {
        if !self.jobs.busy(Job::Scheduled) {
            self.load(Job::Scheduled, "scheduledTasks.subscribe", json!({}));
        }
        if let Some(key) = &self.settings.tasks.inspecting
            && !self.jobs.busy(Job::Deliveries)
        {
            self.load(
                Job::Deliveries,
                "scheduledTasks.listWebhookDeliveries",
                json!({"id":key,"acceptAnyOutcome":true}),
            );
        }
    }
    pub fn receive_tasks(&mut self, job: Job, data: Value) {
        let tasks = &mut self.settings.tasks;
        match job {
            Job::Scheduled => tasks.snapshot = data,
            Job::TaskAction => {
                tasks.editor = None;
                tasks.removing = None;
                tasks.rotating = None;
                if data["id"].as_str() == tasks.inspecting.as_deref() {
                    tasks.inspecting = None;
                }
                self.refresh_tasks();
            }
            Job::HookListener => {
                tasks.listener = data;
                self.refresh_tasks();
            }
            Job::Deliveries => tasks.deliveries = data,
            Job::Delivery => tasks.detail = data["delivery"].clone(),
            _ => {}
        }
    }

    pub fn new_scheduled_task(&mut self) {
        self.settings.tasks.editor = Some(
            json!({"title":"","prompt":"","enabled":true,"schedule":{"type":"fixed_time","timeOfDay":"09:00"},
            "projectId":self.project,"threadMode":"new_thread","workspaceStrategy":{"type":"root"},
            "modelSelection":self.selection(),"runtimeMode":"approval-required","interactionMode":if self.plan{"plan"}else{"default"}}),
        );
    }

    fn task_form(&mut self, ui: &mut Ui, mut item: Value) {
        let busy = self.jobs.busy(Job::TaskAction);
        ui.horizontal(|ui| {
            ui.strong(if item["id"].is_string() {
                "예약 편집"
            } else {
                "새 예약 작업"
            });
            checkbox(ui, &mut item, "enabled", "활성화");
        });
        text(ui, &mut item, "title", "작업 이름", f32::INFINITY);
        multiline(
            ui,
            &mut item,
            "prompt",
            "실행할 때 에이전트에게 보낼 메시지",
            4,
        );
        ui.add_space(4.);
        let policy = Policy::from_config(&self.config);
        let hooks = !lock_note(ui, policy.denial("webhookTasks"));
        card(ui, |ui| choose_schedule(ui, &mut item["schedule"], hooks));
        destination(ui, &mut item, &self.shell);
        model(ui, &self.config, &mut item);
        if item["threadId"].is_string() {
            caption(ui, "연결된 대화와 권한 설정이 같아야 합니다.");
        }
        let policy_ok = (hooks || item["schedule"]["type"] != "webhook")
            && !policy.mode_denied(s(&item, "runtimeMode"));
        let mut keep = true;
        ui.horizontal(|ui| {
            let valid =
                !s(&item, "title").trim().is_empty() && !s(&item, "prompt").trim().is_empty();
            if ui
                .add_enabled(valid && !busy && policy_ok, egui::Button::new("예약 저장"))
                .clicked()
            {
                let mut fields = item.clone();
                fields["commandId"] = json!(id());
                fields["requireExisting"] = json!(item["id"].is_string());
                self.load(Job::TaskAction, "scheduledTasks.upsert", fields);
            }
            if ui.add_enabled(!busy, egui::Button::new("취소")).clicked() {
                keep = false;
            }
        });
        if keep {
            self.settings.tasks.editor = Some(item);
        }
    }

    pub fn task_screen(&mut self, ui: &mut Ui) {
        let zone = s(&self.settings.tasks.snapshot, "timeZone").to_owned();
        if let Some(item) = self.settings.tasks.editor.take() {
            caption(ui, &format!("서버 시간대  {zone}"));
            self.task_form(ui, item);
            return;
        }
        if let Some(key) = self.settings.tasks.inspecting.clone() {
            self.delivery_screen(ui, &key);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if primary(ui, Icon::Plus, "새 예약 작업").clicked() {
                self.new_scheduled_task();
            }
            caption(
                ui,
                &format!("{zone}  ·  앱이나 서버가 실행 중일 때 동작합니다."),
            );
            if button(ui, Icon::Refresh, "", false)
                .on_hover_text("새로 고침")
                .clicked()
            {
                self.refresh_tasks();
            }
        });
        ui.add_space(8.);
        let items = rows(&self.settings.tasks.snapshot, "tasks").to_vec();
        if items.is_empty() {
            card(ui, |ui| {
                ui.strong("등록된 예약 작업이 없습니다");
                caption(
                    ui,
                    "특정 시각이나 간격을 정하거나 웹훅을 받아 에이전트에 메시지를 보낼 수 있습니다.",
                );
            });
        }
        for entry in items {
            ui.push_id(s(&entry, "id"), |ui| {
                card(ui, |ui| self.task_row(ui, &entry))
            });
        }
        ui.separator();
        heading(ui, "로컬 웹훅 수신");
        if lock_note(ui, Policy::from_config(&self.config).denial("webhookTasks")) {
            return;
        }
        let listener = &self.settings.tasks.listener;
        let active = listener["origin"].is_string();
        let saved = listener["saved"]["enabled"] == true;
        let origin = s(listener, "origin").to_string();
        if active {
            caption(ui, &format!("{origin}  ·  이 컴퓨터에서만 수신합니다."));
        } else if saved {
            ui.colored_label(
                error_color(),
                "저장된 포트를 열 수 없습니다. 설정을 해제하고 다른 포트를 선택하세요.",
            );
        } else {
            caption(
                ui,
                "기본값은 꺼짐입니다. 켜면 다음 실행에도 같은 포트를 사용합니다. 포트를 0으로 두면 자동으로 선택합니다.",
            );
        }
        ui.horizontal_wrapped(|ui| {
            if !(active || saved) {
                ui.add(egui::DragValue::new(&mut self.settings.tasks.port).prefix("포트 "));
            }
            if ui
                .add_enabled(
                    !self.jobs.busy(Job::HookListener),
                    egui::Button::new(if active || saved {
                        "수신 해제"
                    } else {
                        "이 컴퓨터에서 수신 시작"
                    }),
                )
                .clicked()
            {
                self.load(
                    Job::HookListener,
                    "desktop.webhooks",
                    json!({"enabled":!(active||saved),"port":self.settings.tasks.port}),
                );
            }
        });
    }

    fn task_row(&mut self, ui: &mut Ui, task: &Value) {
        let key = s(task, "id");
        let busy = self.jobs.busy(Job::TaskAction);
        let running = task["lastRunStatus"] == "running";
        let hook = task["schedule"]["type"] == "webhook";
        let project = rows(&self.shell, "projects")
            .iter()
            .find(|p| p["id"] == task["projectId"])
            .map_or("프로젝트 없음", |p| s(p, "title"));
        ui.horizontal_wrapped(|ui| {
            ui.strong(s(task, "title"));
            let (status, color) = match task["lastRunStatus"].as_str() {
                Some("succeeded") => ("완료", success()),
                Some("running") => ("실행 중", accent()),
                Some("failed") => ("실패", error_color()),
                _ => ("대기", muted()),
            };
            chip(ui, status, color);
            if task["enabled"] != true {
                chip(ui, "꺼짐", muted());
            }
            caption(
                ui,
                &format!(
                    "{}  ·  {}  ·  {}",
                    project,
                    description(&task["schedule"]),
                    s(&task["modelSelection"], "model")
                ),
            );
        });
        caption(
            ui,
            &format!(
                "다음 실행  {}      마지막 실행  {}      총 {}회",
                date(&task["nextRunAt"]),
                date(&task["lastRunAt"]),
                task["runCount"]
            ),
        );
        if let Some(error) = task["lastRunError"].as_str() {
            ui.colored_label(error_color(), error);
        }
        let policy = Policy::from_config(&self.config);
        let denied = (hook && lock_note(ui, policy.denial("webhookTasks")))
            || (policy.mode_denied(s(task, "runtimeMode")) && lock_note(ui, policy.ceiling()));
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut enabled = task["enabled"] == true;
                if ui
                    .add_enabled(
                        !denied || enabled,
                        egui::Checkbox::new(&mut enabled, "활성화"),
                    )
                    .changed()
                {
                    self.load(
                        Job::TaskAction,
                        "scheduledTasks.setEnabled",
                        json!({"id":key,"enabled":enabled}),
                    );
                }
                if !hook
                    && ui
                        .add_enabled(!running && !denied, egui::Button::new("지금 실행"))
                        .clicked()
                {
                    self.load(Job::TaskAction, "scheduledTasks.runNow", json!({"id":key}));
                }
                if let Some(thread) = task["threadId"].as_str()
                    && ui.button("대화 열기").clicked()
                {
                    self.settings.visible = false;
                    self.switch(s(task, "projectId").into(), thread.into());
                }
                if ui.button("편집").clicked() {
                    let mut editor = task.clone();
                    editor.as_object_mut().unwrap().remove("webhook");
                    self.settings.tasks.editor = Some(editor);
                }
                if hook && !denied {
                    if let Some(url) = task["webhook"]["url"].as_str()
                        && ui
                            .button("URL 복사")
                            .on_hover_text(
                                "비밀 토큰이 포함됩니다. 신뢰하는 발신자에게만 전달하세요.",
                            )
                            .clicked()
                    {
                        ui.ctx().copy_text(url.to_string());
                    }
                    if ui.button("수신 기록").clicked() {
                        self.settings.tasks.inspecting = Some(key.into());
                        self.settings.tasks.detail = Value::Null;
                        self.settings.tasks.deliveries = Value::Null;
                        self.refresh_tasks();
                    }
                    if ui.button("토큰 교체").clicked() {
                        self.settings.tasks.rotating = Some(key.into());
                    }
                }
                if ui.button("삭제").clicked() {
                    self.settings.tasks.removing = Some(key.into());
                }
            })
        });
        if self.settings.tasks.removing.as_deref() == Some(key) {
            ui.horizontal_wrapped(|ui| {
                ui.label("이 작업과 수신 기록을 삭제할까요?");
                if ui.button("삭제 확인").clicked() {
                    self.load(Job::TaskAction, "scheduledTasks.delete", json!({"id":key}));
                }
                if ui.button("취소").clicked() {
                    self.settings.tasks.removing = None;
                }
            });
        }
        if self.settings.tasks.rotating.as_deref() == Some(key) {
            ui.horizontal_wrapped(|ui| {
                ui.label("기존 URL을 즉시 무효화할까요?");
                if ui.button("교체 확인").clicked() {
                    self.load(
                        Job::TaskAction,
                        "scheduledTasks.rotateWebhookToken",
                        json!({"id":key}),
                    );
                }
                if ui.button("취소").clicked() {
                    self.settings.tasks.rotating = None;
                }
            });
        }
    }

    fn delivery_screen(&mut self, ui: &mut Ui, key: &str) {
        ui.horizontal(|ui| {
            if button(ui, Icon::Back, "예약 작업", false).clicked() {
                self.settings.tasks.inspecting = None;
            }
            ui.strong("웹훅 수신 기록");
            if button(ui, Icon::Refresh, "", false).clicked() {
                self.refresh_tasks();
            }
        });
        let rows = rows(&self.settings.tasks.deliveries, "deliveries").to_vec();
        if rows.is_empty() {
            caption(ui, "표시할 기록이 없습니다.");
        }
        for row in rows {
            ui.push_id(s(&row, "id"), |ui| {
                let selected = self.settings.tasks.detail["id"] == row["id"];
                if ui
                    .selectable_label(
                        selected,
                        format!(
                            "{}   {}   {}   {} B   {}",
                            date(&row["receivedAt"]),
                            s(&row, "method"),
                            s(&row, "outcome"),
                            row["bodyBytes"],
                            if row["signatureVerified"] == true {
                                "서명 확인됨"
                            } else {
                                ""
                            }
                        ),
                    )
                    .clicked()
                {
                    if selected {
                        self.settings.tasks.detail = Value::Null;
                    } else {
                        self.load(
                            Job::Delivery,
                            "scheduledTasks.getWebhookDelivery",
                            json!({"id":key,"deliveryId":row["id"],"acceptAnyOutcome":true}),
                        );
                    }
                }
                if selected {
                    card(ui, |ui| {
                        let detail = &self.settings.tasks.detail;
                        if let Some(error) = detail["error"].as_str() {
                            ui.colored_label(error_color(), error);
                        }
                        caption(ui, "요청 본문");
                        ui.monospace(s(detail, "body"));
                        if detail["bodyTruncated"] == true {
                            caption(ui, "본문의 일부가 생략되었습니다.");
                        }
                        if let Some(text) = detail["renderedPrompt"].as_str() {
                            caption(ui, "전달할 메시지");
                            ui.label(text);
                        }
                        ui.collapsing("요청 정보", |ui| {
                            ui.monospace(s(detail, "query"));
                            ui.monospace(
                                serde_json::to_string_pretty(&detail["headers"])
                                    .unwrap_or_default(),
                            );
                            ui.label(format!("누락된 필드  {}", detail["missingFields"]));
                        });
                    });
                }
            });
        }
    }
}
