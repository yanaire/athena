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
mod assistant_message;
mod attachments;
mod command_row;
mod composer_layout;
mod copy_button;
mod landing;
mod pages;
mod reply_copy;
mod session_note;
mod suggestion_row;
pub(crate) use pages::Pages;
mod feedback;
mod file_link;
mod guest;
mod permissions;
mod private;
mod rewind;
pub use guest::Guest;
mod handoff;
mod home;
pub use handoff::MoveDialog;
pub use rewind::{Rewind, stored_drafts};
mod related;
pub use answers::Answers;
pub use related::Related;
mod models;
mod queue;
pub use queue::Queue;
mod reading;
mod timeline;
mod timeline_end;
mod turns;
mod user_message;
mod working;

// The fork uses the same localized permission names in the composer,
// its mode picker, and the model panel. Never label an unrecognized mode
// as supervised.
pub(crate) fn known_mode_label(mode: &str) -> Option<&'static str> {
    use crate::locale::tr;
    match mode {
        "approval-required" => Some(tr("Supervised", "감독")),
        "auto-accept-edits" => Some(tr("Auto-accept edits", "편집 자동 수락")),
        "auto" => Some(tr("Auto", "자동")),
        "full-access" => Some(tr("Full access", "전체 액세스")),
        _ => None,
    }
}

fn mode_label(mode: &str) -> &'static str {
    known_mode_label(mode).unwrap_or_else(|| crate::locale::tr("Unavailable", "사용 불가"))
}

// The hint is painted by TextEdit but never sizes its editable galley.
// Keep two 22.75 pt lines, or three compact lines in the same 48 pt interior.
fn composer_hint(ui: &Ui, margin: Margin, running: bool) -> egui::WidgetText {
    use egui::emath::GuiRounding as _;
    let label = if running {
        crate::locale::tr(
            "Queue a follow-up message",
            "다음 메시지를 대기열에 추가하세요",
        )
    } else {
        crate::locale::tr(
            "Ask anything. @ files, /model to change models",
            "무엇이든 물어보세요. @ 파일, /model 모델 선택",
        )
    };
    // Allow the 1 pt inset and a raster pixel of overhang on each side.
    let width = (ui.available_width() - margin.sum().x).max(24.)
        - 2.
        - 2. / ui.painter().pixels_per_point();
    let font = heading::font(ui.painter(), 14., false);
    let layout = |height| {
        let mut job = egui::text::LayoutJob::simple(label.into(), font.clone(), muted(), width);
        job.sections[0].format.line_height = Some(height);
        job.wrap.max_rows = 3;
        ui.painter().layout_job(job)
    };
    let mut hint = layout(22.75);
    if hint.rows.len() > 2 {
        hint = layout(16.);
    }
    // TextEdit anchors the hint at the text cursor. Align the visible ink
    // inside its own inset without nudging the real caret or the scroll area.
    let g = std::sync::Arc::make_mut(&mut hint);
    let center = if g.rows.len() == 1 { 12. } else { 24. };
    let shift = vec2(1., center - g.mesh_bounds.center().y).round_to_pixels(g.pixels_per_point);
    for row in &mut g.rows {
        row.pos += shift;
    }
    g.mesh_bounds = g.mesh_bounds.translate(shift);
    hint.into()
}

fn card() -> Frame {
    Frame::new()
        .fill(surface())
        .corner_radius(12)
        .inner_margin(14)
        .stroke(Stroke::new(1_f32, border()))
}

#[cfg(test)]
mod pending_tests;
#[cfg(test)]
mod settings_input_tests;

// Settings, handoff and rewind render after the chat. Even a modal does not
// own keyboard focus yet on its first frame. Give only the
// underlying composer a disabled widget namespace, so a previously open
// overflow popup cannot run callbacks on an independent foreground layer.
// Keep the editor's explicit id (selection and undo) and defer its focus.
fn dialog_cover(ui: &Ui, editor: egui::Id, focus: &mut bool) -> egui::UiBuilder {
    ui.memory_mut(|memory| {
        *focus |= memory.has_focus(editor);
        memory.surrender_focus(editor);
    });
    egui::UiBuilder::new()
        .id_salt("composer-behind-settings")
        .disabled()
}

// Dialogs are painted after chat. Isolate the underlying card on their
// very first frame, before egui knows that a modal owns input.
fn pending_card(
    ui: &mut Ui,
    answers: &mut Answers,
    request: &Value,
    config: &Value,
    private_enabled: bool,
    covered: bool,
) -> Option<Value> {
    let mut draw = |ui: &mut Ui| {
        if request["type"] == "secret_request" {
            answers.private_card(ui, request, config, private_enabled)
        } else {
            answers.draw(ui, request)
        }
    };
    if covered {
        let guard = egui::UiBuilder::new()
            .id_salt("pending-behind-dialog")
            .disabled();
        ui.scope_builder(guard, draw);
        None
    } else {
        draw(ui)
    }
}

// A refreshed projection arrives before keyboard shortcuts, while egui can
// still report focus on the previous frame's composer. A pending request owns
// input even when its matching card hasn't arrived in the timeline yet.
struct PendingInput<'a> {
    blocks_send: bool,
    card: Option<&'a Value>,
}

fn pending_input(detail: &Value) -> PendingInput<'_> {
    let request = rows(detail, "runtimeRequests")
        .iter()
        .find(|r| r["status"] == "pending");
    let items = rows(detail, "turnItems");
    let card = request
        .and_then(|r| items.iter().find(|t| t["id"] == r["id"]))
        .or_else(|| {
            items
                .iter()
                .find(|t| t["secretStatus"] == "pending" && t["completedAt"].is_null())
        });
    PendingInput {
        blocks_send: request.is_some() || card.is_some(),
        card,
    }
}

// Either projection can arrive first. The server also summarizes inline
// guest-link cards here. Only a matching live link in the actual timeline
// is known not to replace the composer; never infer it from "userOnly".
pub(crate) fn prompt_pending(summary: &Value, detail: &Value) -> bool {
    if pending_input(detail).blocks_send {
        return true;
    }
    let request = &summary["pendingRuntimeRequest"];
    if request.is_null() {
        return false;
    }
    let id = s(request, "id");
    if id.is_empty() || request["userOnly"] != true {
        return true;
    }
    let mut matching = rows(detail, "turnItems").iter().filter(|t| t["id"] == id);
    !matching.next().is_some_and(|item| {
        item["type"] == "link_request"
            && item["linkStatus"] == "pending"
            && item["completedAt"].is_null()
            && matching.next().is_none()
    })
}

impl App {
    pub(crate) fn awaiting_composer_reply(&self) -> bool {
        prompt_pending(
            self.command_target().map_or(&Value::Null, |t| t.row),
            &self.detail,
        )
    }
}

// For mapped prose, navigation and painting share the same visible text.
// Don't search the destination of a link as if it were part of the label.
pub(crate) fn visible_find_text(item: &Value) -> Option<std::borrow::Cow<'_, str>> {
    match s(item, "type") {
        "user_message" if user_message::plain(item) => Some(s(item, "text").into()),
        "assistant_message" => crate::markdown::answer_text(
            s(item, "text"),
            item["streaming"] == false && item["status"] == "completed",
        ),
        "proposed_plan" if item["status"] == "completed" && item["streaming"] == false => {
            crate::markdown::plan::searchable(s(item, "markdown"))
        }
        _ => None,
    }
}

// Shared with Find: queued input belongs to the queue editor until its
// run ends, so there is no corresponding row to scroll to in this pass.
pub(crate) fn hidden_queued_turn(detail: &Value, item: &Value) -> bool {
    item["type"] == "user_message"
        && item["inputIntent"] == "queued_turn"
        && rows(detail, "runs")
            .iter()
            .any(|r| r["id"] == item["runId"] && r["completedAt"].is_null())
}

impl App {
    pub fn chat(&mut self, ui: &mut Ui) {
        if self.detail.is_null() {
            if landing::show(self, ui) {
                self.hidden = false;
            }
            return;
        }
        let lane = ui.available_rect_before_wrap();
        self.commands.place_find(ui, lane);
        let rect = if self.tools.inline_outputs(ui.ctx(), self.commands.maximized)
            && (360.0..435.0).contains(&lane.width())
        {
            // The research split keeps its desktop gutters at the 360pt minimum.
            lane.shrink2(vec2(48., 0.))
        } else {
            self.settings
                .prefs
                .chat_width
                .lane(lane, ui.ctx().content_rect().width())
        };
        let pending = pending_input(&self.detail).card.cloned();
        let id = ui.id().with(("input-height", pending.is_some()));
        let height = ui
            .data(|d| d.get_temp::<f32>(id))
            .unwrap_or(112.)
            .min(rect.height() - 88.);
        let intro = home::intro::placement(self, rect, height);
        let top = intro.unwrap_or_else(|| composer_layout::footer(self, ui, rect) - height);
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
            let covered = self.composer_covered();
            if let Some(answer) = pending_card(
                &mut input,
                &mut self.reply,
                &request,
                &self.config,
                !self.jobs.busy(Job::Mutate),
                covered,
            ) {
                if request["type"] == "secret_request" {
                    self.load(
                        Job::Mutate,
                        "secrets.answerRequest",
                        json!({"threadId":self.thread,"turnItemId":request["id"],"answer":answer}),
                    );
                } else {
                    self.command(Job::Mutate, answer);
                }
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
        if intro.is_none() && !moved && actual <= height + 0.5 {
            self.stash_shoulder(ui, &mut space);
            session_note::show(self, ui, &mut space);
        }
        let mut area = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("messages")
                .ui_stack_info(assistant_message::timeline_info(
                    ui,
                    composer_id(&self.thread),
                ))
                .max_rect(space)
                .layout(Layout::top_down(Align::Min)),
        );
        area.set_clip_rect(space.intersect(ui.clip_rect()));
        crate::commands::areas::conversation(
            &area,
            composer,
            composer_id(&self.thread),
            self.generation,
        );
        if intro.is_some() && self.sending.is_none() {
            home::intro::hero(&mut area, self.project_row());
            // Wait for the new composer measurement before adding hot areas.
            if !moved && actual <= height + 0.5 {
                home::intro::controls(self, ui, composer);
            }
        } else if home::idle(&self.detail) && self.sending.is_none() {
            home::message(&mut area);
        } else {
            self.timeline(&mut area, ui);
        }
    }

    fn timeline(&mut self, ui: &mut Ui, canvas: &mut Ui) {
        let mut pages = std::mem::take(&mut self.pages);
        let mut opened = None;
        let mut recorded = None;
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
        // Suspend following for the one frame that consumes a find request.
        // Otherwise the bottom anchor can undo centering a matching reply.
        let from_find = self.prepare_find_jump(ui.ctx());
        let reveal = from_find
            || self.commands.scroll_to.as_deref().is_some_and(|id| {
                rows(&self.detail, "turnItems").iter().any(|item| {
                    item["id"] == id && item["type"] == "user_message" && user_message::plain(item)
                })
            });
        let copy_targets = reply_copy::targets(
            &self.detail,
            s(&self.config["environment"], "environmentId"),
            &self.thread,
            self.generation,
        );
        let covered = self.commands.find
            || self.commands.scroll_to.is_some()
            || self.composer_covered()
            || self.commands.palette
            || self.commands.picker.open()
            || self.outputs_sheet_layout(ui.ctx());
        let navigation_blocked = covered
            || self.commands.ime_active()
            || self.awaiting_composer_reply()
            || self.permission_pending()
            || self.rename.is_some()
            || self.stash_open
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open();
        let mut turns = turns::Turns::begin(
            canvas,
            ui,
            &self.detail,
            turns::Visit {
                environment: s(&self.config["environment"], "environmentId"),
                project: &self.project,
                thread: &self.thread,
                generation: self.generation,
                clock: self.jobs.provider_clock(),
                archived: self.archived,
            },
            navigation_blocked,
        );
        let mut groups = command_row::group::Groups::prepare(self, ui, navigation_blocked);
        let reveal = reveal || groups.anchor() || turns.as_ref().is_some_and(turns::Turns::jumping);
        let working = working::current(self);
        let mut reading = reading::Reading::begin(self, ui, navigation_blocked || reveal);
        let scroll = reading.messages(&self.thread, reveal).show(ui,|ui|{
                ui.set_width(ui.available_width());
                // Keep the first row below the find bar, including at offset zero.
                ui.add_space(if self.commands.find { 60. } else { 24. });
                self.inherited_history(ui);
                let found=self.timeline_matches(&self.detail);
                for (slot,(item,copy)) in rows(&self.detail,"turnItems").iter().zip(copy_targets).enumerate(){
                    let kind=s(item,"type");
                    if hidden_queued_turn(&self.detail,item){continue;}
                    if groups.hidden(ui, slot) { continue; }
                    let bounds=std::cell::Cell::new(None);
                    let mark=found.mark(slot,self.commands.find_index,from_find,&bounds);
                    let rendered=ui.push_id(s(item,"id"),|ui|match kind{
                        "user_message" if user_message::plain(item)=>{
                            let visit=user_message::Visit{
                                environment:s(&self.config["environment"],"environmentId"),
                                thread:&self.thread,
                                generation:self.generation,
                                reveal:self.commands.scroll_to.as_deref()==Some(s(item,"id")),
                            };
                            if user_message::bubble(ui,item,can_rewind,visit,mark){
                                rewind=Some(item.clone());
                            }
                            ui.add_space(10.);
                        }
                        "user_message"=>{
                            Frame::new().fill(side()).corner_radius(11).inner_margin(Margin::symmetric(16,12)).show(ui,|ui|{
                                ui.set_min_width((ui.available_width()-1.).max(20.));
                                ui.horizontal(|ui|{
                                    let guest=&item["context"]["guest"];
                                    if guest.is_object(){
                                        chip(ui,crate::locale::tr("Guest", "게스트"),accent());
                                        ui.strong(s(guest,"name"));
                                    }else{ui.label(RichText::new(match s(item,"createdBy"){"agent"=>crate::locale::tr("Agent", "에이전트"),"system"=>crate::locale::tr("System", "시스템"),_=>crate::locale::tr("You", "나")}).color(muted()).size(12.));}
                                    if item["inputIntent"]=="queued_turn"{chip(ui,crate::locale::tr("Canceled", "취소됨"),muted());}
                                    if matches!(s(item,"inputIntent"),"steer"|"promoted_queued_to_steer"){chip(ui,crate::locale::tr("Steer", "추가 지시"),accent());}
                                    if item["freshContext"]==true{chip(ui,crate::locale::tr("Fresh context", "새 컨텍스트"),muted());}
                                    if can_rewind&&item["inputIntent"]=="turn_start"&&ui.small_button(crate::locale::tr("Edit from here", "여기서 수정")).clicked(){
                                        rewind=Some(item.clone());
                                    }
                                });
                                let text=item["context"]["guest"]["text"].as_str().unwrap_or_else(||s(item,"text"));
                                if !text.is_empty(){ui.label(RichText::new(text).size(15.));}
                                for a in rows(item,"attachments"){
                                    if ui.link(s(a,"name")).on_hover_text(crate::locale::tr("Save attachment", "첨부 파일 저장")).clicked(){export=Some(a.clone());}
                                }
                            });
                            ui.add_space(8.);
                        }
                        "assistant_message"=>{
                            let reading=(self.settings.prefs.voice.speaker!="off"&&item["streaming"]!=true)
                                .then(||self.reading(s(item,"id")));
                            let reply=assistant_message::show(
                                ui,item,rows(&self.detail,"turnItems"),assistant_message::Decor{
                                    copy,mark,
                                    fork_owner:&||self.reply_fork_owner(s(item,"id")),
                                    code_owner:egui::Id::new((
                                        "reply-code",self.generation,
                                        s(&self.config["environment"],"environmentId"),
                                        &self.project,&self.thread,s(item,"id"),s(item,"messageId")
                                    )),
                                },reading,
                                self.detail["thread"]["lineage"]["sideChat"]!=true,
                                |ui|self.provider_label(ui,item),
                            );
                            if let Some(file)=reply.file{opened=Some(file_link::reply(s(item,"text"),file));}
                            if reply.listen{speak=Some((s(item,"id").to_owned(),s(item,"text").to_owned()));}
                            if let Some(owner)=reply.fork{fork=Some((owner,s(item,"id").to_owned()));}
                            if reply.side{side_question=Some(s(item,"text").to_owned());}
                            ui.add_space(14.);
                        }
                        "system_notice"=>{caption(ui,s(item,"message"));}
                        "error"=>{ui.colored_label(error_color(),s(&item["failure"],"message"));}
                        "command_execution" if self.settings.prefs.show_tools=>{
                            command_row::show(ui,item,self);
                        }
                        "reasoning"|"command_execution"|"todo_list"|"file_change"|"proposed_plan"=>{
                            let mut from_activity=None;
                            self.activity_row(ui,item,&mut from_activity,&mut use_plan,&mut recorded,mark);
                            if let Some(file)=from_activity{opened=Some((file,None));}
                        }
                        "handoff_request"=>{
                            card().show(ui,|ui|{
                                ui.strong(crate::locale::tr("Thread transfer request", "대화 이동 요청"));
                                if let Some(label)=item["label"].as_str(){caption(ui,label);}
                                match s(item,"handoffStatus"){
                                    "pending"=>{ui.horizontal_wrapped(|ui|{
                                        if primary(ui,Icon::Arrow,crate::locale::tr("Choose destination", "대상 선택")).clicked(){move_request=Some(item.clone());}
                                        if ui.button(crate::locale::tr("Decline", "거절")).clicked(){refuse_move=Some(item["id"].clone());}
                                    });}
                                    "accepted"=>caption(ui,&crate::locale::message!("Accepted · {}", "승인됨 · {}",s(item,"acceptedLabel"))),
                                    "declined"=>caption(ui,crate::locale::tr("Declined", "거절됨")),
                                    _=>caption(ui,crate::locale::tr("Canceled", "취소됨")),
                                }
                            });
                        }
                        "link_request"=>{
                            card().show(ui,|ui|{
                                ui.strong(crate::locale::tr("Environment connection request", "다른 환경 연결 요청"));
                                ui.label(s(item,"reason"));
                                if let Some(target)=item["url"].as_str().or(item["hint"].as_str()).or(item["environmentId"].as_str()){
                                    caption(ui,target);
                                }
                                match s(item,"linkStatus"){
                                    "pending"=>if primary(ui,Icon::Arrow,crate::locale::tr("Review permissions", "권한 검토")).clicked(){link_request=Some(item.clone());},
                                    "linked"=>{ui.label(crate::locale::message!("Connected · {}", "연결됨 · {}",s(item,"linkedLabel")));},
                                    "failed"=>{ui.colored_label(error_color(),s(item,"failure"));},
                                    "declined"=>caption(ui,crate::locale::tr("Declined", "거절됨")),
                                    _=>caption(ui,crate::locale::tr("Canceled", "취소됨")),
                                }
                            });
                        }
                        "feedback_request"=>{
                            if let Some(answer)=feedback::card_view(ui,item,&self.config,self.jobs.busy(Job::Mutate)){feedback=Some(answer);}
                        }
                        "secret_request"=>{
                            ui.horizontal_wrapped(|ui|{
                                let state=match s(item,"secretStatus"){"saved"=>crate::locale::tr("Delivered", "전달됨"),"declined"=>crate::locale::tr("Declined", "거절됨"),"pending"=>crate::locale::tr("Awaiting input", "입력 대기"),_=>crate::locale::tr("Canceled", "취소됨")};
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
                                        "completed"=>crate::locale::tr("Completed", "완료"),"interrupted"=>crate::locale::tr("Stopped", "중지됨"),"failed"=>crate::locale::tr("Failed", "실패"),"cancelled"=>crate::locale::tr("Canceled", "취소됨"),"waiting"=>crate::locale::tr("Pending", "대기 중"),_=>crate::locale::tr("Working", "작업 중"),
                                    };
                                    if busy{ui.spinner();}
                                    chip(ui,label,if item["status"]=="failed"{error_color()}else{accent()});
                                    ui.strong(item["title"].as_str().unwrap_or(crate::locale::tr("Subtask", "하위 작업")));
                                    if let Some(target)=item["childThreadId"].as_str()
                                        &&button(ui,Icon::Chat,crate::locale::tr("Open thread", "대화 열기"),false).clicked(){
                                        open_agent=Some(target.to_owned());
                                    }
                                    let remote=&item["remoteChild"];
                                    if remote["threadId"].is_string(){
                                        if button(ui,Icon::Chat,s(remote,"label"),false).on_hover_text(crate::locale::tr("View thread in connected environment", "연결된 환경에서 대화 보기")).clicked(){
                                            open_remote=Some(remote.clone());
                                        }
                                        if remote["stoppedThere"]==false{ui.small(crate::locale::tr("Requesting remote stop", "원격 중지 요청 중"));}
                                    }
                                    if busy&&(item["origin"]=="app_owned"||item["driver"]=="claudeAgent")&&button(ui,Icon::Stop,crate::locale::tr("Stop", "중지"),false).clicked(){
                                        stop_agent=Some(json!({"type":"subagent.stop","runId":item["runId"],"subagentId":item["subagentId"]}));
                                    }
                                });
                                if let Some(task)=rows(&self.detail,"subagents").iter().find(|v|v["id"]==item["subagentId"]){
                                    let wf=&task["workflow"];
                                    if wf.is_object(){
                                        ui.horizontal_wrapped(|ui|{
                                            chip(ui,wf["name"].as_str().unwrap_or(crate::locale::tr("Workflow", "워크플로")),muted());
                                            if let Some(count)=wf["totalTokens"].as_u64(){ui.small(crate::locale::message!("{count} tokens", "{count} 토큰"));}
                                            if let Some(count)=wf["toolCalls"].as_u64(){ui.small(crate::locale::message!("Tool calls: {count}", "도구 {count}회"));}
                                            if let Some(ms)=wf["durationMs"].as_u64(){ui.small(crate::locale::message!("{:.1}s", "{:.1}초",ms as f64/1000.));}
                                        });
                                    }
                                    if busy&&let Some(progress)=task["progress"].as_str().filter(|s|*s!=task["title"]){ui.label(progress);}
                                }
                                let details=ui.collapsing(if item["result"].is_string(){crate::locale::tr("Request and result", "요청과 결과")}else{crate::locale::tr("Request", "요청 내용")},|ui|{
                                    ui.label(s(item,"prompt"));
                                    if let Some(result)=item["result"].as_str(){
                                        ui.separator();
                                        if let Some(file)=crate::markdown::render(ui,result){opened=Some((file,None));}
                                    }
                                });
                                groups.observe_agent(ui,item,&details.header_response);
                            });
                        }
                        "dynamic_tool" if pages::reference(item).is_some()=>{
                            pages.show(ui,&self.jobs,&self.thread,item);
                        }
                        "checkpoint"=>{
                            if button(ui,Icon::Branch,&crate::locale::message!("{} · Files changed: {}", "{} · 변경 파일 {}개",item["title"].as_str().unwrap_or(crate::locale::tr("Checkpoint", "체크포인트")),rows(item,"files").len()),false).clicked(){
                                turn=rows(&self.detail,"checkpoints").iter().find(|cp|cp["id"]==item["checkpointId"]).and_then(|cp|cp["appRunOrdinal"].as_u64());
                            }
                        }
                        "approval_request"|"user_input_request"=>{if item["completedAt"].is_string(){caption(ui,s(item,"prompt"));}}
                        _=>{if let Some(text)=item["text"].as_str().or(item["title"].as_str()){ui.label(text);}}
                    });
                    reading.row(ui, slot, rendered.response.rect);
                    if let Some(nav) = turns.as_mut() {
                        nav.row(ui, slot, rendered.response.rect);
                    }
                    if self.commands.scroll_to.as_deref()==Some(s(item,"id")){
                        if from_find && let Some(rect)=bounds.get() {
                            // The one-line find bar covers the top edge of the lane.
                            let viewport=ui.clip_rect();
                            if rect.top()<viewport.top()+52. || rect.bottom()>viewport.bottom(){
                                ui.scroll_to_rect(rect, Some(Align::Center));
                            }
                        } else {
                            rendered.response.scroll_to_me(Some(Align::Center));
                        }
                        self.commands.scroll_to=None;
                    }
                    working::show(ui, working.as_ref(), slot);
                }
                ui.add_space(8.);
            });
        timeline_end::show(
            ui,
            &scroll,
            egui::Id::new((
                self.generation,
                &self.project,
                s(&self.config["environment"], "environmentId"),
            )),
            composer_id(&self.thread),
            covered,
        );
        reading.finish(ui, self, &scroll);
        if let Some(nav) = turns {
            nav.show(canvas, &scroll, composer_id(&self.thread));
        }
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
        if let Some((owner, item)) = fork {
            self.fork_response(owner, item);
        }
        if let Some(body) = side_question {
            self.fork_thread(
                true,
                None,
                Some(format!("> {}\n\n", body.replace('\n', "\n> "))),
            );
        }
        if let Some(intent) = use_plan {
            self.draft_plan(ui.ctx(), intent);
        }
        if let Some(n) = turn {
            self.show_checkpoint(n);
        }
        if let Some((file, line)) = opened {
            if self.tools.dirty() {
                self.error = Some(
                    crate::locale::tr(
                        "Save your edited file first.",
                        "편집 중인 파일을 먼저 저장해 주세요.",
                    )
                    .into(),
                );
            } else {
                self.tools.panel = Panel::Files;
                self.read_panel_file(file.split('#').next().unwrap_or_default(), line);
            }
        } else if let Some(target) = recorded {
            self.open_recorded_change(ui.ctx(), target);
        }
    }

    pub(crate) fn composer_covered(&self) -> bool {
        self.settings.visible || self.moving.is_some() || self.rewind.is_some()
    }

    pub(crate) fn can_send_draft(&self) -> bool {
        !self.composer_covered()
            && !self.stash_open
            && (!self.draft.text.trim().is_empty() || !self.draft.attachments.is_empty())
            && self.sending.is_none()
            && !self.jobs.busy(Job::Mutate)
            && !self.jobs.busy(Job::Attachment)
            && !self.voice.busy()
            && !self.awaiting_composer_reply()
            && !self.permission_pending()
    }

    fn composer_completion(&mut self, ui: &mut Ui, input_id: egui::Id, running: bool) {
        if !self.draft.attachments.is_empty()
            || self.sending.is_some()
            || self.jobs.busy(Job::Attachment)
            || self.voice.busy()
            || self.commands.palette
            || self.commands.picker.open()
            || self.composer_covered()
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
            || self.queue.fresh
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
        let owner = egui::Id::new((
            "composer-suggestion",
            s(&self.config["environment"], "environmentId"),
            &self.project,
            &self.thread,
            self.generation,
            &self.provider,
            &self.model,
            self.jobs.provider_clock(),
            run,
            &text,
        ));
        match suggestion_row::show(ui, input_id, owner, &text, self.commands.ime_active()) {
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
        if self.composer_covered() {
            let cover = dialog_cover(ui, input_id, &mut self.focus);
            ui.scope_builder(cover, |ui| self.composer_body(ui, input_id));
        } else {
            self.composer_body(ui, input_id);
        }
    }

    fn composer_body(&mut self, ui: &mut Ui, input_id: egui::Id) {
        let covered = self.composer_covered();
        let running = rows(&self.detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null());
        let archived = self.detail["thread"]["archivedAt"].is_string();
        let mut send = false;
        composer_layout::frame(ui.visuals().dark_mode).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            ui.set_min_width(ui.available_width());
            if archived {
                if ui
                    .button(crate::locale::tr(
                        "Restore this thread from the archive",
                        "이 대화를 보관함에서 꺼내기",
                    ))
                    .clicked()
                {
                    self.command(Job::Mutate, json!({"type":"thread.unarchive"}));
                }
                return;
            }
            self.render_permission_sync(ui);
            self.voice_controls(ui);
            if running {
                self.queue_list(ui);
            }
            self.draft_attachments(ui);
            // The completion handlers also consider *last* frame's focus.
            // Do not consume any keys belonging to the settings editor.
            let shortcut = if !covered && self.stash_open {
                // Background Enter must neither send nor choose a hidden row.
                // Shift+Enter remains an ordinary editing gesture.
                take_send(ui.ctx(), input_id, crate::settings::SendShortcut::Enter, "");
                false
            } else {
                !covered && {
                    self.commands
                        .paths
                        .before(ui.ctx(), input_id, &self.draft.text);
                    self.model_command_input(ui.ctx(), input_id);
                    self.composer_completion(ui, input_id, running);
                    take_send(
                        ui.ctx(),
                        input_id,
                        self.settings.prefs.send_shortcut,
                        &self.draft.text,
                    )
                }
            };
            let mut output = egui::ScrollArea::vertical()
                .max_height(137.)
                .id_salt("draft")
                .show(ui, |ui| {
                    let margin = Margin::symmetric(8, 3);
                    egui::TextEdit::multiline(&mut self.draft.text)
                        .id(input_id)
                        .interactive(!covered)
                        .desired_rows(2)
                        .min_size(vec2(0., 54.))
                        .margin(margin)
                        .desired_width(f32::INFINITY)
                        .frame(false)
                        .font(egui::FontId::proportional(14.))
                        .hint_text(composer_hint(ui, margin, running))
                        .show(ui)
                })
                .inner;
            self.observe_draft_editor(&output.response);
            self.voice.selected(&mut output);
            self.commands.recall.observe(&output);
            self.model_command_menu(&output);
            self.path_command_menu(&output);
            let response = output.response;
            if self.focus && !covered {
                response.request_focus();
                self.focus = false;
            }
            self.commands.composer_focus = response.has_focus();
            send = composer_layout::rail(self, ui, running, shortcut && response.has_focus());
            if self.stash_open && response.changed() {
                self.stash_open = false;
            }
            if self.runtime == "full-access" {
                ui.colored_label(
                    error_color(),
                    crate::locale::tr(
                        "Full access allows commands to run automatically.",
                        "전체 접근 모드에서는 명령을 자동으로 실행할 수 있습니다.",
                    ),
                );
            }
        });
        if send {
            self.send_message(running);
        }
    }

    pub fn send_message(&mut self, running: bool) {
        if self.composer_covered() || self.awaiting_composer_reply() || self.permission_pending() {
            return;
        }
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
            self.error = Some(
                crate::locale::tr(
                    "Install the selected provider’s CLI and sign in first.",
                    "선택한 제공자의 CLI를 먼저 설치하고 로그인해 주세요.",
                )
                .into(),
            );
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
