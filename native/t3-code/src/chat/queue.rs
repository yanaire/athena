use super::*;

#[derive(Default)]
pub struct Queue {
    editing: Option<(String, String)>,
    pub(super) fresh: bool,
    dispatch: Option<(&'static str, String)>,
}

impl Queue {
    pub fn reset_dispatch(&mut self) {
        self.fresh = false;
        self.dispatch = None;
    }
}

impl App {
    pub(super) fn delivery_mode(&self, running: bool) -> Value {
        if running {
            if let Some((choice, run)) = &self.queue.dispatch
                && (!self.queue.fresh || *choice != "steer_active")
            {
                return json!({"type":choice,"targetRunId":run});
            }
            json!({"type":"queue_after_active"})
        } else {
            json!({"type":"start_immediately"})
        }
    }

    fn steerable(&self, active: &Value) -> bool {
        active["status"] == "running"
            && rows(&self.config, "providers")
                .iter()
                .any(|p| p["instanceId"] == active["providerInstanceId"] && p["driver"] == "codex")
    }

    pub(super) fn dispatch_options(&mut self, ui: &mut Ui, running: bool) {
        let current = rows(&self.detail, "runs")
            .iter()
            .find(|r| r["status"] == "running")
            .cloned();
        let current = current.as_ref();
        if self
            .queue
            .dispatch
            .as_ref()
            .is_some_and(|(_, key)| current.is_none_or(|r| r["id"] != *key))
        {
            self.queue.dispatch = None;
        }
        let label = match self.queue.dispatch {
            Some(("steer_active", _)) => "지시",
            Some(("restart_active", _)) => "교체",
            _ if self.queue.fresh => "새 문맥",
            _ if running => "대기",
            _ => "⋯",
        };
        ui.menu_button(label, |ui| {
            if let Some(run) = current {
                let target = s(run, "id");
                if ui
                    .selectable_label(self.queue.dispatch.is_none(), "다음 순서에 실행")
                    .clicked()
                {
                    self.queue.dispatch = None;
                    ui.close();
                }
                if self.steerable(run)
                    && run["modelSelection"] == self.selection()
                    && ui
                        .selectable_label(label == "지시", "현재 작업에 추가 지시")
                        .clicked()
                {
                    self.queue.dispatch = Some(("steer_active", target.into()));
                    self.queue.fresh = false;
                    ui.close();
                }
                if ui
                    .selectable_label(label == "교체", "현재 작업을 중지하고 새 요청 실행")
                    .clicked()
                {
                    self.queue.dispatch = Some(("restart_active", target.into()));
                    ui.close();
                }
                ui.separator();
            }
            if ui
                .checkbox(&mut self.queue.fresh, "이전 대화 없이 새 컨텍스트로 전송")
                .changed()
                && self.queue.fresh
                && label == "지시"
            {
                self.queue.dispatch = None;
            }
            if ui.button("작성 중인 메시지 보관 / 복원").clicked() {
                self.stash();
                ui.close();
            }
            if ui.button("제공자 설정").clicked() {
                self.open_settings(2);
                ui.close();
            }
            if !running
                && self.sending.is_none()
                && home::idle(&self.detail)
                && let Some(action) = home::quick_start(ui)
            {
                match action {
                    home::Start::Draft(prompt) => {
                        self.draft.text.push_str(prompt);
                        self.focus = true;
                    }
                    home::Start::Terminal => self.toggle_panel(Panel::Terminal),
                }
                ui.close();
            }
        })
        .response
        .on_hover_text("전송 방식 및 빠른 시작");
    }

    pub(super) fn queue_list(&mut self, ui: &mut Ui) {
        let pending = rows(&self.detail, "runs")
            .iter()
            .filter(|run| {
                run["status"] == "queued"
                    || run["queueHeld"] == true && run["completedAt"].is_null()
            })
            .collect::<Vec<_>>();
        if pending.is_empty() {
            self.queue.editing = None;
            return;
        }
        let current = rows(&self.detail, "runs")
            .iter()
            .find(|r| r["status"] == "running");
        let current = current.filter(|r| self.steerable(r));
        let held = pending.iter().any(|r| r["queueHeld"] == true);
        let mut command = None;
        ui.horizontal(|ui| {
            caption(ui, &format!("대기열 · {}개", pending.len()));
            if held && ui.small_button("보류한 작업 재개").clicked() {
                command = Some(json!({"type":"queue.resume"}));
            }
        });
        egui::ScrollArea::vertical().max_height(120.).id_salt("queue").show(ui,|ui|{
            for (n,r) in pending.iter().enumerate(){
                let run=s(r,"id");
                let Some(msg)=rows(&self.detail,"messages").iter().find(|m|m["id"]==r["userMessageId"])else{continue;};
                ui.push_id(run,|ui|{
                    if let Some((key,text))=&mut self.queue.editing&&key==run{
                        ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(2));
                        ui.horizontal(|ui|{
                            if ui.add_enabled(!text.trim().is_empty()||!rows(msg,"attachments").is_empty(),egui::Button::new("수정 저장")).clicked(){
                                command=Some(json!({"type":"queued-run.edit","runId":run,"text":text}));
                            }
                            if ui.button("닫기").clicked(){*key=String::new();}
                        });
                        return;
                    }
                    ui.horizontal(|ui|{
                        if r["queueHeld"]==true{chip(ui,"보류",muted());}
                        let text=s(msg,"text");
                        let preview=if text.is_empty(){"첨부 파일"}else{text};
                        let width=(ui.available_width()-64.).max(80.);
                        ui.add_sized([width,22.],egui::Label::new(preview).truncate()).on_hover_text(text);
                        ui.menu_button("⋯",|ui|{
                            if msg["context"]["guest"].is_null()&&ui.button("수정").clicked(){self.queue.editing=Some((run.to_owned(),text.to_owned()));ui.close();}
                            if let Some(active)=current&&active["modelSelection"]==r["modelSelection"]&&r["freshContext"]!=true&&
                                ui.button("현재 작업에 추가 지시").clicked(){
                                command=Some(json!({"type":"queued-message.promote-to-steer","queuedRunId":run,"targetRunId":active["id"]}));ui.close();
                            }
                            if ui.button("먼저 실행").clicked(){
                                command=Some(json!({"type":"queued-run.start","runId":run}));ui.close();
                            }
                            if n>0&&ui.button("위로 이동").clicked(){
                                command=Some(json!({"type":"queued-run.reorder","runId":run,"beforeRunId":pending[n-1]["id"]}));ui.close();
                            }
                            if n+1<pending.len()&&ui.button("아래로 이동").clicked(){
                                command=Some(json!({"type":"queued-run.reorder","runId":run,"beforeRunId":pending.get(n+2).map(|v|&v["id"])}));ui.close();
                            }
                            if ui.button("대기 취소").clicked(){command=Some(json!({"type":"queued-run.cancel","runId":run}));ui.close();}
                        });
                    });
                });
            }
        });
        ui.separator();
        if let Some(input) = command {
            self.queue.editing = None;
            self.command(Job::Mutate, input);
        }
    }
}
