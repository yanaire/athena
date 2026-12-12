use crate::{
    app::{App, id, rows, s},
    commands::{composer_id, insert_suggestion, take_send, take_suggestion},
    jobs::Job,
    panels::Panel,
    suggestion::Decision,
    theme::*,
};
use egui::{Align, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};
use serde_json::{Value, json};

mod answers;
mod pages;
pub(crate) use pages::Pages;
mod feedback;
mod guest;
mod private;
mod rewind;
pub use guest::Guest;
mod handoff;
pub use handoff::MoveDialog;
pub use rewind::{Rewind, stored_drafts};
mod related;
pub use answers::Answers;
pub use related::Related;
mod models;
mod queue;
pub use queue::Queue;
mod timeline;

fn mode_label(mode: &str) -> &'static str {
    match mode {
        "auto-accept-edits" => "편집 허용",
        "auto" => "자동 검토",
        "full-access" => "전체 접근",
        _ => "승인 필요",
    }
}

fn card() -> Frame {
    Frame::new()
        .fill(surface())
        .corner_radius(12)
        .inner_margin(14)
        .stroke(Stroke::new(1_f32, border()))
}

impl App {
    pub fn chat(&mut self, ui: &mut Ui) {
        if self.detail.is_null() {
            ui.centered_and_justified(|ui| {
                ui.spinner();
            });
            return;
        }
        let outer = ui.available_width();
        let gutter = ((outer - 760.) / 2.).max(if outer < 435. { 12. } else { 22. });
        let rect = ui.max_rect().shrink2(vec2(gutter, 0.));
        let pending = rows(&self.detail, "runtimeRequests")
            .iter()
            .find(|r| r["status"] == "pending")
            .and_then(|r| {
                rows(&self.detail, "turnItems")
                    .iter()
                    .find(|t| t["id"] == r["id"])
            })
            .or_else(|| {
                rows(&self.detail, "turnItems")
                    .iter()
                    .find(|t| t["secretStatus"] == "pending" && t["completedAt"].is_null())
            })
            .cloned();
        let footer = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.bottom() - 41.),
            vec2(rect.width(), 28.),
        );
        let mut bar = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(footer)
                .layout(Layout::left_to_right(Align::Center)),
        );
        self.workspace_button(&mut bar);
        let files = rows(&self.git["workingTree"], "files");
        if !files.is_empty() && bar.link(format!("변경 {}개", files.len())).clicked() {
            self.toggle_panel(Panel::Diff);
        }
        self.guest_badge(&mut bar);
        if bar.available_width() > 125. {
            bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let chord = if self
                    .settings
                    .prefs
                    .send_shortcut
                    .requires_modifier(&self.draft.text)
                {
                    crate::settings::MOD_ENTER
                } else {
                    "Enter"
                };
                caption(ui, &format!("{chord} 전송"));
            });
        }
        let id = ui.id().with(("input-height", pending.is_some()));
        let height = ui
            .data(|d| d.get_temp::<f32>(id))
            .unwrap_or(134.)
            .min(rect.height() - 88.);
        let top = footer.top() - height - 6.;
        let composer =
            egui::Rect::from_min_size(egui::pos2(rect.left(), top), vec2(rect.width(), height));
        let mut input = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("input")
                .max_rect(composer)
                .layout(Layout::top_down(Align::Min)),
        );
        let moved = self.move_status(&mut input);
        if let Some(request) = pending {
            if request["type"] == "secret_request" {
                if let Some(answer) = self.reply.private_card(
                    &mut input,
                    &request,
                    &self.config,
                    !self.jobs.busy(Job::Mutate),
                ) {
                    self.load(
                        Job::Mutate,
                        "secrets.answerRequest",
                        json!({"threadId":self.thread,"turnItemId":request["id"],"answer":answer}),
                    );
                }
            } else if let Some(reply) = self.reply.draw(&mut input, &request) {
                self.command(Job::Mutate, reply);
            }
        } else if !moved {
            self.reply = Default::default();
            self.composer(&mut input);
        }
        let actual = input.min_rect().height();
        if (actual - height).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, actual));
            ui.ctx().request_repaint();
        }
        let mut space = rect;
        space.set_bottom(top - 10.);
        let mut area = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("messages")
                .max_rect(space)
                .layout(Layout::top_down(Align::Min)),
        );
        area.set_clip_rect(space.intersect(ui.clip_rect()));
        if rows(&self.detail, "turnItems").is_empty()
            && rows(&self.detail, "visibleTurnItems").is_empty()
        {
            self.welcome(&mut area);
        } else {
            self.timeline(&mut area);
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let room = ui.available_height();
        ui.add_space(((room - 236.) * 0.54).max(3.));
        ui.vertical_centered(|ui| {
            if room > 230. {
                ui.add(egui::Image::new((self.logo.id(), vec2(66., 66.))).corner_radius(16));
                ui.add_space(11.);
            }
            ui.label(
                RichText::new("어디서 시작할까요?")
                    .size(if ui.available_width() > 400. {
                        29.
                    } else {
                        22.
                    })
                    .strong(),
            );
            ui.add_space(3.);
            ui.label(
                RichText::new(format!("{}에서 작업 중", s(self.project_row(), "title")))
                    .color(muted())
                    .size(15.),
            );
        });
        if room > 262. && ui.available_width() > 456. {
            ui.add_space(22.);
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - 338.) / 2.).max(0.));
                for (ic, title, prompt) in [
                    (
                        Icon::Files,
                        "프로젝트 파악",
                        "프로젝트 구조와 주요 진입점을 설명해 주세요.",
                    ),
                    (
                        Icon::Branch,
                        "코드 리뷰",
                        "현재 변경 내역에서 오류나 회귀 가능성을 찾아 주세요.",
                    ),
                    (Icon::Terminal, "터미널 열기", ""),
                ] {
                    Frame::new()
                        .stroke(Stroke::new(1_f32, border()))
                        .corner_radius(9)
                        .fill(surface())
                        .inner_margin(3)
                        .show(ui, |ui| {
                            if button(ui, ic, title, false).clicked() {
                                if prompt.is_empty() {
                                    self.toggle_panel(Panel::Terminal);
                                } else {
                                    self.draft.text.push_str(prompt);
                                    self.focus = true;
                                }
                            }
                        });
                }
            });
        }
    }

    fn timeline(&mut self, ui: &mut Ui) {
        let mut pages = std::mem::take(&mut self.pages);
        let mut opened = None;
        let mut turn = None;
        let mut use_plan = None;
        let mut fork = None;
        let mut rewind = None;
        let can_rewind = rows(&self.detail, "runs")
            .iter()
            .all(|r| r["completedAt"].is_string());
        let mut side_question = None;
        let mut open_agent = None;
        let mut open_remote = None;
        let mut export = None;
        let mut feedback = None;
        let mut link_request = None;
        let mut move_request = None;
        let mut refuse_move = None;
        let mut stop_agent = None;
        let mut speak = None;
        egui::ScrollArea::vertical().id_salt(("chat",&self.thread)).stick_to_bottom(true)
            .auto_shrink([false,false]).show(ui,|ui|{
                ui.set_width(ui.available_width());
                ui.add_space(14.);
                self.inherited_history(ui);
                for item in rows(&self.detail,"turnItems"){
                    let kind=s(item,"type");
                    if kind=="user_message"&&item["inputIntent"]=="queued_turn"&&rows(&self.detail,"runs").iter().any(|r|r["id"]==item["runId"]&&r["completedAt"].is_null()){continue;}
                    let rendered=ui.push_id(s(item,"id"),|ui|match kind{
                        "user_message"=>{
                            Frame::new().fill(side()).corner_radius(11).inner_margin(Margin::symmetric(16,12)).show(ui,|ui|{
                                ui.set_min_width((ui.available_width()-1.).max(20.));
                                ui.horizontal(|ui|{
                                    let guest=&item["context"]["guest"];
                                    if guest.is_object(){
                                        chip(ui,"게스트",accent());
                                        ui.strong(s(guest,"name"));
                                    }else{ui.label(RichText::new(match s(item,"createdBy"){"agent"=>"에이전트","system"=>"시스템",_=>"나"}).color(muted()).size(12.));}
                                    if item["inputIntent"]=="queued_turn"{chip(ui,"취소됨",muted());}
                                    if matches!(s(item,"inputIntent"),"steer"|"promoted_queued_to_steer"){chip(ui,"추가 지시",accent());}
                                    if item["freshContext"]==true{chip(ui,"새 컨텍스트",muted());}
                                    if can_rewind&&item["inputIntent"]=="turn_start"&&ui.small_button("여기서 수정").clicked(){
                                        rewind=Some(item.clone());
                                    }
                                });
                                let text=item["context"]["guest"]["text"].as_str().unwrap_or_else(||s(item,"text"));
                                if !text.is_empty(){ui.label(RichText::new(text).size(15.));}
                                for a in rows(item,"attachments"){
                                    if ui.link(s(a,"name")).on_hover_text("첨부 파일 저장").clicked(){export=Some(a.clone());}
                                }
                            });
                            ui.add_space(8.);
                        }
                        "assistant_message"=>{
                            ui.horizontal(|ui|{
                                ui.add(egui::Image::new((self.logo.id(),vec2(23.,23.))).corner_radius(5));
                                self.provider_label(ui,item);
                                if item["streaming"]==true{ui.spinner();}
                                if ui.small_button("복사").clicked(){ui.ctx().copy_text(s(item,"text").into());}
                                if item["streaming"]!=true&&self.settings.prefs.voice.speaker!="off"{
                                    let reading=self.reading(s(item,"id"));
                                    if button(ui,if reading{Icon::Stop}else{Icon::Listen},"",reading)
                                        .on_hover_text(if reading{"읽기 중지"}else{"소리 내어 읽기"}).clicked(){
                                            speak=Some((s(item,"id").to_owned(),s(item,"text").to_owned()));
                                    }
                                }
                                if item["streaming"]==false{
                                    ui.menu_button("⋯",|ui|{
                                        if ui.button("여기서 대화 분기").clicked(){fork=Some(s(item,"runId").to_owned());ui.close();}
                                        if self.detail["thread"]["lineage"]["sideChat"]!=true&&ui.button("사이드 채팅에서 질문").clicked(){
                                            side_question=Some(s(item,"text").to_owned());ui.close();
                                        }
                                    });
                                }
                            });
                            if let Some(file)=crate::markdown::render(ui,s(item,"text")){opened=Some(file);}
                            ui.add_space(14.);
                        }
                        "system_notice"=>{caption(ui,s(item,"message"));}
                        "error"=>{ui.colored_label(error_color(),s(&item["failure"],"message"));}
                        "command_execution" if self.settings.prefs.show_tools=>{
                            let input=s(item,"input");
                            let label=if input.is_empty(){s(item,"title")}else{input};
                            egui::CollapsingHeader::new(RichText::new(label.chars().take(84).collect::<String>()).monospace().size(13.))
                                .id_salt(s(item,"id")).show(ui,|ui|{
                                    ui.monospace(input);
                                    ui.monospace(s(item,"output"));
                                    caption(ui,s(item,"status"));
                                });
                        }
                        "reasoning"|"command_execution"|"todo_list"|"file_change"|"proposed_plan"=>{
                            self.activity_row(ui,item,&mut opened,&mut use_plan);
                        }
                        "handoff_request"=>{
                            card().show(ui,|ui|{
                                ui.strong("대화 이동 요청");
                                if let Some(label)=item["label"].as_str(){caption(ui,label);}
                                match s(item,"handoffStatus"){
                                    "pending"=>{ui.horizontal_wrapped(|ui|{
                                        if primary(ui,Icon::Arrow,"대상 선택").clicked(){move_request=Some(item.clone());}
                                        if ui.button("거절").clicked(){refuse_move=Some(item["id"].clone());}
                                    });}
                                    "accepted"=>caption(ui,&format!("승인됨 · {}",s(item,"acceptedLabel"))),
                                    "declined"=>caption(ui,"거절됨"),
                                    _=>caption(ui,"취소됨"),
                                }
                            });
                        }
                        "link_request"=>{
                            card().show(ui,|ui|{
                                ui.strong("다른 환경 연결 요청");
                                ui.label(s(item,"reason"));
                                if let Some(target)=item["url"].as_str().or(item["hint"].as_str()).or(item["environmentId"].as_str()){
                                    caption(ui,target);
                                }
                                match s(item,"linkStatus"){
                                    "pending"=>if primary(ui,Icon::Arrow,"권한 검토").clicked(){link_request=Some(item.clone());},
                                    "linked"=>{ui.label(format!("연결됨 · {}",s(item,"linkedLabel")));},
                                    "failed"=>{ui.colored_label(error_color(),s(item,"failure"));},
                                    "declined"=>caption(ui,"거절됨"),
                                    _=>caption(ui,"취소됨"),
                                }
                            });
                        }
                        "feedback_request"=>{
                            if let Some(answer)=feedback::card_view(ui,item,&self.config,self.jobs.busy(Job::Mutate)){feedback=Some(answer);}
                        }
                        "secret_request"=>{
                            ui.horizontal_wrapped(|ui|{
                                let state=match s(item,"secretStatus"){"saved"=>"전달됨","declined"=>"거절됨","pending"=>"입력 대기",_=>"취소됨"};
                                chip(ui,state,muted());
                                ui.strong(s(item,"label"));
                            });
                        }
                        "subagent"=>{
                            let busy=item["completedAt"].is_null();
                            Frame::new().fill(side()).inner_margin(12.).corner_radius(9).show(ui,|ui|{
                                ui.set_min_width((ui.available_width()-2.).max(20.));
                                ui.horizontal_wrapped(|ui|{
                                    let label=match s(item,"status"){
                                        "completed"=>"완료","interrupted"=>"중지됨","failed"=>"실패","cancelled"=>"취소됨","waiting"=>"대기 중",_=>"작업 중",
                                    };
                                    if busy{ui.spinner();}
                                    chip(ui,label,if item["status"]=="failed"{error_color()}else{accent()});
                                    ui.strong(item["title"].as_str().unwrap_or("하위 작업"));
                                    if let Some(target)=item["childThreadId"].as_str()
                                        &&button(ui,Icon::Chat,"대화 열기",false).clicked(){
                                        open_agent=Some(target.to_owned());
                                    }
                                    let remote=&item["remoteChild"];
                                    if remote["threadId"].is_string(){
                                        if button(ui,Icon::Chat,s(remote,"label"),false).on_hover_text("연결된 환경에서 대화 보기").clicked(){
                                            open_remote=Some(remote.clone());
                                        }
                                        if remote["stoppedThere"]==false{ui.small("원격 중지 요청 중");}
                                    }
                                    if busy&&(item["origin"]=="app_owned"||item["driver"]=="claudeAgent")&&button(ui,Icon::Stop,"중지",false).clicked(){
                                        stop_agent=Some(json!({"type":"subagent.stop","runId":item["runId"],"subagentId":item["subagentId"]}));
                                    }
                                });
                                if let Some(task)=rows(&self.detail,"subagents").iter().find(|v|v["id"]==item["subagentId"]){
                                    let wf=&task["workflow"];
                                    if wf.is_object(){
                                        ui.horizontal_wrapped(|ui|{
                                            chip(ui,wf["name"].as_str().unwrap_or("워크플로"),muted());
                                            if let Some(count)=wf["totalTokens"].as_u64(){ui.small(format!("{count} 토큰"));}
                                            if let Some(count)=wf["toolCalls"].as_u64(){ui.small(format!("도구 {count}회"));}
                                            if let Some(ms)=wf["durationMs"].as_u64(){ui.small(format!("{:.1}초",ms as f64/1000.));}
                                        });
                                    }
                                    if busy&&let Some(progress)=task["progress"].as_str().filter(|s|*s!=task["title"]){ui.label(progress);}
                                }
                                ui.collapsing(if item["result"].is_string(){"요청과 결과"}else{"요청 내용"},|ui|{
                                    ui.label(s(item,"prompt"));
                                    if let Some(result)=item["result"].as_str(){
                                        ui.separator();
                                        if let Some(file)=crate::markdown::render(ui,result){opened=Some(file);}
                                    }
                                });
                            });
                        }
                        "dynamic_tool" if pages::reference(item).is_some()=>{
                            pages.show(ui,&self.jobs,&self.thread,item);
                        }
                        "checkpoint"=>{
                            if button(ui,Icon::Branch,&format!("{} · 변경 파일 {}개",item["title"].as_str().unwrap_or("체크포인트"),rows(item,"files").len()),false).clicked(){
                                turn=rows(&self.detail,"checkpoints").iter().find(|cp|cp["id"]==item["checkpointId"]).and_then(|cp|cp["appRunOrdinal"].as_u64());
                            }
                        }
                        "approval_request"|"user_input_request"=>{if item["completedAt"].is_string(){caption(ui,s(item,"prompt"));}}
                        _=>{if let Some(text)=item["text"].as_str().or(item["title"].as_str()){ui.label(text);}}
                    });
                    if self.commands.scroll_to.as_deref()==Some(s(item,"id")){
                        rendered.response.scroll_to_me(Some(Align::Center));self.commands.scroll_to=None;
                    }
                }
                ui.add_space(8.);
            });
        if let Some(text) = pages.compose.take() {
            if !self.draft.text.is_empty() {
                self.draft.text.push_str("\n\n");
            }
            self.draft.text.push_str(&text);
            self.focus = true;
        }
        if let Some((id, text)) = speak {
            self.read_message(ui.ctx(), id, text);
        }
        if let Some(file) = export {
            self.export_attachment(&file);
        }
        self.pages = pages;
        if let Some(item) = move_request {
            self.prepare_move(item);
        }
        if let Some(id) = refuse_move {
            self.load(
                Job::Handoff,
                "threadHandoff.cancel",
                json!({"threadId":self.thread,"turnItemId":id}),
            );
        }
        if let Some(item) = link_request {
            self.review_link(item);
        }
        if let Some(answer) = feedback {
            self.load(Job::Mutate, "agentFeedback.answerRequest", answer);
        }
        if let Some(remote) = open_remote {
            self.open_peer_thread(&remote);
            return;
        }
        if let Some(target) = open_agent {
            let project = rows(&self.shell, "threads")
                .iter()
                .find(|t| t["id"] == target)
                .and_then(|t| t["projectId"].as_str())
                .unwrap_or(&self.project);
            self.switch(project.to_owned(), target);
            return;
        }
        if let Some(command) = stop_agent {
            self.command(Job::Mutate, command);
        }
        if let Some(item) = rewind {
            self.begin_rewind(&item);
        }
        if let Some(run) = fork {
            self.fork_thread(false, Some(run), None);
        }
        if let Some(body) = side_question {
            self.fork_thread(
                true,
                None,
                Some(format!("> {}\n\n", body.replace('\n', "\n> "))),
            );
        }
        if let Some(body) = use_plan {
            self.draft_plan(body);
        }
        if let Some(n) = turn {
            self.show_checkpoint(n);
        }
        if let Some(file) = opened {
            if self.tools.dirty() {
                self.error = Some("편집 중인 파일을 먼저 저장해 주세요.".into());
            } else {
                self.tools.panel = Panel::Files;
                self.load(
                    Job::Read,
                    "projects.readFile",
                    json!({"cwd":self.cwd(),"relativePath":file.split('#').next()}),
                );
            }
        }
    }

    pub(crate) fn can_send_draft(&self) -> bool {
        (!self.draft.text.trim().is_empty() || !self.draft.attachments.is_empty())
            && self.sending.is_none()
            && !self.jobs.busy(Job::Mutate)
            && !self.jobs.busy(Job::Attachment)
            && !self.voice.busy()
    }

    fn composer_completion(&mut self, ui: &mut Ui, input_id: egui::Id, running: bool) {
        if !self.draft.attachments.is_empty()
            || self.sending.is_some()
            || self.jobs.busy(Job::Attachment)
            || self.voice.busy()
            || self.commands.palette
            || self.commands.models
            || self.settings.visible
            || self.rename.is_some()
            || self.stash_open
            || egui::Popup::is_any_open(ui.ctx())
        {
            return;
        }
        if self.detail["thread"]["id"] == self.thread
            && self.commands.recall.navigate(
                ui.ctx(),
                &self.thread,
                &mut self.draft.text,
                rows(&self.detail, "visibleTurnItems"),
            )
        {
            return;
        }
        if running
            || !self.draft.text.is_empty()
            || self.config["settings"]["promptSuggestionsEnabled"] != true
        {
            return;
        }
        let Some(summary) = rows(&self.shell, "threads")
            .iter()
            .find(|t| t["id"] == self.thread)
        else {
            return;
        };
        let Some(run) = self
            .suggestions
            .offered_run(&self.thread, summary, &self.detail)
        else {
            return;
        };
        let Some(text) = self.jobs.workspace.prompt_suggestion(&self.thread, run) else {
            return;
        };
        let mut decision = take_suggestion(ui.ctx(), input_id);
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(false, RichText::new(&text).color(accent()))
                .on_hover_text("Tab 또는 →로 입력하기")
                .clicked()
            {
                decision = Some(Decision::Accept);
            }
            chip(ui, "Tab · →", muted());
            if button(ui, Icon::Close, "", false)
                .on_hover_text("이 추천 닫기 · Esc")
                .clicked()
            {
                decision = Some(Decision::Dismiss);
            }
        });
        match decision {
            Some(Decision::Accept) => {
                insert_suggestion(ui.ctx(), input_id, &mut self.draft.text, text);
                self.focus = true;
            }
            Some(Decision::Dismiss) => self.suggestions.dismiss(&self.thread, run),
            None => {}
        }
    }

    fn composer(&mut self, ui: &mut Ui) {
        let input_id = composer_id(&self.thread);
        let running = rows(&self.detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null());
        let archived = self.detail["thread"]["archivedAt"].is_string();
        let mut send = false;
        card().corner_radius(16).show(ui,|ui|{
            ui.set_min_width(ui.available_width());
            if archived{
                if ui.button("이 대화를 보관함에서 꺼내기").clicked(){self.command(Job::Mutate,json!({"type":"thread.unarchive"}));}
                return;
            }
            self.voice_controls(ui);
            if running{self.queue_list(ui);}
            if !self.draft.attachments.is_empty(){
                let mut remove=None;
                ui.horizontal_wrapped(|ui|{
                    for (index,item) in self.draft.attachments.iter().enumerate(){
                        if button(ui,Icon::Close,s(item,"name"),true).clicked(){remove=Some(index);}
                    }
                });
                if let Some(index)=remove{
                    let a=self.draft.attachments.remove(index);
                    self.load(Job::Mutate,"attachments.delete",json!({"attachmentId":a["id"]}));
                }
            }
            self.composer_completion(ui,input_id,running);
            let shortcut=take_send(ui.ctx(),input_id,self.settings.prefs.send_shortcut,&self.draft.text);
            let mut output=egui::ScrollArea::vertical().max_height(137.).id_salt("draft").show(ui,|ui|{
                egui::TextEdit::multiline(&mut self.draft.text).id(input_id).desired_rows(3)
                    .desired_width(f32::INFINITY).frame(false).font(egui::FontId::proportional(15.))
                    .hint_text(if running{"다음 메시지를 대기열에 추가하세요"}else{"질문하거나 작업을 요청하세요"}).show(ui)
            }).inner;
            self.voice.selected(&mut output);
            self.commands.recall.observe(&output);
            let response=output.response;
            if self.focus{response.request_focus();self.focus=false;}
            self.commands.composer_focus=response.has_focus();
            send=shortcut&&response.has_focus();
            ui.add_space(3.);
            let compact=ui.available_width()<598.;
            let tiny=ui.available_width()<305.;
            let controls=|app:&mut App,ui:&mut Ui|{
                if button(ui,Icon::Paperclip,"",false).on_hover_text("파일 첨부").clicked() && !app.jobs.busy(Job::Attachment)
                    && let Some(file)=rfd::FileDialog::new().pick_file(){
                    app.load(Job::Attachment,"",json!(file));
                }
                if button(ui,Icon::More,"",false).on_hover_text("이 대화의 MCP 서버와 스킬").clicked(){app.open_agent_tools();}
                if tiny{app.voice_button(ui);}
                app.dispatch_options(ui,running);
                app.models(ui);
                if !tiny{app.model_options(ui);}
            };
            if compact{ui.horizontal(|ui|{controls(self,ui);});}
            ui.horizontal(|ui|{
                if !compact{controls(self,ui);}
                if tiny{
                    ui.menu_button(mode_label(&self.runtime),|ui|{
                        self.model_options(ui);
                        self.permission_control(ui);
                    });
                }else{self.permission_control(ui);}
                if ui.toggle_value(&mut self.plan,"계획").changed(){
                    self.command(Job::Mutate,json!({"type":"thread.interaction-mode.set","interactionMode":if self.plan{"plan"}else{"default"}}));
                }
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    let enabled=self.can_send_draft();
                    if !tiny{self.voice_button(ui);}
                    if ui.add_enabled_ui(enabled,|ui|primary(ui,Icon::Send,"").on_hover_text("전송")).inner.clicked(){send=true;}
                    send&=enabled;
                    if (running||rows(&self.detail,"subagents").iter().any(|t|t["completedAt"].is_null())) && button(ui,Icon::Stop,"",true).on_hover_text("작업 중지").clicked(){
                        self.command(Job::Mutate,json!({"type":"thread.stop"}));
                    }
                });
            });
            if self.runtime=="full-access"{ui.colored_label(error_color(),"전체 접근 모드에서는 명령을 자동으로 실행할 수 있습니다.");}
        });
        if send {
            self.send_message(running);
        }
    }

    fn permission_control(&mut self, ui: &mut Ui) {
        let old = self.runtime.clone();
        egui::ComboBox::from_id_salt("runtime")
            .width(95.)
            .selected_text(mode_label(&old))
            .show_ui(ui, |ui| {
                let entry = rows(&self.config, "providers")
                    .iter()
                    .find(|p| p["instanceId"] == self.provider);
                let policy = crate::settings::Policy::from_config(&self.config);
                if let Some(reason) = policy.ceiling() {
                    caption(ui, &reason);
                }
                for mode in [
                    "approval-required",
                    "auto-accept-edits",
                    "auto",
                    "full-access",
                ] {
                    if entry.is_some_and(|p| {
                        !rows(p, "supportedRuntimeModes").iter().any(|v| v == mode)
                    }) {
                        continue;
                    }
                    if policy.mode_denied(mode) {
                        ui.add_enabled(false, egui::Button::new(mode_label(mode)));
                    } else if let Some(reason) = self.settings.accounts.blocked(mode) {
                        ui.add_enabled(false, egui::Button::new(mode_label(mode)))
                            .on_disabled_hover_text(reason);
                    } else {
                        ui.selectable_value(&mut self.runtime, mode.into(), mode_label(mode));
                    }
                }
            });
        if self.runtime != old {
            self.command(
                Job::Mutate,
                json!({"type":"thread.runtime-mode.set","runtimeMode":self.runtime}),
            );
        }
    }

    fn models(&mut self, ui: &mut Ui) {
        let mut selected = None;
        let providers = rows(&self.config, "providers");
        let label = providers
            .iter()
            .find(|p| p["instanceId"] == self.provider)
            .and_then(|p| rows(p, "models").iter().find(|m| m["slug"] == self.model))
            .map(|m| s(m, "name"))
            .unwrap_or(&self.model);
        egui::ComboBox::from_id_salt("model")
            .selected_text(label)
            .truncate()
            .width(ui.available_width().clamp(72., 144.))
            .show_ui(ui, |ui| {
                for p in providers {
                    if p["enabled"] != true {
                        continue;
                    }
                    caption(ui, s(p, "displayName"));
                    if p["installed"] != true {
                        ui.label(RichText::new("CLI 설치 필요").color(muted()));
                    }
                    for m in rows(p, "models") {
                        if ui
                            .selectable_label(
                                p["instanceId"] == self.provider && m["slug"] == self.model,
                                s(m, "name"),
                            )
                            .clicked()
                        {
                            selected =
                                Some((s(p, "instanceId").to_string(), s(m, "slug").to_string()));
                        }
                    }
                }
            });
        if let Some((provider, model)) = selected {
            self.change_model(provider, model);
        }
    }

    pub fn send_message(&mut self, running: bool) {
        if matches!(
            s(&self.detail["thread"]["handoff"], "state"),
            "departing" | "departed"
        ) {
            return;
        }
        if self.side_slash() {
            return;
        }
        if !rows(&self.config, "providers").iter().any(|p| {
            p["instanceId"] == self.provider && p["installed"] == true && p["enabled"] == true
        }) {
            self.error = Some("선택한 제공자의 CLI를 먼저 설치하고 로그인해 주세요.".into());
            return;
        }
        self.commands.recall = Default::default();
        let draft = std::mem::take(&mut self.draft);
        let mut mode = self.delivery_mode(running);
        if !running && let Some(strategy) = self.worktree_strategy() {
            mode["workspaceStrategy"] = strategy;
        }
        self.command(Job::Send,json!({"type":"message.dispatch","createdBy":"user","creationSource":"web",
            "messageId":id(),"text":draft.text,"attachments":draft.attachments,"generateTitle":self.settings.prefs.auto_title,
            "modelSelection":self.selection(),"freshContext":self.queue.fresh,
            "dispatchMode":mode}));
        self.sending = Some((self.thread.clone(), draft));
        self.focus = true;
    }
}
