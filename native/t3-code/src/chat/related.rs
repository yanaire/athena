//! Forks and side chats keep separate drafts, approval answers and submit ids.
//! Showing a secondary conversation never changes the active main thread.
use super::*;
use crate::app::Draft;

#[derive(Default)]
pub struct Related {
    target: String,
    detail: Value,
    draft: Option<(String, Draft)>,
    pending: Option<(String, bool, Option<String>)>,
    ask: Answers,
    slash: Option<Draft>,
}

impl Related {
    pub fn cancel_pending(&mut self) {
        self.pending = None;
        self.slash = None;
    }
}

impl App {
    pub fn fork_thread(&mut self, side: bool, run: Option<String>, draft: Option<String>) {
        if self.jobs.busy(Job::Fork) {
            return;
        }
        if !side {
            self.related.slash = None;
        }
        if !side && self.tools.dirty() {
            self.error = Some("분기 전에 편집한 파일을 저장해 주세요.".into());
            return;
        }
        let target = id();
        let point = run
            .map(|r| json!({"type":"run","runId":r}))
            .unwrap_or_else(|| json!({"type":"latest_stable"}));
        self.command(Job::Fork,json!({"type":"thread.fork","createdBy":"user","creationSource":"web",
            "sourceThreadId":self.thread,"targetThreadId":target,"sourcePoint":point,"sideChat":side}));
        self.related.pending = Some((target, side, draft));
    }

    pub fn related_menu(&mut self, ui: &mut Ui) {
        let lineage = &self.detail["thread"]["lineage"];
        let parent = lineage["parentThreadId"].as_str().map(String::from);
        let can_side = lineage["sideChat"] != true && lineage["relationshipToParent"] != "subagent";
        let can_merge = lineage["relationshipToParent"] == "fork";
        if can_side && ui.button("새 사이드 채팅").clicked() {
            self.fork_thread(true, None, None);
            ui.close();
        }
        let children = rows(&self.shell, "threads")
            .iter()
            .filter(|t| {
                t["lineage"]["sideChat"] == true && t["lineage"]["parentThreadId"] == self.thread
            })
            .collect::<Vec<_>>();
        let mut selected = None;
        if !children.is_empty() {
            ui.menu_button(format!("사이드 채팅 {}개", children.len()), |ui| {
                for row in children {
                    if ui.button(s(row, "title")).clicked() {
                        selected = Some(s(row, "id").to_owned());
                        ui.close();
                    }
                }
            });
        }
        if let Some(next) = selected {
            self.show_side(next);
        }
        if ui.button("현재 대화 분기").clicked() {
            self.fork_thread(false, None, None);
            ui.close();
        }
        if let Some(parent) = parent {
            if ui.button("원래 대화 열기").clicked() {
                self.switch(self.project.clone(), parent.clone());
                ui.close();
            }
            if can_merge && ui.button("원래 대화에 결과 추가").clicked() {
                self.merge_into(&self.thread.clone(), &parent);
                ui.close();
            }
        }
        ui.separator();
    }

    pub(super) fn inherited_history(&self, ui: &mut Ui) {
        let inherited = rows(&self.detail, "visibleTurnItems")
            .iter()
            .take_while(|v| v["visibility"] == "inherited");
        let n = inherited.clone().count();
        if n > 0 {
            egui::CollapsingHeader::new(format!("분기 전 대화 · {n}개"))
                .id_salt(("before-fork", &self.thread))
                .show(ui, |ui| {
                    for record in inherited {
                        let item = &record["item"];
                        ui.strong(if item["type"] == "user_message" {
                            "나"
                        } else {
                            "도우미"
                        });
                        ui.label(s(item, "text"));
                    }
                });
        }
        if rows(&self.detail, "contextTransfers")
            .iter()
            .any(|t| t["type"] == "merge_back" && t["status"] == "pending")
        {
            chip(
                ui,
                "분기된 대화의 내용을 다음 메시지에 포함합니다",
                accent(),
            );
        }
    }

    pub fn receive_fork(&mut self, job: Job, data: Value) {
        if job == Job::Side {
            if data["thread"]["id"] == self.related.target {
                self.related.detail = data;
            }
            return;
        }
        if let Some((target, side, quote)) = self.related.pending.take() {
            if side {
                let slash = self.related.slash.take();
                if let Some(slash) = slash {
                    if self.draft == slash {
                        self.draft = Default::default();
                    }
                    let text = slash
                        .text
                        .trim_start()
                        .split_once(char::is_whitespace)
                        .map(|(_, s)| s.trim().to_owned())
                        .unwrap_or_default();
                    self.drafts.insert(
                        target.clone(),
                        Draft {
                            text,
                            attachments: slash.attachments,
                        },
                    );
                    self.show_side(target);
                    self.send_side();
                } else {
                    if let Some(text) = quote {
                        self.drafts.entry(target.clone()).or_default().text = text;
                    }
                    self.show_side(target);
                }
            } else {
                self.switch(self.project.clone(), target);
            }
        }
    }

    pub(super) fn side_slash(&mut self) -> bool {
        let Some(cmd) = self.draft.text.split_whitespace().next() else {
            return false;
        };
        if !matches!(cmd, "/side" | "/btw" | "/fork") {
            return false;
        }
        if self.jobs.busy(Job::Fork) || self.jobs.busy(Job::SideSend) {
            return true;
        }
        if cmd == "/fork" {
            if self.draft.text.trim() != "/fork" {
                self.error = Some("대화를 분기하려면 /fork만 입력하세요.".into());
                return true;
            }
            self.fork_thread(false, None, None);
            self.draft.text.clear();
        } else {
            self.related.slash = Some(self.draft.clone());
            self.fork_thread(true, None, None);
        }
        true
    }

    fn show_side(&mut self, target: String) {
        self.tools.panel = Panel::Side;
        self.related.target = target;
        self.related.detail = Value::Null;
        self.refresh_side();
    }

    pub fn refresh_side(&mut self) {
        if self.tools.panel == Panel::Side && !self.related.target.is_empty() {
            self.load(
                Job::Side,
                "orchestration.getThreadProjection",
                json!({"threadId":self.related.target}),
            );
        }
    }

    pub fn close_side(&mut self) {
        let r = &self.related;
        if self.tools.panel == Panel::Side
            && r.detail["thread"]["lineage"]["sideChat"] == true
            && rows(&r.detail, "messages").is_empty()
            && self
                .drafts
                .get(&r.target)
                .is_none_or(|v| v.text.trim().is_empty() && v.attachments.is_empty())
            && !self.jobs.busy(Job::SideSend)
        {
            self.side_command(
                Job::Mutate,
                json!({"type":"thread.delete","onlyIfUnused":true}),
            );
            self.related.target.clear();
        }
    }

    fn merge_into(&mut self, from: &str, to: &str) {
        self.command(
            Job::Mutate,
            json!({"type":"thread.merge_back","createdBy":"user","creationSource":"web",
            "sourceThreadId":from,"targetThreadId":to,"sourcePoint":{"type":"latest_stable"}}),
        );
    }

    fn side_command(&mut self, job: Job, mut input: Value) {
        input["threadId"] = json!(self.related.target);
        input["commandId"] = json!(id());
        self.load(job, "orchestration.dispatchCommand", input);
    }

    fn send_side(&mut self) {
        if self.jobs.busy(Job::SideSend) || self.related.target.is_empty() {
            return;
        }
        let key = self.related.target.clone();
        let Some(draft) = self.drafts.get(&key).cloned() else {
            return;
        };
        if draft.text.trim().is_empty() && draft.attachments.is_empty() {
            return;
        }
        let pending = rows(&self.related.detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null());
        self.side_command(Job::SideSend,json!({"type":"message.dispatch","messageId":id(),"createdBy":"user","creationSource":"web",
            "text":draft.text,"attachments":draft.attachments,"dispatchMode":{"type":if pending{"queue_after_active"}else{"start_immediately"}}}));
        self.related.draft = Some((key, draft));
    }

    pub fn sent_side(&mut self, result: Result<Value, String>) {
        let draft = self.related.draft.take();
        if let Err(reason) = result {
            self.error = Some(reason);
            return;
        }
        if let Some((key, sent)) = draft
            && self.drafts.get(&key) == Some(&sent)
        {
            self.drafts.remove(&key);
        }
        self.refresh_side();
    }

    pub fn side_chat(&mut self, ui: &mut Ui) {
        let mut selected = None;
        let target = self.related.target.clone();
        let mut open = false;
        let mut merge = false;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("side-threads")
                .width(ui.available_width().min(220.))
                .truncate()
                .selected_text(s(&self.related.detail["thread"], "title"))
                .show_ui(ui, |ui| {
                    for row in rows(&self.shell, "threads").iter().filter(|t| {
                        t["lineage"]["parentThreadId"] == self.thread
                            && t["lineage"]["sideChat"] == true
                    }) {
                        if ui
                            .selectable_label(row["id"] == target, s(row, "title"))
                            .clicked()
                        {
                            selected = Some(s(row, "id").to_owned());
                        }
                    }
                });
            if button(ui, Icon::Plus, "", false)
                .on_hover_text("새 사이드 채팅")
                .clicked()
            {
                self.fork_thread(true, None, None);
            }
            open = ui.small_button("열기").clicked();
            merge = ui
                .small_button("대화에 추가")
                .on_hover_text("이 대화의 결과를 다음 본문 요청과 함께 전달")
                .clicked();
        });
        if let Some(next) = selected {
            self.show_side(next);
            return;
        }
        if target.is_empty() {
            return;
        }
        if open {
            self.switch(self.project.clone(), target);
            return;
        }
        if merge {
            self.merge_into(&target, &self.thread.clone());
        }
        let p = &self.related.detail;
        if p.is_null() {
            ui.spinner();
            return;
        }
        let waiting = rows(p, "runtimeRequests")
            .iter()
            .find(|req| req["status"] == "pending")
            .and_then(|req| rows(p, "turnItems").iter().find(|i| i["id"] == req["id"]));
        let running = rows(p, "runs").iter().any(|r| r["completedAt"].is_null());
        let height = (ui.available_height() - if waiting.is_some() { 295. } else { 145. }).max(92.);
        egui::ScrollArea::vertical()
            .id_salt(("side", &target))
            .max_height(height)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if rows(p, "messages").is_empty() {
                    caption(
                        ui,
                        "원래 대화를 바탕으로 질문하세요. 내용은 이곳에만 기록됩니다.",
                    );
                }
                for item in rows(p, "turnItems") {
                    match s(item, "type") {
                        "user_message" => {
                            ui.separator();
                            ui.strong("나");
                            ui.label(s(item, "text"));
                        }
                        "assistant_message" => {
                            ui.separator();
                            self.provider_label(ui, item);
                            crate::markdown::render(ui, s(item, "text"));
                        }
                        "error" => {
                            ui.colored_label(error_color(), s(&item["failure"], "message"));
                        }
                        "command_execution" => {
                            caption(ui, s(item, "input"));
                        }
                        _ => {}
                    }
                }
                if running {
                    ui.spinner();
                }
            });
        ui.separator();
        if let Some(item) = waiting {
            if let Some(reply) = self.related.ask.draw(ui, item) {
                self.side_command(Job::Mutate, reply);
            }
            return;
        }
        let d = self.drafts.entry(target).or_default();
        let response = ui.add(
            egui::TextEdit::multiline(&mut d.text)
                .desired_width(f32::INFINITY)
                .desired_rows(3)
                .hint_text("사이드 채팅에 질문하세요"),
        );
        let mut send = response.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let enabled = !self.jobs.busy(Job::SideSend)
            && (!d.text.trim().is_empty() || !d.attachments.is_empty());
        ui.horizontal_wrapped(|ui| {
            if running && button(ui, Icon::Stop, "중지", false).clicked() {
                self.side_command(Job::Mutate, json!({"type":"thread.stop"}));
            }
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(if running {
                        "대기열에 추가"
                    } else {
                        "전송"
                    }),
                )
                .clicked()
            {
                send = true;
            }
        });
        if send && enabled {
            self.send_side();
        }
    }
}
