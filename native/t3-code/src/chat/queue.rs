use super::*;

mod preview;
mod shortcut;

#[derive(Default)]
pub struct Queue {
    shortcut: shortcut::EditShortcut,
    editing: Option<(String, String)>,
    pub(super) fresh: bool,
    dispatch: Option<(&'static str, String)>,
}

impl Queue {
    pub(crate) fn targets_active(&self) -> bool {
        self.dispatch.is_some()
    }

    pub(crate) fn has_local_input(&self) -> bool {
        // Close clears the run id. An emptied editor still owns an edit.
        self.fresh
            || self.dispatch.is_some()
            || self.editing.as_ref().is_some_and(|(id, _)| !id.is_empty())
    }

    #[cfg(any(test, feature = "athena-preview"))]
    pub(crate) fn can_append_example(&self) -> bool {
        self.editing.is_none() && self.dispatch.is_none()
    }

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
        let steering = matches!(self.queue.dispatch, Some(("steer_active", _)));
        let replacing = matches!(self.queue.dispatch, Some(("restart_active", _)));
        let label = match self.queue.dispatch {
            Some(("steer_active", _)) => crate::locale::tr("Steer", "지시"),
            Some(("restart_active", _)) => crate::locale::tr("Replace", "교체"),
            _ if self.queue.fresh => crate::locale::tr("Fresh context", "새 문맥"),
            _ if running => crate::locale::tr("Queue", "대기"),
            _ => "⋯",
        };
        // Keep the menu anchor, padding and focus ring. Only drop the
        // resting overflow frame while the composer is unobstructed.
        let button = egui::Button::new(RichText::new(label).color(muted())).frame_when_inactive(
            label != "⋯" || !ui.is_enabled() || egui::Popup::is_any_open(ui.ctx()),
        );
        let menu = egui::containers::menu::MenuButton::from_button(button);
        let (trigger, _) = menu.ui(ui, |ui| {
            self.permission_section(ui);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                self.model_options(ui);
                if ui
                    .toggle_value(&mut self.plan, crate::locale::tr("Plan", "계획"))
                    .changed()
                {
                    let mode = if self.plan { "plan" } else { "default" };
                    self.command(
                        Job::Mutate,
                        json!({"type":"thread.interaction-mode.set","interactionMode":mode}),
                    );
                }
            });
            if ui
                .button(crate::locale::tr(
                    "MCP servers and skills",
                    "MCP 서버와 스킬",
                ))
                .clicked()
            {
                self.open_agent_tools();
                ui.close();
            }
            if ui
                .button(crate::locale::tr(
                    "Workspace and branches",
                    "작업 폴더 및 브랜치",
                ))
                .clicked()
            {
                self.show_branches();
                ui.close();
            }
            #[cfg(any(test, feature = "athena-preview"))]
            if ui
                .add_enabled(
                    !self.tools.dirty(),
                    egui::Button::new(crate::locale::tr("Athena · Preview", "아테나 · 미리보기")),
                )
                .clicked()
            {
                self.toggle_panel(Panel::AthenaPreview);
                ui.close();
            }
            ui.separator();
            if let Some(run) = current {
                let target = s(run, "id");
                if ui
                    .selectable_label(
                        self.queue.dispatch.is_none(),
                        crate::locale::tr("Queue next", "다음 순서에 실행"),
                    )
                    .clicked()
                {
                    self.queue.dispatch = None;
                    ui.close();
                }
                if self.steerable(run)
                    && run["modelSelection"] == self.selection()
                    && ui
                        .selectable_label(
                            steering,
                            crate::locale::tr("Steer the current task", "현재 작업에 추가 지시"),
                        )
                        .clicked()
                {
                    self.queue.dispatch = Some(("steer_active", target.into()));
                    self.queue.fresh = false;
                    ui.close();
                }
                if ui
                    .selectable_label(
                        replacing,
                        crate::locale::tr(
                            "Stop this task and run a new request",
                            "현재 작업을 중지하고 새 요청 실행",
                        ),
                    )
                    .clicked()
                {
                    self.queue.dispatch = Some(("restart_active", target.into()));
                    ui.close();
                }
                ui.separator();
            }
            if ui
                .checkbox(
                    &mut self.queue.fresh,
                    crate::locale::tr(
                        "Send with fresh context",
                        "이전 대화 없이 새 컨텍스트로 전송",
                    ),
                )
                .changed()
                && self.queue.fresh
                && steering
            {
                self.queue.dispatch = None;
            }
            if ui
                .button(crate::locale::tr(
                    "Stash or restore a draft",
                    "작성 중인 메시지 보관 / 복원",
                ))
                .clicked()
            {
                self.stash();
                ui.close();
            }
            if ui
                .button(crate::locale::tr("Provider settings", "제공자 설정"))
                .clicked()
            {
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
        });
        let trigger = trigger.on_hover_text(crate::locale::tr(
            "Permissions, reasoning, plan, tools and delivery",
            "권한 · 추론 수준 · 계획 · 도구 · 전송 방식",
        ));
        self.permission_popup(&trigger, crate::commands::PermissionAnchor::Queue);
    }

    pub(super) fn queue_list(&mut self, ui: &mut Ui) {
        let focus_latest = self.begin_queue_frame(ui.ctx());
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
        let owner = self.queue_edit_owner();
        let mut tail = shortcut::Tail::default();
        let current = rows(&self.detail, "runs")
            .iter()
            .find(|r| r["status"] == "running");
        let current = current.filter(|r| self.steerable(r));
        let held = pending.iter().any(|r| r["queueHeld"] == true);
        let mut command = None;
        ui.horizontal(|ui| {
            caption(
                ui,
                &crate::locale::message!("Queue · {}", "대기열 · {}개", pending.len()),
            );
            if held
                && ui
                    .small_button(crate::locale::tr("Resume held queue", "보류한 작업 재개"))
                    .clicked()
            {
                command = Some(json!({"type":"queue.resume"}));
            }
        });
        egui::ScrollArea::vertical().max_height(120.).id_salt("queue").show(ui,|ui|{
            for (n,r) in pending.iter().enumerate(){
                let run=s(r,"id");
                let msg=rows(&self.detail,"messages").iter().find(|m|m["id"]==r["userMessageId"]);
                if owner.is_some(){tail.observe(r,msg);}
                let Some(msg)=msg else{continue;};
                ui.push_id(run,|ui|{
                    if let Some((key,text))=&mut self.queue.editing&&key==run{
                        let field=ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(2));
                        if focus_latest{field.request_focus();field.scroll_to_me(Some(egui::Align::Center));}
                        ui.horizontal(|ui|{
                            if ui.add_enabled(!text.trim().is_empty()||!rows(msg,"attachments").is_empty(),egui::Button::new(crate::locale::tr("Save changes", "수정 저장"))).clicked(){
                                command=Some(json!({"type":"queued-run.edit","runId":run,"text":text}));
                            }
                            if ui.button(crate::locale::tr("Close", "닫기")).clicked(){*key=String::new();}
                        });
                        return;
                    }
                    ui.horizontal(|ui|{
                        if r["queueHeld"]==true{chip(ui,crate::locale::tr("Held", "보류"),muted());}
                        let text=s(msg,"text");
                        preview::show(ui,msg,text);
                        ui.menu_button("⋯",|ui|{
                            if msg["context"]["guest"].is_null()&&ui.button(crate::locale::tr("Edit", "수정")).clicked(){self.queue.editing=Some((run.to_owned(),text.to_owned()));ui.close();}
                            if let Some(active)=current&&active["modelSelection"]==r["modelSelection"]&&r["freshContext"]!=true&&
                                ui.button(crate::locale::tr("Steer the current task", "현재 작업에 추가 지시")).clicked(){
                                command=Some(json!({"type":"queued-message.promote-to-steer","queuedRunId":run,"targetRunId":active["id"]}));ui.close();
                            }
                            if ui.button(crate::locale::tr("Run first", "먼저 실행")).clicked(){
                                command=Some(json!({"type":"queued-run.start","runId":run}));ui.close();
                            }
                            if n>0&&ui.button(crate::locale::tr("Move up", "위로 이동")).clicked(){
                                command=Some(json!({"type":"queued-run.reorder","runId":run,"beforeRunId":pending[n-1]["id"]}));ui.close();
                            }
                            if n+1<pending.len()&&ui.button(crate::locale::tr("Move down", "아래로 이동")).clicked(){
                                command=Some(json!({"type":"queued-run.reorder","runId":run,"beforeRunId":pending.get(n+2).map(|v|&v["id"])}));ui.close();
                            }
                            if ui.button(crate::locale::tr("Cancel queued message", "대기 취소")).clicked(){command=Some(json!({"type":"queued-run.cancel","runId":run}));ui.close();}
                        });
                    });
                });
            }
        });
        self.queue.shortcut.observe(
            ui.ctx().cumulative_pass_nr(),
            tail.stamp(owner, &self.thread),
        );
        if self
            .queue
            .editing
            .as_ref()
            .is_some_and(|(id, _)| id.is_empty())
        {
            self.queue.editing = None;
        }
        ui.separator();
        if let Some(input) = command {
            self.queue.editing = None;
            self.command(Job::Mutate, input);
        }
    }
}
