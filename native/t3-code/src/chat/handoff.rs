use super::*;
use crate::locale::{message, tr};

#[derive(Default)]
pub struct MoveDialog {
    request: Value,
    options: Value,
    environment: String,
    project: String,
    adopt: bool,
    error: String,
}

impl App {
    pub(crate) fn handoff_menu(&mut self, ui: &mut Ui) {
        let t = &self.detail["thread"];
        if t["handoff"]["state"] == "departed" {
            if ui
                .button(tr("Open moved thread", "이동한 대화 열기"))
                .clicked()
            {
                let moved = t["handoff"].clone();
                self.open_peer_thread(&moved);
                ui.close();
            }
            return;
        }
        if self.thread.starts_with("thread:import:")
            && t["linkOrigin"].is_object()
            && t["linkOrigin"]["adopted"] != true
            && ui
                .button(tr("Take over on this machine", "이 환경에서 대화 인수"))
                .clicked()
        {
            self.moving = Some(MoveDialog {
                adopt: true,
                ..Default::default()
            });
            ui.close();
            return;
        }
        if self.config["settings"]["linkedEnvironmentsEnabled"] == true
            && !matches!(s(&t["handoff"], "state"), "pending" | "departing")
            && ui
                .button(tr("Continue on another machine…", "다른 환경으로 이동…"))
                .clicked()
        {
            self.prepare_move(Value::Null);
            ui.close();
        }
    }
    pub(crate) fn prepare_move(&mut self, request: Value) {
        if self.tools.dirty() {
            self.error = Some(
                tr(
                    "Save your file edits first.",
                    "편집 중인 파일을 먼저 저장해 주세요.",
                )
                .into(),
            );
            return;
        }
        self.moving = Some(MoveDialog {
            environment: s(&request, "environmentId").into(),
            request,
            ..Default::default()
        });
        self.load(
            Job::MoveOptions,
            "threadHandoff.options",
            json!({"threadId":self.thread}),
        );
    }
    pub(crate) fn receive_move(&mut self, job: Job, result: Result<Value, String>) {
        match result {
            Ok(data) if job == Job::MoveOptions => {
                if let Some(dialog) = &mut self.moving {
                    let dest = rows(&data, "options")
                        .iter()
                        .find(|v| v["environmentId"] == dialog.environment);
                    if let Some(row) = dest {
                        dialog.project = s(row, "projectId").into();
                        if dialog.project.is_empty()
                            && rows(row, "projectChoices")
                                .iter()
                                .any(|v| v["id"] == dialog.request["projectId"])
                        {
                            dialog.project = s(&dialog.request, "projectId").to_owned();
                        }
                    }
                    dialog.options = data;
                }
            }
            Ok(_) => {
                self.moving = None;
                self.pending_sync = true;
            }
            Err(error) => {
                if let Some(dialog) = &mut self.moving {
                    dialog.error = error;
                } else {
                    self.error = Some(error);
                }
            }
        }
    }
    pub(crate) fn handoff_dialog(&mut self, ctx: &egui::Context) {
        let Some(view) = &mut self.moving else {
            return;
        };
        let busy = self.jobs.busy(Job::Handoff) || self.jobs.busy(Job::MoveOptions);
        let mut command = None;
        let mut dismiss = false;
        let sheet=egui::Modal::new(egui::Id::new("move-thread")).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-62.).clamp(245.,500.));
            ui.heading(if view.adopt{tr("Take over on this machine", "이 환경에서 대화 인수")}else{tr("Continue on another machine", "다른 환경으로 대화 이동")});
            if !view.error.is_empty(){ui.colored_label(error_color(),&view.error);}
            if view.adopt{
                ui.label(tr("Taking over lifts the connection restrictions on this thread. Review the messages and files received from the other machine first.", "이 대화에 적용되던 연결 권한 제한을 해제합니다. 다른 환경에서 가져온 메시지와 파일을 먼저 확인하세요."));
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled_ui(!busy,|ui|primary(ui,Icon::Check,tr("Take over", "대화 인수"))).inner.clicked(){
                        command=Some(("threadHandoff.adopt",json!({"threadId":self.thread})));
                    }
                    dismiss=ui.button(tr("Cancel", "취소")).clicked();
                });
                return;
            }
            ui.label(tr("Recent messages and uncommitted files will transfer to a new workspace on the other machine. A read-only copy of this thread will stay here.", "최근 대화 내용과 Git에 커밋하지 않은 파일을 전송합니다. 대상 환경은 새 작업 폴더에서 대화를 이어가고 이곳에는 읽기 전용 기록이 남습니다."));
            caption(ui,tr("Attachments and files ignored by Git are excluded. Check that the files you send don’t contain secrets.", "첨부 파일과 Git에서 무시하는 파일은 제외됩니다. 전송할 파일에 비밀 정보가 없는지 확인하세요."));
            if let Some(prompt)=view.request["continuationPrompt"].as_str(){
                ui.strong(tr("Message to send on arrival", "도착 후 보낼 메시지"));ui.label(prompt);
            }
            if busy{ui.spinner();}
            else if rows(&view.options,"options").is_empty(){caption(ui,tr("No machines connected. Add one in Settings under Connections.", "연결된 환경이 없습니다. 설정의 연결 화면에서 먼저 환경을 추가하세요."));}
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height()*0.37).max(128.)).show(ui,|ui|{
                for row in rows(&view.options,"options"){
                    let id=s(row,"environmentId");
                    let choices=rows(row,"projectChoices");
                    let enabled=row["projectId"].is_string()||!choices.is_empty();
                    ui.add_enabled_ui(enabled,|ui|{
                        let label=format!("{}  ·  {}",s(row,"label"),id.chars().take(12).collect::<String>());
                        if ui.radio(view.environment==id,label).clicked(){
                            view.environment=id.to_string();view.project=s(row,"projectId").into();
                        }
                    });
                    ui.indent(id,|ui|{
                        if !enabled{caption(ui,s(row,"reason"));}
                        else if row["projectId"].is_string(){caption(ui,tr("Project with the same repository", "같은 저장소가 있는 프로젝트"));}
                        else if view.environment==id{
                            caption(ui,tr("Choose a destination project", "대상 프로젝트 선택"));
                            for option in choices{
                                let label=format!("{} · {}",s(option,"title"),s(option,"workspaceRoot"));
                                ui.radio_value(&mut view.project,s(option,"id").into(),label);
                            }
                        }
                    });
                }
            });
            let can_move=!busy&&rows(&view.options,"options").iter().any(|v|v["environmentId"]==view.environment&&
                (v["projectId"]==view.project||rows(v,"projectChoices").iter().any(|p|p["id"]==view.project)));
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled_ui(can_move,|ui|primary(ui,Icon::Arrow,tr("Move and continue", "이동하고 이어서 실행"))).inner.clicked(){
                    let mut data=json!({"threadId":self.thread,"environmentId":view.environment,"projectId":view.project});
                    if let Some(item)=view.request.get("id"){data["turnItemId"]=item.clone();}
                    command=Some(("threadHandoff.start",data));
                }
                if !self.jobs.busy(Job::Handoff)&&ui.button(tr("Close", "닫기")).clicked(){dismiss=true;}
            });
        });
        if let Some((method, data)) = command {
            view.error.clear();
            self.load(Job::Handoff, method, data);
        } else if !self.jobs.busy(Job::Handoff) && (dismiss || sheet.should_close()) {
            self.moving = None;
        }
    }
    pub(super) fn move_status(&mut self, ui: &mut Ui) -> bool {
        let moved = self.detail["thread"]["handoff"].clone();
        let state = s(&moved, "state");
        let label = s(&moved, "label");
        let mut closed = false;
        match state {
            "departed" => {
                closed = true;
                card().show(ui, |ui| {
                    ui.strong(message!(
                        "Continues on {label}",
                        "‘{label}’ 환경으로 이동한 대화입니다."
                    ));
                    if primary(ui, Icon::Chat, tr("Open moved thread", "이동한 대화 열기"))
                        .clicked()
                    {
                        self.open_peer_thread(&moved);
                    }
                });
            }
            "departing" => {
                closed = true;
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    if moved["confirmingImport"] == true {
                        ui.label(message!(
                            "Checking whether the thread arrived on {label}…",
                            "‘{label}’ 환경에 대화가 도착했는지 확인 중…"
                        ));
                    } else {
                        ui.label(message!(
                            "Moving to {label}…",
                            "‘{label}’ 환경으로 이동 중…"
                        ));
                    }
                });
            }
            "pending" => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(message!(
                        "This thread will move to {label} when the current turn finishes.",
                        "작업이 끝나면 ‘{label}’ 환경으로 이동합니다."
                    ));
                    if ui.button(tr("Cancel move", "이동 취소")).clicked() {
                        self.load(
                            Job::Handoff,
                            "threadHandoff.cancel",
                            json!({"threadId":self.thread}),
                        );
                    }
                });
            }
            "failed" => {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        error_color(),
                        message!("Move failed · {}", "이동 실패 · {}", s(&moved, "lastError")),
                    );
                    if ui.button(tr("Retry", "다시 시도")).clicked() {
                        self.prepare_move(Value::Null);
                    }
                });
            }
            _ => {}
        }
        closed
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn smoke_handoff(&mut self) {
        self.settings.visible = false;
        self.moving = Some(MoveDialog {
            environment: "peer-cloud".into(),
            project: "p".into(),
            options: json!({"options":[
                {"environmentId":"peer-cloud","label":"개발 서버","projectId":"p","reason":null},
                {"environmentId":"peer-laptop","label":"노트북","projectId":null,"reason":"읽기 전용"}
            ]}),
            ..Default::default()
        });
    }
}
