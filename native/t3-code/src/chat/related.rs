//! Forks and side chats keep separate drafts, approval answers and submit ids.
//! Showing a secondary conversation never changes the active main thread.
use super::*;
use crate::app::Draft;
use crate::locale::{message, tr};

mod forks;
pub(super) mod response;

// T3 composerTrigger.parseSideChatCommand + model.trimMessageText. Keep the
// indentation of code on subsequent lines, but not slash commands or one-liners.
fn side_prompt(text: &str) -> Option<&str> {
    // ECMAScript includes BOM as whitespace, but not the Unicode NEL character.
    fn space(c: char) -> bool {
        c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
    }
    let text = text.trim_matches(space);
    let (keyword, rest) = text.split_at(text.find(space).unwrap_or(text.len()));
    if !is_side_keyword(keyword) {
        return None;
    }
    let body = rest.trim_start_matches(space);
    let command = body
        .split(space)
        .next()
        .and_then(|first| first.strip_prefix('/'))
        .is_some_and(|token| !token.is_empty() && !token.contains('/'));
    if body.contains('\n') && !command {
        let leading = &rest[..rest.len() - body.len()];
        if let Some(newline) = leading.rfind('\n') {
            return Some(&rest[newline + 1..]);
        }
    }
    Some(body)
}

fn is_side_keyword(keyword: &str) -> bool {
    keyword.eq_ignore_ascii_case("/side") || keyword.eq_ignore_ascii_case("/btw")
}

#[derive(Default)]
pub struct Related {
    target: String,
    detail: Value,
    draft: Option<(String, Draft)>,
    pending: Option<PendingFork>,
    ask: Answers,
}

struct PendingFork {
    target: String,
    side: bool,
    quote: Option<String>,
    slash: Option<Draft>,
    response: Option<response::Receipt>,
}

impl Related {
    pub(crate) fn has_local_input(&self) -> bool {
        // Ordinary side drafts live in App::drafts and survive switching.
        self.pending.is_some()
            || self.draft.is_some()
            || (!self.target.is_empty() && super::pending_input(&self.detail).blocks_send)
    }

    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    // The command is still an unsent draft until its matching reply succeeds.
    fn begin_fork(
        &mut self,
        source: &str,
        side: bool,
        run: Option<String>,
        quote: Option<String>,
        slash: Option<&Draft>,
        dirty: bool,
    ) -> Result<Value, String> {
        if !side && dirty {
            return Err(tr(
                "Save the edited file before forking.",
                "분기 전에 편집한 파일을 저장해 주세요.",
            )
            .into());
        }
        let target = id();
        let point = run
            .map(|r| json!({"type":"run","runId":r}))
            .unwrap_or_else(|| json!({"type":"latest_stable"}));
        let command = json!({"type":"thread.fork","createdBy":"user","creationSource":"web",
            "sourceThreadId":source,"targetThreadId":target,"sourcePoint":point,"sideChat":side});
        self.pending = Some(PendingFork {
            target,
            side,
            quote,
            slash: slash.cloned(),
            response: None,
        });
        Ok(command)
    }

    fn confirmed(&mut self, current: &Draft) -> Option<PendingFork> {
        // Never move the user's editor away from an intervening edit. Side chats
        // leave the main view in place and already check equality before clearing.
        self.pending
            .take()
            .filter(|p| p.side || p.slash.as_ref().is_none_or(|sent| sent == current))
    }
}

impl App {
    pub fn fork_thread(&mut self, side: bool, run: Option<String>, draft: Option<String>) {
        self.request_fork(side, run, draft, false);
    }

    fn request_fork(
        &mut self,
        side: bool,
        run: Option<String>,
        quote: Option<String>,
        slash: bool,
    ) {
        if self.jobs.busy(Job::Fork) {
            return;
        }
        match self.related.begin_fork(
            &self.thread,
            side,
            run,
            quote,
            slash.then_some(&self.draft),
            !side && self.tools.dirty(),
        ) {
            Ok(cmd) => self.command(Job::Fork, cmd),
            Err(reason) => self.error = Some(reason),
        }
    }

    pub fn related_menu(&mut self, ui: &mut Ui) {
        let lineage = &self.detail["thread"]["lineage"];
        let parent = lineage["parentThreadId"].as_str().map(String::from);
        let can_side = lineage["sideChat"] != true && lineage["relationshipToParent"] != "subagent";
        let can_merge = lineage["relationshipToParent"] == "fork";
        if can_side && ui.button(tr("New side chat", "새 사이드 채팅")).clicked() {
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
            ui.menu_button(
                message!("Side chats ({})", "사이드 채팅 {}개", children.len()),
                |ui| {
                    for row in children {
                        if ui.button(s(row, "title")).clicked() {
                            selected = Some(s(row, "id").to_owned());
                            ui.close();
                        }
                    }
                },
            );
        }
        if let Some(next) = selected {
            self.show_side(next);
        }
        if ui.button(tr("Fork thread", "현재 대화 분기")).clicked() {
            self.fork_thread(false, None, None);
            ui.close();
        }
        if let Some(parent) = parent {
            if ui
                .button(tr("Open original thread", "원래 대화 열기"))
                .clicked()
            {
                self.switch(self.project.clone(), parent.clone());
                ui.close();
            }
            if can_merge
                && ui
                    .button(tr(
                        "Add results to original thread",
                        "원래 대화에 결과 추가",
                    ))
                    .clicked()
            {
                self.merge_into(&self.thread.clone(), &parent);
                ui.close();
            }
        }
        forks::menu(self, ui);
        ui.separator();
    }

    pub(super) fn inherited_history(&self, ui: &mut Ui) {
        let inherited = rows(&self.detail, "visibleTurnItems")
            .iter()
            .take_while(|v| v["visibility"] == "inherited");
        let n = inherited.clone().count();
        if n > 0 {
            egui::CollapsingHeader::new(message!("Before the fork · {n}", "분기 전 대화 · {n}개"))
                .id_salt(("before-fork", &self.thread))
                .show(ui, |ui| {
                    for record in inherited {
                        let item = &record["item"];
                        ui.strong(if item["type"] == "user_message" {
                            tr("You", "나")
                        } else {
                            tr("Assistant", "도우미")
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
                tr(
                    "The next message will include the forked conversation.",
                    "분기된 대화의 내용을 다음 메시지에 포함합니다",
                ),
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
        if let Some(PendingFork {
            target,
            side,
            quote,
            slash,
            response,
        }) = self.related.confirmed(&self.draft)
        {
            if response.is_some_and(|receipt| !receipt.follow(self, &data)) {
                return;
            }
            if side {
                if let Some(slash) = slash {
                    let Some(prompt) = side_prompt(&slash.text) else {
                        return;
                    };
                    if self.draft == slash {
                        self.draft = Default::default();
                    }
                    self.drafts.insert(
                        target.clone(),
                        Draft {
                            text: prompt.to_owned(),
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
                let source = self.thread.clone();
                self.switch(self.project.clone(), target);
                // switch may refuse (e.g. a file became dirty during the request).
                if self.thread != source
                    && let Some(sent) = slash
                    && let Some(saved) = self.drafts.get_mut(&source)
                    && *saved == sent
                {
                    saved.text.clear();
                }
            }
        }
    }

    pub(super) fn side_slash(&mut self) -> bool {
        let side = side_prompt(&self.draft.text).is_some();
        if !side {
            match self.draft.text.split_whitespace().next() {
                Some("/fork") => {}
                // Never redirect an ambiguous legacy side command to the main thread.
                Some(keyword) if is_side_keyword(keyword) => {
                    self.error = Some(
                        tr(
                            "Use spaces or line breaks around the side chat command.",
                            "사이드 채팅 명령 앞뒤에 일반 공백이나 줄바꿈을 사용해 주세요.",
                        )
                        .into(),
                    );
                    return true;
                }
                _ => return false,
            }
        }
        if self.jobs.busy(Job::Fork) || self.jobs.busy(Job::SideSend) {
            return true;
        }
        if !side && self.draft.text.trim() != "/fork" {
            self.error = Some(
                tr(
                    "Type /fork on its own to fork this thread.",
                    "대화를 분기하려면 /fork만 입력하세요.",
                )
                .into(),
            );
            return true;
        }
        self.request_fork(side, None, None, true);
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
                .on_hover_text(tr("New side chat", "새 사이드 채팅"))
                .clicked()
            {
                self.fork_thread(true, None, None);
            }
            open = ui.small_button(tr("Open", "열기")).clicked();
            merge = ui
                .small_button(tr("Add to thread", "대화에 추가"))
                .on_hover_text(tr(
                    "Include this result with the next message in the main thread",
                    "이 대화의 결과를 다음 본문 요청과 함께 전달",
                ))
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
                        tr("Ask a follow-up about the original thread. Your messages stay in this side chat.","원래 대화를 바탕으로 질문하세요. 내용은 이곳에만 기록됩니다."),
                    );
                }
                for item in rows(p, "turnItems") {
                    match s(item, "type") {
                        "user_message" => {
                            ui.separator();
                            ui.strong(tr("You","나"));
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
                .hint_text(tr("Ask in side chat", "사이드 채팅에 질문하세요")),
        );
        let mut send = response.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let enabled = !self.jobs.busy(Job::SideSend)
            && (!d.text.trim().is_empty() || !d.attachments.is_empty());
        ui.horizontal_wrapped(|ui| {
            if running && button(ui, Icon::Stop, tr("Stop", "중지"), false).clicked() {
                self.side_command(Job::Mutate, json!({"type":"thread.stop"}));
            }
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(if running {
                        tr("Queue", "대기열에 추가")
                    } else {
                        tr("Send", "전송")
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

#[cfg(test)]
mod tests;
