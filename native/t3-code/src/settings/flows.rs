use super::forms::{card, date};
use super::*;
use crate::locale::{message, tr};
use std::time::{Duration, Instant};

const EXAMPLE: &str = r#"const { workflow, title, ask, stop } = T3;

export default workflow("review", {
  version: 1,
  payload: Schema.Struct({ name: Schema.String }),
}, Effect.fn(function* (payload) {
  yield* title(payload.name);
  const answer = yield* ask("review", {
    title: payload.name + " 작업을 승인할까요?",
    choices: ["승인", { value: "보류", requireReason: true }],
  });
  if (Option.isNone(answer) || answer.value.choice !== "승인") {
    return yield* stop("보류");
  }
  return { approved: payload.name };
}));
"#;

// Confirmation is local to the exact editor and visit, not a reusable
// permission to delete whatever is in the input on the next frame.
#[derive(PartialEq)]
struct DeleteVisit {
    generation: u64,
    environment: String,
    project: String,
    root: String,
    thread: String,
    cwd: String,
    archived: bool,
    clock: (i64, u64),
}

#[derive(PartialEq)]
enum Target {
    Definition,
    Store,
}

struct Deletion {
    visit: DeleteVisit,
    target: Target,
    name: String,
    input: String,
}

fn delete_controls(
    ui: &mut Ui,
    pending: &mut Option<Deletion>,
    visit: DeleteVisit,
    target: Target,
    name: Option<&str>,
    input: &str,
    available: bool,
) -> Option<String> {
    let Some(name) = name else {
        *pending = None;
        return None;
    };
    let clicked = ui
        .add_enabled(available, egui::Button::new(tr("Delete", "삭제")))
        .clicked();
    if !available {
        *pending = None;
        return None;
    }
    if pending.as_ref().is_some_and(|p| {
        p.visit != visit || p.target != target || p.name != name || p.input != input
    }) {
        *pending = None;
    }
    if clicked {
        *pending = Some(Deletion {
            visit,
            target,
            name: name.into(),
            input: input.into(),
        });
        return None;
    }
    pending.as_ref()?;
    let label = match target {
        Target::Definition => tr("Delete permanently", "영구 삭제 확인"),
        Target::Store => tr("Confirm key deletion", "키 삭제 확인"),
    };
    if ui.button(label).clicked() {
        return pending.take().map(|p| p.name);
    }
    if ui.button(tr("Cancel", "취소")).clicked() {
        *pending = None;
    }
    None
}

#[derive(Default)]
pub struct Flows {
    section: usize,
    list: Value,
    detail: Value,
    selected: Option<String>,
    definitions: Value,
    hooks: Value,
    store: Value,
    store_key: String,
    store_value: String,
    deletion: Option<Deletion>,
    editing: bool,
    name: String,
    source: String,
    choice: String,
    question: String,
    reason: String,
    cancel: bool,
    workflow: String,
    payload: String,
    start_key: String,
    search: String,
    kind: String,
    result: Option<(&'static str, &'static str)>,
    refreshed: Option<Instant>,
}
impl Flows {
    pub fn page(&self) -> (usize, bool, bool) {
        (self.section, self.selected.is_some(), self.editing)
    }
}
fn status(s: &str) -> (&'static str, egui::Color32) {
    match s {
        "running" => (tr("Running", "실행 중"), accent()),
        "completed" => (tr("Completed", "완료"), success()),
        "paused" => (tr("Paused", "일시 정지"), error_color()),
        "skipped" => (tr("Skipped", "건너뜀"), muted()),
        "waiting" => (tr("Waiting", "대기 중"), accent()),
        "failed" => (tr("Failed", "실패"), error_color()),
        "cancelled" => (tr("Canceled", "취소됨"), muted()),
        _ => (tr("Stopped", "중지됨"), muted()),
    }
}
fn small_json(ui: &mut Ui, value: &Value) {
    if !value.is_null() {
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default());
        egui::ScrollArea::vertical()
            .id_salt(ui.next_auto_id())
            .max_height(122.)
            .show(ui, |ui| {
                ui.monospace(text);
            });
    }
}
fn edit_json(ui: &mut Ui, text: &mut String, lines: usize) -> Option<Value> {
    ui.add(
        egui::TextEdit::multiline(text)
            .code_editor()
            .desired_rows(lines)
            .desired_width(f32::INFINITY)
            .hint_text("JSON"),
    );
    match serde_json::from_str(text) {
        Ok(v) => Some(v),
        Err(e) => {
            if !text.trim().is_empty() {
                ui.colored_label(error_color(), e.to_string());
            }
            None
        }
    }
}

impl App {
    fn delete_visit(&self) -> DeleteVisit {
        DeleteVisit {
            generation: self.generation,
            environment: s(&self.config["environment"], "environmentId").into(),
            project: self.project.clone(),
            root: s(self.project_row(), "workspaceRoot").into(),
            thread: self.thread.clone(),
            cwd: self.cwd(),
            archived: self.archived,
            clock: self.jobs.provider_clock(),
        }
    }

    pub fn refresh_flows(&mut self, all: bool) {
        self.settings.flows.refreshed = Some(Instant::now());
        if !self.jobs.busy(Job::Flows) {
            self.load(Job::Flows, "workflows.subscribe", json!({}));
        }
        if let Some(key) = &self.settings.flows.selected
            && !self.jobs.busy(Job::FlowDetail)
        {
            self.load(Job::FlowDetail, "workflows.get", json!({"runId":key}));
        }
        if all {
            self.settings.flows.deletion = None;
            self.load(Job::Definitions, "workflows.getDefinition", json!({}));
            self.load(Job::FlowHooks, "workflows.hooks", json!({}));
            self.load(Job::FlowStore, "workflows.storeList", json!({}));
        }
    }

    pub fn receive_flows(&mut self, job: Job, data: Value) {
        let f = &mut self.settings.flows;
        match job {
            Job::Flows => {
                let changed = f.list["definition"]["revision"] != data["definition"]["revision"];
                f.list = data;
                if changed && f.section == 3 {
                    f.deletion = None;
                }
                if changed && !self.jobs.busy(Job::Definitions) {
                    self.load(Job::Definitions, "workflows.getDefinition", json!({}));
                }
            }
            Job::FlowDetail => {
                if data["run"]["runId"].as_str() == f.selected.as_deref() {
                    f.detail = data;
                }
            }
            Job::FlowAction => {
                f.cancel = false;
                f.choice.clear();
                f.question.clear();
                f.reason.clear();
                if let Some(key) = data["runId"].as_str() {
                    f.selected = Some(key.into());
                    f.detail = Value::Null;
                    f.section = 0;
                }
                self.refresh_flows(true);
            }
            Job::Definitions => {
                if f.section == 3 {
                    f.deletion = None;
                }
                f.definitions = data;
            }
            Job::DefinitionAction => {
                f.deletion = None;
                if rows(&data, "problems").is_empty() {
                    f.result = Some(("Changes applied.", "변경 사항을 적용했습니다."));
                    f.editing = false;
                } else {
                    f.result = Some((
                        "File saved. The previous definition stays in use until you fix the errors.",
                        "파일을 저장했습니다. 오류가 해결될 때까지 이전 정의로 실행합니다.",
                    ));
                }
                self.refresh_flows(true);
            }
            Job::FlowHooks => f.hooks = data,
            Job::FlowStore => {
                f.store = data;
                f.deletion = None;
            }
            _ => {}
        }
    }

    fn select_flow(&mut self, key: &str) {
        let f = &mut self.settings.flows;
        f.selected = Some(key.into());
        f.detail = Value::Null;
        f.choice.clear();
        f.reason.clear();
        f.question.clear();
        f.cancel = false;
        self.load(Job::FlowDetail, "workflows.get", json!({"runId":key}));
    }

    pub fn flows_screen(&mut self, ui: &mut Ui) {
        if self
            .settings
            .flows
            .refreshed
            .is_none_or(|last| last.elapsed() > Duration::from_secs(3))
        {
            self.refresh_flows(false);
        }
        let mut enabled = self.config["settings"]["workflowsEnabled"] == true;
        ui.horizontal_wrapped(|ui| {
            if managed_checkbox(
                ui,
                &self.config,
                "workflowsEnabled",
                &mut enabled,
                tr("Enable workflows", "워크플로 실행 허용"),
            ) {
                self.settings.flows.deletion = None;
                self.load(
                    Job::Settings,
                    "server.updateSettings",
                    json!({"patch":{"workflowsEnabled":enabled}}),
                );
            }
            if button(ui, Icon::Refresh, "", false)
                .on_hover_text(tr("Refresh", "새로 고침"))
                .clicked()
            {
                self.refresh_flows(true);
            }
            if !enabled {
                caption(
                    ui,
                    tr(
                        "Existing runs and triggers stay on hold until workflows are enabled.",
                        "기존 실행과 트리거는 활성화할 때까지 대기합니다.",
                    ),
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            let f = &mut self.settings.flows;
            let count = rows(&f.list, "questions").len()
                + rows(&f.list, "runs")
                    .iter()
                    .filter(|r| r["status"] == "paused")
                    .count();
            for (i, title) in [
                tr("All runs", "전체 실행").into(),
                message!("Needs you {count}", "확인 필요 {count}"),
                tr("Start", "시작").into(),
                tr("Definitions", "정의 파일").into(),
                tr("Store", "저장소").into(),
            ]
            .into_iter()
            .enumerate()
            {
                if ui.selectable_label(f.section == i, title).clicked() {
                    f.deletion = None;
                    f.section = i;
                    f.selected = None;
                    f.result = None;
                }
            }
        });
        ui.separator();
        if let Some(problem) = self.settings.flows.list["definition"]["problem"].as_str() {
            ui.colored_label(error_color(), problem);
        }
        match self.settings.flows.section {
            2 => self.flow_start(ui, enabled),
            3 => self.flow_definitions(ui),
            4 => self.flow_store(ui),
            _ if self.settings.flows.selected.is_some() => self.flow_detail(ui),
            _ => self.flow_list(ui),
        }
    }
    fn flow_start(&mut self, ui: &mut Ui, enabled: bool) {
        let f = &mut self.settings.flows;
        if rows(&f.list, "workflows").is_empty() {
            heading(
                ui,
                tr("No workflows registered", "등록된 워크플로가 없습니다"),
            );
            if ui
                .button(tr("Create an example definition", "예제로 정의 만들기"))
                .clicked()
            {
                f.section = 3;
                f.editing = true;
                f.name = "review.ts".into();
                f.source = EXAMPLE.into();
            }
            return;
        }
        heading(ui, tr("Choose a workflow", "실행할 워크플로"));
        for def in rows(&f.list, "workflows") {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_value(
                        &mut f.workflow,
                        s(def, "name").into(),
                        format!("{} · v{}", s(def, "name"), def["version"]),
                    )
                    .clicked()
                    && f.payload.is_empty()
                {
                    f.payload = if f.workflow == "review" {
                        r#"{"name":"코드 검토"}"#
                    } else {
                        "{}"
                    }
                    .into();
                }
                for t in rows(def, "triggers") {
                    chip(ui, t.as_str().unwrap_or_default(), accent());
                }
            });
        }
        if !f.workflow.is_empty() {
            caption(ui, tr("Payload", "입력값"));
            let payload = edit_json(ui, &mut f.payload, 3);
            let mut start = None;
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut f.start_key)
                        .hint_text(tr("Idempotency key (optional)", "중복 방지 키 · 선택 사항"))
                        .desired_width(278.),
                );
                if ui
                    .add_enabled(
                        enabled && payload.is_some() && !self.jobs.busy(Job::FlowAction),
                        egui::Button::new(tr("Start run", "실행 시작")),
                    )
                    .clicked()
                {
                    start =
                        Some(json!({"workflow":f.workflow,"payload":payload,"key":f.start_key}));
                }
            });
            if let Some(input) = start {
                self.load(Job::FlowAction, "workflows.start", input);
            }
        }
        for hook in rows(&self.settings.flows.hooks, "hooks") {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{}  /  {}", s(hook, "workflow"), s(hook, "name")));
                if let Some(url) = hook["url"].as_str() {
                    if ui.button(tr("Copy webhook URL", "웹훅 URL 복사")).clicked() {
                        ui.ctx().copy_text(url.to_owned());
                    }
                } else {
                    caption(
                        ui,
                        tr(
                            "Turn on the local listener in Scheduled tasks.",
                            "예약 작업에서 로컬 수신을 켜세요.",
                        ),
                    );
                }
            });
        }
    }

    fn flow_definitions(&mut self, ui: &mut Ui) {
        let visit = self.delete_visit();
        let f = &mut self.settings.flows;
        caption(ui, s(&f.definitions, "directory"));
        if let Some((en, ko)) = f.result {
            ui.label(tr(en, ko));
        }
        for problem in rows(&f.definitions, "problems") {
            ui.colored_label(
                error_color(),
                format!("{}  {}", s(problem, "file"), s(problem, "message")),
            );
        }
        if !f.editing {
            ui.horizontal_wrapped(|ui| {
                if f.definitions["single"] != true
                    && button(ui, Icon::Plus, tr("New definition", "새 정의"), false).clicked()
                {
                    f.name.clear();
                    f.source.clear();
                    f.editing = true;
                    f.deletion = None;
                    f.result = None;
                }
                if f.definitions["single"] != true
                    && ui
                        .button(tr("Open approval example", "승인 예제 열기"))
                        .clicked()
                {
                    f.name = "review.ts".into();
                    f.source = EXAMPLE.into();
                    f.editing = true;
                    f.deletion = None;
                    f.result = None;
                }
            });
            for file in rows(&f.definitions, "files") {
                ui.push_id(s(file, "name"), |ui| {
                    card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(s(file, "name")).clicked() {
                                f.name = s(file, "name").into();
                                f.source = s(file, "source").into();
                                f.editing = true;
                                f.deletion = None;
                                f.result = None;
                            }
                            for name in rows(file, "workflows") {
                                chip(ui, name.as_str().unwrap_or_default(), accent());
                            }
                        });
                    })
                });
            }
            return;
        }
        let mut action = None;
        let mut delete = None;
        let busy = self.jobs.busy(Job::DefinitionAction);
        let loading = self.jobs.busy(Job::Definitions);
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut f.name)
                    .hint_text("review.ts")
                    .desired_width(203.),
            );
            if ui
                .add_enabled(
                    !busy && !f.name.trim().is_empty(),
                    egui::Button::new(tr("Save file", "파일 저장")),
                )
                .clicked()
            {
                action = Some((
                    "workflows.saveDefinition",
                    json!({"name":f.name,"source":f.source}),
                ));
            }
            if ui.button(tr("Back to the list", "목록으로")).clicked() {
                f.editing = false;
            }
            let exists = f.editing
                && rows(&f.definitions, "files")
                    .iter()
                    .filter(|file| file["name"] == f.name)
                    .count()
                    == 1;
            delete = delete_controls(
                ui,
                &mut f.deletion,
                visit,
                Target::Definition,
                exists.then_some(&f.name),
                &f.source,
                !busy && !loading && action.is_none(),
            );
        });
        caption(
            ui,
            tr(
                "Triggers become active after you save. Only use code you trust.",
                "정의에 포함된 트리거는 저장 후 활성화됩니다. 신뢰하는 코드만 사용하세요.",
            ),
        );
        // The source editor receives events after the toolbar in this frame.
        if ui
            .add(
                egui::TextEdit::multiline(&mut f.source)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(17),
            )
            .changed()
        {
            f.deletion = None;
        } else if let Some(name) = delete {
            action = Some(("workflows.deleteDefinition", json!({"name":name})));
        }
        if let Some((method, input)) = action {
            self.load(Job::DefinitionAction, method, input);
        }
    }

    fn flow_store(&mut self, ui: &mut Ui) {
        let visit = self.delete_visit();
        let busy = self.jobs.busy(Job::FlowStore);
        let f = &mut self.settings.flows;
        heading(ui, tr("Shared values", "공유 값"));
        if let Some(values) = f.store.as_object() {
            ui.horizontal_wrapped(|ui| {
                for (key, v) in values {
                    if ui.selectable_label(f.store_key == *key, key).clicked() {
                        f.store_key = key.clone();
                        f.store_value = serde_json::to_string_pretty(v).unwrap_or_default();
                        f.deletion = None;
                    }
                }
            });
        }
        ui.add(egui::TextEdit::singleline(&mut f.store_key).hint_text(tr("Store key", "저장 키")));
        let value = edit_json(ui, &mut f.store_value, 6);
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !f.store_key.is_empty() && value.is_some(),
                    egui::Button::new(tr("Save value", "값 저장")),
                )
                .clicked()
            {
                action = Some((
                    "workflows.storeSet",
                    json!({"key":f.store_key,"value":value}),
                ));
            }
            let exists = f.store.get(&f.store_key).is_some();
            if let Some(key) = delete_controls(
                ui,
                &mut f.deletion,
                visit,
                Target::Store,
                exists.then_some(&f.store_key),
                &f.store_value,
                !busy && action.is_none(),
            ) {
                action = Some(("workflows.storeDelete", json!({"key":key})));
            }
        });
        if let Some((method, input)) = action {
            self.load(Job::FlowStore, method, input);
        }
    }

    fn flow_list(&mut self, ui: &mut Ui) {
        let f = &mut self.settings.flows;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut f.search)
                    .hint_text(tr(
                        "Search workflows, run titles or tags",
                        "워크플로, 실행 제목, 태그 검색",
                    ))
                    .desired_width(272.),
            );
            if f.section == 1 {
                egui::ComboBox::from_id_salt("question-kind")
                    .selected_text(if f.kind.is_empty() {
                        tr("All kinds", "모든 질문")
                    } else {
                        &f.kind
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut f.kind,
                            String::new(),
                            tr("All kinds", "모든 질문"),
                        );
                        for definition in rows(&f.list, "workflows") {
                            for kind in rows(definition, "asks") {
                                ui.selectable_value(
                                    &mut f.kind,
                                    s(kind, "kind").into(),
                                    s(kind, "label"),
                                );
                            }
                        }
                    });
            }
        });
        let search = f.search.to_lowercase();
        let items = rows(&f.list, "runs")
            .iter()
            .filter(|run| {
                let needs = run["status"] == "paused" && f.kind.is_empty()
                    || rows(&f.list, "questions").iter().any(|q| {
                        q["runId"] == run["runId"] && (f.kind.is_empty() || q["kind"] == f.kind)
                    });
                (f.section == 0 || needs)
                    && (search.is_empty()
                        || ["title", "workflow", "tags", "subject"]
                            .iter()
                            .any(|k| run[k].to_string().to_lowercase().contains(&search)))
            })
            .cloned()
            .collect::<Vec<_>>();
        if items.is_empty() {
            card(ui, |ui| {
                ui.strong(if f.section == 1 {
                    tr(
                        "No runs need your attention",
                        "확인이 필요한 실행이 없습니다",
                    )
                } else {
                    tr("No matching runs", "해당하는 실행이 없습니다")
                });
                if ui.button(tr("Start a workflow", "워크플로 시작")).clicked() {
                    f.section = 2;
                }
            });
            return;
        }
        for run in items {
            let key = s(&run, "runId");
            ui.push_id(key, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let (label, color) = status(s(&run, "status"));
                        chip(ui, label, color);
                        if ui.link(s(&run, "title")).clicked() {
                            self.select_flow(key);
                        }
                        caption(
                            ui,
                            &format!(
                                "{} · v{}      {}",
                                s(&run, "workflow"),
                                run["version"],
                                date(&run["startedAt"])
                            ),
                        );
                        if run["retired"] == true {
                            chip(ui, tr("Version unavailable", "버전 없음"), error_color());
                        }
                        for t in rows(&run, "tags") {
                            chip(ui, t.as_str().unwrap_or(""), muted());
                        }
                    });
                    if run["progress"].is_object() {
                        let p = &run["progress"];
                        caption(
                            ui,
                            &message!(
                                "Completed: {}  ·  Failed: {}     {}    {}",
                                "완료 {}  ·  실패 {}     {}    {}",
                                p["done"],
                                p["failed"],
                                s(&p["step"], "name"),
                                s(&run, "detail")
                            ),
                        );
                    }
                    for question in rows(&self.settings.flows.list, "questions")
                        .iter()
                        .filter(|q| q["runId"] == key)
                    {
                        ui.strong(s(&question["request"], "title"));
                    }
                })
            });
        }
    }

    fn flow_detail(&mut self, ui: &mut Ui) {
        if button(ui, Icon::Back, tr("Back to the list", "실행 목록"), false).clicked() {
            self.settings.flows.selected = None;
            return;
        }
        let detail = self.settings.flows.detail.clone();
        if detail.is_null() {
            ui.spinner();
            return;
        }
        let run = &detail["run"];
        let key = s(run, "runId");
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.heading(s(run, "title"));
            let (label, color) = status(s(run, "status"));
            chip(ui, label, color);
            if run["status"] == "paused" && ui.button(tr("Resume", "다시 시도")).clicked() {
                action = Some(("workflows.resume", json!({"runId":key})));
            }
            if run["endedAt"].is_null() && ui.button(tr("Cancel run", "실행 취소")).clicked() {
                self.settings.flows.cancel = true;
            }
            if self.settings.flows.cancel {
                if ui
                    .button(tr(
                        "Stop this run and all child runs",
                        "하위 실행도 모두 중지",
                    ))
                    .clicked()
                {
                    action = Some(("workflows.cancel", json!({"runId":key})));
                }
                if ui.button(tr("Keep running", "계속 실행")).clicked() {
                    self.settings.flows.cancel = false;
                }
            }
        });
        if let Some(text) = run["detail"].as_str() {
            ui.label(text);
        }
        if run["resumesAt"].is_string() {
            caption(
                ui,
                &message!("Next attempt  {}", "다음 시도  {}", date(&run["resumesAt"])),
            );
        }
        for q in rows(&detail, "questions") {
            ui.push_id(s(q,"name"),|ui|card(ui,|ui|{
                let request=&q["request"];
                ui.strong(s(request,"title"));
                small_json(ui,&request["data"]);
                for link in rows(request,"links"){
                    if s(link,"url").starts_with("https://"){ui.hyperlink_to(s(link,"label"),s(link,"url"));}
                }
                let f=&mut self.settings.flows;
                let mut reason=false;
                for (i,c) in rows(request,"choices").iter().enumerate(){
                    let choice=c.as_str().unwrap_or_else(||s(c,"value"));
                    let active=q["name"]==f.question&&f.choice==choice;
                    if ui.selectable_label(active,format!("{}  {choice}",i+1)).clicked(){
                        f.question=s(q,"name").into();f.choice=choice.into();f.reason.clear();
                    }
                    if active{reason=c["requireReason"]==true;}
                    if c["description"].is_string(){caption(ui,s(c,"description"));}
                }
                if q["name"]==f.question{
                    ui.add(egui::TextEdit::singleline(&mut f.reason).desired_width(330.).hint_text(if reason{tr("Enter a reason", "사유를 입력하세요")}else{tr("Reason (optional)", "사유 · 선택 사항")}));
                }
                ui.horizontal(|ui|{
                    let valid=q["name"]==f.question&&(!reason||!f.reason.trim().is_empty());
                    if ui.add_enabled(valid&&!self.jobs.busy(Job::FlowAction),egui::Button::new(tr("Submit answer", "답변 제출"))).clicked(){
                        action=Some(("workflows.answer",json!({"runId":key,"name":q["name"],"choice":f.choice,"reason":f.reason})));
                    }
                    if ui.button(tr("Withdraw question", "질문 철회")).clicked(){action=Some(("workflows.withdraw",json!({"runId":key,"name":q["name"]})));}
                });
            }));
        }
        heading(ui, tr("Steps", "실행 단계"));
        for step in rows(&detail, "steps") {
            ui.push_id(s(step, "name"), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (text, color) = status(s(step, "status"));
                    chip(ui, text, color);
                    ui.strong(s(step, "name"));
                    caption(
                        ui,
                        &message!(
                            "{}  ·  Attempts: {}  ·  {}",
                            "{}  ·  {}회  ·  {}",
                            s(step, "kind"),
                            step["attempts"],
                            date(&step["startedAt"])
                        ),
                    );
                    if let Some(thread) = step["threadId"].as_str()
                        && ui.button(tr("Open thread", "대화 열기")).clicked()
                    {
                        if let Some(t) = rows(&self.shell, "threads")
                            .iter()
                            .find(|t| t["id"] == thread)
                        {
                            self.settings.visible = false;
                            self.switch(s(t, "projectId").into(), thread.into());
                        } else {
                            self.error = Some(
                                tr(
                                    "The agent thread is not in the current project list.",
                                    "현재 프로젝트 목록에 에이전트 대화가 없습니다.",
                                )
                                .into(),
                            );
                        }
                    }
                });
                if !step["result"].is_null() {
                    // Keep the existing fold open across a language switch.
                    egui::CollapsingHeader::new(tr("Step result", "단계 결과"))
                        .id_salt("단계 결과")
                        .show(ui, |ui| small_json(ui, &step["result"]));
                }
                if let Some(detail) = step["detail"].as_str() {
                    caption(ui, detail);
                }
                if step["kind"] == "wait" && step["status"] == "running" {
                    let payload = edit_json(ui, &mut self.settings.flows.payload, 2);
                    if ui
                        .add_enabled(
                            payload.is_some(),
                            egui::Button::new(tr("Send signal", "신호 보내기")),
                        )
                        .clicked()
                    {
                        action = Some((
                            "workflows.signal",
                            json!({"runId":key,"wait":step["name"],"value":payload}),
                        ));
                    }
                }
            });
        }
        for child in rows(&detail, "children") {
            if ui
                .link(message!(
                    "Child run  {}",
                    "하위 실행  {}",
                    s(child, "title")
                ))
                .clicked()
            {
                self.select_flow(s(child, "runId"));
            }
        }
        if !run["result"].is_null() {
            heading(ui, tr("Final result", "최종 결과"));
            small_json(ui, &run["result"]);
        }
        if let Some((method, input)) = action {
            self.load(Job::FlowAction, method, input);
        }
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub fn test_flow_form(&mut self) {
        let f = &mut self.settings.flows;
        f.section = 3;
        f.name = "review.ts".into();
        f.source = EXAMPLE.into();
        f.editing = true;
    }
}

#[cfg(test)]
mod delete_tests;
