use super::forms::{card, checkbox, date, model, multiline, text};
use super::*;
use crate::locale::{message, tr};

#[derive(Default)]
pub struct Tasks {
    snapshot: Value,
    requested: Option<TaskVisit>,
    owner: Option<TaskVisit>,
    action_epoch: u64,
    save_visit: Option<(egui::Id, u64, u64)>,
    confirming_project: Option<egui::Id>,
    pub editor: Option<Value>,
    removing: Option<String>,
    rotating: Option<String>,
    inspecting: Option<String>,
    deliveries: Value,
    detail: Value,
    listener: Value,
    port: u16,
}

// No task content, credentials or webhook URL are copied into a confirmation.
// A list may only authorize a new click in the visit that requested it.
struct TaskVisit {
    generation: u64,
    clock: (i64, u64),
    environment: String,
    project: String,
    root: String,
    thread: String,
    archived: bool,
}

impl Tasks {
    // A task can target a different project from the open conversation.
    // Keep only the routing/version keys, never a provider name, prompt,
    // model options, webhook data or a copy of the editor.
    fn save_target(
        &self,
        config: &Value,
        shell: &Value,
        item: &Value,
        visit: egui::Id,
    ) -> Option<egui::Id> {
        fn unique<'a>(list: &'a [Value], key: &Value) -> Option<&'a Value> {
            let id = key.as_str()?;
            let mut matches = list.iter().filter(|row| row["id"] == id);
            let row = matches.next()?;
            (!id.trim().is_empty() && matches.next().is_none()).then_some(row)
        }

        if item["id"].is_string() {
            let saved = unique(rows(&self.snapshot, "tasks"), &item["id"])?;
            if saved["updatedAt"] != item["updatedAt"] || saved["createdAt"] != item["createdAt"] {
                return None;
            }
        }
        let project = unique(rows(shell, "projects"), &item["projectId"])?;
        let root = s(project, "workspaceRoot");
        if root.is_empty() || !project["deletedAt"].is_null() {
            return None;
        }
        let providers = rows(config, "providers");
        let slot = providers
            .iter()
            .position(|p| p["instanceId"] == item["modelSelection"]["instanceId"])?;
        let model_slot = rows(&providers[slot], "models")
            .iter()
            .position(|m| m["slug"] == item["modelSelection"]["model"]);
        let mut target = visit.with((
            s(item, "id"),
            s(item, "projectId"),
            s(project, "updatedAt"),
            root,
            project["archivedAt"].is_null(),
            s(item, "runtimeMode"),
            s(item, "threadMode"),
            s(&item["workspaceStrategy"], "type"),
            s(item, "interactionMode"),
            slot,
            model_slot,
        ));
        if !item["threadId"].is_null() {
            let thread = unique(rows(shell, "threads"), &item["threadId"])?;
            if thread["projectId"] != item["projectId"]
                || !thread["archivedAt"].is_null()
                || !thread["deletedAt"].is_null()
                || thread["runtimeMode"] != item["runtimeMode"]
            {
                return None;
            }
            target = target.with((s(item, "threadId"), s(thread, "worktreePath")));
        }
        Some(target)
    }

    // The salt changes on a replaced target or a gap in consecutive UI passes.
    // Returning to the old choice does not resurrect a pointer-down from it.
    fn press_start(&mut self, target: Option<egui::Id>, now: u64) -> Option<u64> {
        let previous = self.save_visit.take();
        target.map(|target| {
            let first = match previous {
                Some((last, start, pass)) if last == target && now.saturating_sub(pass) == 1 => {
                    start
                }
                _ => now,
            };
            self.save_visit = Some((target, first, now));
            first
        })
    }

    fn cancel_actions(&mut self) {
        self.removing = None;
        self.rotating = None;
        self.confirming_project = None;
        self.action_epoch = self.action_epoch.wrapping_add(1);
    }
}

// Weekday 0 is Sunday in both languages. An empty list means every day.
fn weekday_labels() -> [&'static str; 7] {
    [
        tr("Sun", "일"),
        tr("Mon", "월"),
        tr("Tue", "화"),
        tr("Wed", "수"),
        tr("Thu", "목"),
        tr("Fri", "금"),
        tr("Sat", "토"),
    ]
}

fn description(schedule: &Value) -> String {
    match schedule["type"].as_str() {
        Some("once") => date(&schedule["runAt"]),
        Some("interval") => message!(
            "Every {} min",
            "{}분마다",
            schedule["everyMs"].as_u64().unwrap_or(0) / 60_000
        ),
        Some("fixed_time") => {
            let days = rows(schedule, "weekdays");
            let labels = if days.is_empty() {
                tr("Every day", "매일").into()
            } else {
                weekday_labels()
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, d)| days.iter().any(|v| v == i).then_some(d))
                    .collect::<Vec<_>>()
                    .join("·")
            };
            format!("{labels} {}", s(schedule, "timeOfDay"))
        }
        _ => tr("Webhook", "웹훅").into(),
    }
}
fn choose_schedule(ui: &mut Ui, schedule: &mut Value, hooks: bool) {
    ui.horizontal_wrapped(|ui|{
        for (key,label) in [("interval",tr("Every interval", "일정 간격")),("fixed_time",tr("At a time", "요일과 시각")),("once",tr("Once", "한 번")),("webhook",tr("Webhook", "웹훅"))]{
            if ui.add_enabled(
                hooks || key!="webhook",
                egui::Button::selectable(schedule["type"]==key,label)
                    .wrap_mode(egui::TextWrapMode::Extend),
            ).clicked()&&schedule["type"]!=key{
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
                        .suffix(tr(" min interval", "분마다 실행")),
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
                if ui
                    .selectable_label(days.is_empty(), tr("Every day", "매일"))
                    .clicked()
                {
                    days.clear();
                }
                for (i, label) in weekday_labels().iter().enumerate() {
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
                caption(
                    ui,
                    &message!("Local time  {}", "현지 시간  {}", date(&schedule["runAt"])),
                );
            });
        }
        Some("webhook") if hooks => edit_webhook(ui, schedule),
        _ => {}
    }
}

fn edit_webhook(ui: &mut Ui, schedule: &mut Value) {
    caption(
        ui,
        tr(
            "Use {{body.id}}, {{headers.x-event}}, {{query.ref}} and {{request}} to reference request data.",
            "본문과 헤더를 {{body.id}}, {{headers.x-event}}, {{query.ref}}, {{request}}로 참조할 수 있습니다.",
        ),
    );
    let mut signed = schedule["signature"].is_object();
    if ui
        .checkbox(
            &mut signed,
            tr("Verify HMAC-SHA256 signature", "HMAC-SHA256 서명 확인"),
        )
        .changed()
    {
        schedule["signature"] = if signed {
            json!({"header":"x-hub-signature-256","encoding":"hex","prefix":"sha256="})
        } else {
            Value::Null
        };
    }
    if signed {
        let v = &mut schedule["signature"];
        ui.horizontal_wrapped(|ui| {
            text(ui, v, "header", tr("HTTP header", "HTTP 헤더"), 183.);
            text(ui, v, "prefix", tr("Prefix", "접두사"), 98.);
            ui.selectable_value(&mut v["encoding"], json!("hex"), "hex");
            ui.selectable_value(&mut v["encoding"], json!("base64"), "base64");
        });
        let mut secret = s(v, "secret").to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut secret)
                    .password(true)
                    .hint_text(tr(
                        "Signing secret · Leave blank to keep the current one",
                        "서명 키 · 비워 두면 기존 키 유지",
                    ))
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
        ui.strong(tr("Filters", "필터"));
        caption(
            ui,
            tr("Run when all conditions match", "모두 일치할 때 실행"),
        );
        if filters.len() < 16 && ui.small_button(tr("Add condition", "조건 추가")).clicked() {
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
                                .hint_text(tr("Separate with commas", "쉼표로 구분"))
                                .desired_width(170.),
                        )
                        .changed()
                    {
                        f["value"] = json!(list.split(',').map(str::trim).collect::<Vec<_>>());
                    }
                } else if f["op"] != "exists" {
                    text(ui, f, "value", tr("Value to compare", "비교할 값"), 170.);
                }
                if ui.small_button(tr("Delete", "삭제")).clicked() {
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
            (
                "replayKey",
                tr("Replay key · {{body.id}}", "중복 방지 키 · {{body.id}}"),
            ),
            (
                "coalesceKey",
                tr(
                    "Coalesce key · {{body.branch}}",
                    "묶음 키 · {{body.branch}}",
                ),
            ),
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
                        .suffix(tr(" s coalescing window", "초 동안 묶기")),
                )
                .changed()
            {
                d["coalesceWindowSeconds"] = json!(window);
            }
        }
    });
}

fn destination(ui: &mut Ui, item: &mut Value, shell: &Value, visit: egui::Id) {
    // Combo-box rows otherwise inherit clicks by position. Only scope the open
    // list, never the editor, so a refresh cannot discard input or move focus.
    fn menu<'a>(
        ui: &mut Ui,
        visit: egui::Id,
        options: impl Iterator<Item = &'a Value>,
        show: impl FnOnce(&mut Ui),
    ) {
        let list = options.fold(visit, |id, row| {
            id.with((s(row, "id"), s(row, "title"), s(row, "runtimeMode")))
        });
        let key = ui.id().with("task-choices");
        let now = ui.ctx().cumulative_frame_nr();
        let epoch = ui.data_mut(|data| {
            // Remember changes even if the same list returns before release.
            let (last, frame, epoch) = data.get_temp_mut_or(key, (list, now, 0_u64));
            if *last != list || now.saturating_sub(*frame) > 1 {
                *epoch = epoch.wrapping_add(1);
                *last = list;
            }
            *frame = now;
            *epoch
        });
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        ui.push_id((list, epoch), show);
    }
    let visit = visit.with((
        crate::locale::is_ko(),
        &item["id"],
        &item["projectId"],
        &item["threadId"],
        &item["threadMode"],
        &item["modelSelection"]["instanceId"],
    ));

    // Only the rank among identical titles is visible. The actual list stays
    // in server order and the existing selected values stay untouched.
    fn labels<'a>(options: impl Iterator<Item = &'a Value>) -> impl Fn(&Value) -> String {
        let mut groups = std::collections::HashMap::<&str, Vec<&str>>::new();
        for option in options {
            let key = s(option, "id");
            if !key.is_empty() {
                groups.entry(s(option, "title")).or_default().push(key);
            }
        }
        groups.retain(|_, ids| {
            ids.sort_unstable();
            ids.dedup();
            ids.len() > 1
        });
        move |option| {
            let title = s(option, "title");
            if let Some(ids) = groups.get(title)
                && let Ok(rank) = ids.binary_search(&s(option, "id"))
            {
                return format!("{}/{} · {title}", rank + 1, ids.len());
            }
            title.to_owned()
        }
    }

    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Project", "프로젝트"));
        let projects = rows(shell, "projects");
        let label = labels(projects.iter());
        let name = projects
            .iter()
            .find(|p| p["id"] == item["projectId"])
            .map_or_else(
                || tr("Select a project", "프로젝트 선택").to_owned(),
                &label,
            );
        egui::ComboBox::from_id_salt("task-project")
            .truncate()
            .selected_text(&name)
            .show_ui(ui, |ui| {
                menu(ui, visit, projects.iter(), |ui| {
                    for p in projects {
                        let title = label(p);
                        if ui
                            .selectable_value(&mut item["projectId"], p["id"].clone(), &title)
                            .on_hover_text(title)
                            .changed()
                        {
                            item["threadId"] = Value::Null;
                            item["unbindThread"] = json!(true);
                            item["workspaceStrategy"] = json!({"type":"root"});
                        }
                    }
                });
            })
            .response
            .on_hover_text(name);
        if item["threadId"].is_null() {
            let strategy = &mut item["workspaceStrategy"];
            if ui
                .selectable_label(strategy["type"] == "root", tr("Project root", "기본 폴더"))
                .clicked()
            {
                *strategy = json!({"type":"root"});
            }
            if ui
                .selectable_label(
                    strategy["type"] == "worktree",
                    tr("Create a new worktree", "새 워크트리"),
                )
                .clicked()
            {
                *strategy = json!({"type":"worktree","baseRef":"HEAD","startFromOrigin":false});
            }
            if strategy["type"] == "worktree" {
                text(
                    ui,
                    strategy,
                    "baseRef",
                    tr("Base branch", "기준 브랜치"),
                    115.,
                );
                checkbox(
                    ui,
                    strategy,
                    "startFromOrigin",
                    tr("Start from origin", "원격 기준"),
                );
            } else if strategy["type"] == "existing_worktree" {
                ui.label(s(strategy, "worktreePath"));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Thread", "대화"));
        for (key, label) in [
            ("new_thread", tr("New thread each run", "매번 새 대화")),
            ("continue", tr("Continue thread", "이어서 진행")),
            (
                "fresh_session",
                tr("New session in the same thread", "같은 대화에서 새 세션"),
            ),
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
            let project = item["projectId"].clone();
            let options = threads
                .iter()
                .filter(|t| t["projectId"] == project && t["archivedAt"].is_null());
            let label = labels(options.clone());
            let name = threads
                .iter()
                .find(|t| t["id"] == item["threadId"])
                .map_or_else(
                    || tr("Create on first run", "첫 실행에 생성").to_owned(),
                    &label,
                );
            // ComboBox::width is a minimum: a horizontal child cannot wrap
            // itself if only a sliver of the previous row remains.
            const WIDTH: f32 = 174.;
            if ui.available_size_before_wrap().x < WIDTH {
                ui.end_row();
            }
            egui::ComboBox::from_id_salt("bound")
                .width(WIDTH)
                .truncate()
                .selected_text(&name)
                .show_ui(ui, |ui| {
                    menu(ui, visit, options.clone(), |ui| {
                        if ui
                            .selectable_label(
                                item["threadId"].is_null(),
                                tr("Create on first run", "첫 실행에 생성"),
                            )
                            .clicked()
                        {
                            item["threadId"] = Value::Null;
                            item["unbindThread"] = json!(true);
                        }
                        for t in options {
                            let title = label(t);
                            if ui
                                .selectable_value(&mut item["threadId"], t["id"].clone(), &title)
                                .on_hover_text(title)
                                .clicked()
                            {
                                item["unbindThread"] = json!(false);
                                if t["runtimeMode"].is_string() {
                                    item["runtimeMode"] = t["runtimeMode"].clone();
                                }
                            }
                        }
                    });
                })
                .response
                .on_hover_text(name);
        }
    });
}

impl App {
    // Config may have been replaced even if all its public IDs stayed the same.
    pub(crate) fn invalidate_task_actions(&mut self) {
        self.settings.tasks.save_visit = None;
        self.settings.tasks.cancel_actions();
    }

    fn task_actions_ready(&self) -> bool {
        self.settings.tasks.owner.as_ref().is_some_and(|visit| {
            !visit.environment.trim().is_empty()
                && visit.environment == self.config["environment"]["environmentId"]
                && visit.generation == self.generation
                && visit.project == self.project
                && visit.root == s(self.project_row(), "workspaceRoot")
                && visit.thread == self.thread
                && visit.archived == self.archived
                && !self.jobs.busy(Job::Scheduled)
                && !self.jobs.busy(Job::TaskAction)
                && self.jobs.provider_catalog_ready(visit.clock)
        })
    }

    pub fn refresh_tasks(&mut self) {
        if !self.jobs.busy(Job::Scheduled) {
            self.invalidate_task_actions();
            self.settings.tasks.owner = None;
            self.settings.tasks.requested = Some(TaskVisit {
                generation: self.generation,
                clock: self.jobs.provider_clock(),
                environment: s(&self.config["environment"], "environmentId").into(),
                project: self.project.clone(),
                root: s(self.project_row(), "workspaceRoot").into(),
                thread: self.thread.clone(),
                archived: self.archived,
            });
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
            Job::Scheduled => {
                tasks.save_visit = None;
                tasks.cancel_actions();
                tasks.owner = tasks.requested.take();
                tasks.snapshot = data;
            }
            Job::TaskAction => {
                tasks.editor = None;
                tasks.cancel_actions();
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
                tr("Edit task", "예약 편집")
            } else {
                tr("New task", "새 예약 작업")
            });
            checkbox(ui, &mut item, "enabled", tr("Enabled", "활성화"));
        });
        text(
            ui,
            &mut item,
            "title",
            tr("Task name", "작업 이름"),
            f32::INFINITY,
        );
        multiline(
            ui,
            &mut item,
            "prompt",
            tr(
                "Message to send to the agent when this task runs",
                "실행할 때 에이전트에게 보낼 메시지",
            ),
            4,
        );
        ui.add_space(4.);
        let policy = Policy::from_config(&self.config);
        let hooks = !lock_note(ui, policy.denial("webhookTasks"));
        card(ui, |ui| choose_schedule(ui, &mut item["schedule"], hooks));
        let visit = egui::Id::new((
            self.generation,
            self.jobs.provider_clock(),
            s(&self.config["environment"], "environmentId"),
        ));
        destination(ui, &mut item, &self.shell, visit);
        let permitted = model(ui, &self.config, &mut item);
        if item["threadId"].is_string() {
            caption(
                ui,
                tr(
                    "Permissions must match the linked thread.",
                    "연결된 대화와 권한 설정이 같아야 합니다.",
                ),
            );
        }
        let policy_ok = (hooks || item["schedule"]["type"] != "webhook")
            && !policy.mode_denied(s(&item, "runtimeMode"));
        let ready = self.task_actions_ready();
        let target = self
            .settings
            .tasks
            .save_target(&self.config, &self.shell, &item, visit);
        let mut keep = true;
        ui.horizontal(|ui| {
            let valid =
                !s(&item, "title").trim().is_empty() && !s(&item, "prompt").trim().is_empty();
            let enabled = valid && ready && policy_ok && permitted && target.is_some();
            let now = ui.ctx().cumulative_pass_nr();
            let press = self
                .settings
                .tasks
                .press_start(target.filter(|_| enabled), now);
            if ui
                .push_id(("task-save", press), |ui| {
                    ui.add_enabled(enabled, egui::Button::new(tr("Save task", "예약 저장")))
                        .clicked()
                })
                .inner
                && self.task_actions_ready()
            {
                self.settings.tasks.save_visit = None;
                let mut fields = item.clone();
                fields["commandId"] = json!(id());
                fields["requireExisting"] = json!(item["id"].is_string());
                self.load(Job::TaskAction, "scheduledTasks.upsert", fields);
            }
            if ui
                .add_enabled(!busy, egui::Button::new(tr("Cancel", "취소")))
                .clicked()
            {
                keep = false;
            }
        });
        if !busy && !self.jobs.busy(Job::Scheduled) && !self.jobs.busy(Job::Config) {
            if !ready {
                caption(
                    ui,
                    tr(
                        "Reopen Tasks to refresh the current workspace.",
                        "예약 작업을 다시 열어 현재 작업공간을 새로 고치세요.",
                    ),
                );
            } else if permitted && target.is_none() {
                caption(
                    ui,
                    tr(
                        "Review the destination or reopen the changed task.",
                        "대상을 확인하거나 변경된 작업을 다시 여세요.",
                    ),
                );
            }
        }
        if keep {
            self.settings.tasks.editor = Some(item);
        }
    }

    pub fn task_screen(&mut self, ui: &mut Ui) {
        let ready = self.task_actions_ready();
        if !ready
            || self.settings.tasks.editor.is_some()
            || self.settings.tasks.inspecting.is_some()
        {
            // The editor retires list confirmations on every frame, but a
            // Save press must survive until release on the same target.
            self.settings.tasks.cancel_actions();
        }
        let zone = s(&self.settings.tasks.snapshot, "timeZone").to_owned();
        if let Some(item) = self.settings.tasks.editor.take() {
            caption(
                ui,
                &message!("Server time zone  {zone}", "서버 시간대  {zone}"),
            );
            self.task_form(ui, item);
            return;
        }
        if let Some(key) = self.settings.tasks.inspecting.clone() {
            self.delivery_screen(ui, &key);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if primary(ui, Icon::Plus, tr("New task", "새 예약 작업")).clicked() {
                self.new_scheduled_task();
            }
            caption(
                ui,
                &message!(
                    "{zone}  ·  Tasks run only while the app or server is running.",
                    "{zone}  ·  앱이나 서버가 실행 중일 때 동작합니다."
                ),
            );
            if button(ui, Icon::Refresh, "", false)
                .on_hover_text(tr("Refresh", "새로 고침"))
                .clicked()
            {
                self.refresh_tasks();
            }
        });
        ui.add_space(8.);
        let items = rows(&self.settings.tasks.snapshot, "tasks").to_vec();
        if items.is_empty() {
            card(ui, |ui| {
                ui.strong(tr("No scheduled tasks", "등록된 예약 작업이 없습니다"));
                caption(
                    ui,
                    tr(
                        "Send a message to an agent at a set time, at regular intervals, or when a webhook arrives.",
                        "특정 시각이나 간격을 정하거나 웹훅을 받아 에이전트에 메시지를 보낼 수 있습니다.",
                    ),
                );
            });
        }
        if !items.is_empty()
            && !ready
            && !self.jobs.busy(Job::Scheduled)
            && !self.jobs.busy(Job::TaskAction)
        {
            caption(
                ui,
                tr(
                    "Refresh the list before running or deleting a task or rotating a token.",
                    "작업을 실행·삭제하거나 토큰을 교체하려면 목록을 새로 고쳐 주세요.",
                ),
            );
        }
        let mut counts = std::collections::HashMap::new();
        for entry in &items {
            *counts.entry(s(entry, "id")).or_insert(0usize) += 1;
        }
        for entry in &items {
            let key = s(entry, "id");
            let allowed = ready && !key.trim().is_empty() && counts[key] == 1;
            ui.push_id(key, |ui| card(ui, |ui| self.task_row(ui, entry, allowed)));
        }
        ui.separator();
        heading(ui, tr("Local webhook listener", "로컬 웹훅 수신"));
        if lock_note(ui, Policy::from_config(&self.config).denial("webhookTasks")) {
            return;
        }
        let listener = &self.settings.tasks.listener;
        let active = listener["origin"].is_string();
        let saved = listener["saved"]["enabled"] == true;
        let origin = s(listener, "origin").to_string();
        if active {
            caption(
                ui,
                &message!(
                    "{origin}  ·  Receives requests only on this computer.",
                    "{origin}  ·  이 컴퓨터에서만 수신합니다."
                ),
            );
        } else if saved {
            ui.colored_label(
                error_color(),
                tr("The saved port could not be opened. Turn off the listener and choose a different port.", "저장된 포트를 열 수 없습니다. 설정을 해제하고 다른 포트를 선택하세요."),
            );
        } else {
            caption(
                ui,
                tr(
                    "Off by default. When enabled, the listener reuses the same port on the next launch. Set the port to 0 to pick one automatically.",
                    "기본값은 꺼짐입니다. 켜면 다음 실행에도 같은 포트를 사용합니다. 포트를 0으로 두면 자동으로 선택합니다.",
                ),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if !(active || saved) {
                ui.add(
                    egui::DragValue::new(&mut self.settings.tasks.port)
                        .prefix(tr("Port ", "포트 ")),
                );
            }
            if ui
                .add_enabled(
                    !self.jobs.busy(Job::HookListener),
                    egui::Button::new(if active || saved {
                        tr("Stop listening", "수신 해제")
                    } else {
                        tr(
                            "Start listening on this computer",
                            "이 컴퓨터에서 수신 시작",
                        )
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

    fn task_row(&mut self, ui: &mut Ui, task: &Value, ready: bool) {
        let key = s(task, "id");
        let busy = self.jobs.busy(Job::TaskAction);
        let running = task["lastRunStatus"] == "running";
        let hook = task["schedule"]["type"] == "webhook";
        let mut matches = rows(&self.shell, "projects")
            .iter()
            .filter(|p| p["id"] == task["projectId"]);
        let project = matches.next();
        let ready = ready && matches.next().is_none();
        // The target may belong to a different project. A shell reply can
        // change the displayed project independently of a scheduled-task read.
        let project_id = egui::Id::new((
            s(task, "projectId"),
            project.map(|p| {
                (
                    s(p, "title"),
                    s(p, "workspaceRoot"),
                    p["archivedAt"].is_null(),
                    p["deletedAt"].is_null(),
                )
            }),
        ));
        let project = project.map_or(tr("No project", "프로젝트 없음"), |p| s(p, "title"));
        let tasks = &mut self.settings.tasks;
        if (tasks.removing.as_deref() == Some(key) || tasks.rotating.as_deref() == Some(key))
            && (!ready || tasks.confirming_project != Some(project_id))
        {
            tasks.cancel_actions();
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong(s(task, "title"));
            let (status, color) = match task["lastRunStatus"].as_str() {
                Some("succeeded") => (tr("Completed", "완료"), success()),
                Some("running") => (tr("Running", "실행 중"), accent()),
                Some("failed") => (tr("Failed", "실패"), error_color()),
                _ => (tr("Pending", "대기"), muted()),
            };
            chip(ui, status, color);
            if task["enabled"] != true {
                chip(ui, tr("Off", "꺼짐"), muted());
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
            &message!(
                "Next run  {}      Last run  {}      Total runs  {}",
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
        // Keep the identity local to these buttons. A mouse-up for an old
        // snapshot must not click a new task with the same ID, or another action.
        let epoch = self.settings.tasks.action_epoch;
        let clicked = |ui: &mut Ui, kind: &str, allowed: bool, title: &str| {
            ui.push_id((epoch, project_id, kind, ready && allowed), |ui| {
                ui.add_enabled(ready && allowed, egui::Button::new(title))
                    .clicked()
            })
            .inner
        };
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut enabled = task["enabled"] == true;
                let can_toggle = ready && (!denied || enabled);
                if ui
                    .push_id((epoch, project_id, "toggle", can_toggle, enabled), |ui| {
                        ui.add_enabled(
                            can_toggle,
                            egui::Checkbox::new(&mut enabled, tr("Enabled", "활성화")),
                        )
                        .changed()
                    })
                    .inner
                    && self.task_actions_ready()
                {
                    self.invalidate_task_actions();
                    self.load(
                        Job::TaskAction,
                        "scheduledTasks.setEnabled",
                        json!({"id":key,"enabled":enabled}),
                    );
                }
                if !hook
                    && clicked(ui, "run", !running && !denied, tr("Run now", "지금 실행"))
                    && self.task_actions_ready()
                {
                    self.invalidate_task_actions();
                    self.load(Job::TaskAction, "scheduledTasks.runNow", json!({"id":key}));
                }
                if let Some(thread) = task["threadId"].as_str()
                    && ui.button(tr("Open thread", "대화 열기")).clicked()
                {
                    self.settings.visible = false;
                    self.switch(s(task, "projectId").into(), thread.into());
                }
                if ui.button(tr("Edit", "편집")).clicked() {
                    let mut editor = task.clone();
                    editor.as_object_mut().unwrap().remove("webhook");
                    self.settings.tasks.editor = Some(editor);
                }
                if hook && !denied {
                    if let Some(url) = task["webhook"]["url"].as_str()
                        && ui
                            .button(tr("Copy URL", "URL 복사"))
                            .on_hover_text(
                                tr("This URL contains a secret token. Share it only with trusted senders.", "비밀 토큰이 포함됩니다. 신뢰하는 발신자에게만 전달하세요."),
                            )
                            .clicked()
                    {
                        ui.ctx().copy_text(url.to_string());
                    }
                    if ui.button(tr("Delivery history", "수신 기록")).clicked() {
                        self.settings.tasks.inspecting = Some(key.into());
                        self.settings.tasks.detail = Value::Null;
                        self.settings.tasks.deliveries = Value::Null;
                        self.refresh_tasks();
                    }
                    if clicked(ui, "rotate", true, tr("Rotate token", "토큰 교체")) && self.task_actions_ready() {
                        self.invalidate_task_actions();
                        self.settings.tasks.confirming_project = Some(project_id);
                        self.settings.tasks.rotating = Some(key.into());
                    }
                }
                if clicked(ui, "delete", true, tr("Delete", "삭제")) && self.task_actions_ready() {
                    self.invalidate_task_actions();
                    self.settings.tasks.confirming_project = Some(project_id);
                    self.settings.tasks.removing = Some(key.into());
                }
            })
        });
        if ready && self.settings.tasks.removing.as_deref() == Some(key) {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(
                    "Delete this task and its delivery history?",
                    "이 작업과 수신 기록을 삭제할까요?",
                ));
                if clicked(
                    ui,
                    "confirm-delete",
                    true,
                    tr("Confirm deletion", "삭제 확인"),
                ) && self.task_actions_ready()
                {
                    self.invalidate_task_actions();
                    self.load(Job::TaskAction, "scheduledTasks.delete", json!({"id":key}));
                }
                if ui.button(tr("Cancel", "취소")).clicked() {
                    self.settings.tasks.removing = None;
                }
            });
        }
        if self.settings.tasks.rotating.as_deref() == Some(key) {
            if !ready || !hook || denied {
                self.invalidate_task_actions();
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(
                    "Invalidate the current URL immediately?",
                    "기존 URL을 즉시 무효화할까요?",
                ));
                if clicked(
                    ui,
                    "confirm-rotation",
                    true,
                    tr("Confirm rotation", "교체 확인"),
                ) && self.task_actions_ready()
                {
                    self.invalidate_task_actions();
                    self.load(
                        Job::TaskAction,
                        "scheduledTasks.rotateWebhookToken",
                        json!({"id":key}),
                    );
                }
                if ui.button(tr("Cancel", "취소")).clicked() {
                    self.settings.tasks.rotating = None;
                }
            });
        }
    }

    fn delivery_screen(&mut self, ui: &mut Ui, key: &str) {
        ui.horizontal(|ui| {
            if button(ui, Icon::Back, tr("Scheduled tasks", "예약 작업"), false).clicked() {
                self.settings.tasks.inspecting = None;
            }
            ui.strong(tr("Webhook deliveries", "웹훅 수신 기록"));
            if button(ui, Icon::Refresh, "", false).clicked() {
                self.refresh_tasks();
            }
        });
        let rows = rows(&self.settings.tasks.deliveries, "deliveries").to_vec();
        if rows.is_empty() {
            caption(ui, tr("No deliveries to show.", "표시할 기록이 없습니다."));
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
                                tr("Signature verified", "서명 확인됨")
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
                        caption(ui, tr("Request body", "요청 본문"));
                        ui.monospace(s(detail, "body"));
                        if detail["bodyTruncated"] == true {
                            caption(
                                ui,
                                tr(
                                    "Part of the request body was omitted.",
                                    "본문의 일부가 생략되었습니다.",
                                ),
                            );
                        }
                        if let Some(text) = detail["renderedPrompt"].as_str() {
                            caption(ui, tr("Prompt for the agent", "전달할 메시지"));
                            ui.label(text);
                        }
                        egui::CollapsingHeader::new(tr("Request details", "요청 정보"))
                            .id_salt("요청 정보")
                            .show(ui, |ui| {
                                ui.monospace(s(detail, "query"));
                                ui.monospace(
                                    serde_json::to_string_pretty(&detail["headers"])
                                        .unwrap_or_default(),
                                );
                                ui.label(message!(
                                    "Missing fields  {}",
                                    "누락된 필드  {}",
                                    detail["missingFields"]
                                ));
                            });
                    });
                }
            });
        }
    }
}

#[cfg(test)]
mod save_tests;
