use super::*;
use crate::locale::tr;
use std::collections::HashMap;

mod approval;
mod minimum;

#[derive(Default)]
pub struct Answers {
    pub(super) private: super::private::Secret,
    request: String,
    approval: approval::Guard,
    minimum: minimum::Checks,
    // First and last consecutive egui passes belonging to this visit.
    visit: Option<(u64, u64, Option<egui::Id>)>,
    typed: HashMap<String, String>,
    selected: HashMap<String, Vec<String>>,
}

// The same wire decision can grant one operation or the entire current turn.
// Interpret only exact, known approval labels, never an arbitrary provider string.
fn scoped_accept(item: &Value, option: &Value) -> Option<&'static str> {
    if item["type"] != "approval_request" || option["decision"] != "accept" {
        return None;
    }
    match s(option, "label") {
        "Allow once" => Some(tr("Allow once", "한 번 허용")),
        "Allow for this turn" if item["requestKind"] == "permission" => {
            Some(tr("Allow for this turn", "이번 턴 동안 허용"))
        }
        _ => None,
    }
}

impl Answers {
    pub(super) fn draw(&mut self, ui: &mut Ui, item: &Value) -> Option<Value> {
        let req = s(item, "id");
        if req != self.request {
            *self = Self {
                request: req.into(),
                ..Self::default()
            };
            for q in rows(item, "questions") {
                if let Some(initial) = q["initialAnswer"].as_str() {
                    self.typed.insert(s(q, "id").into(), initial.into());
                }
            }
        }
        // The scroll salt only isolates the scroll state, not its buttons.
        // Retire every old widget (including Stop) on return or response.
        // Keep unfinished ordinary answers, not a private value from another card.
        self.private = Default::default();
        let pass = ui.ctx().cumulative_pass_nr();
        let active = ui.is_enabled() && ui.memory(|m| m.allows_interaction(ui.layer_id()));
        // A same-id redraw can change the scope or shift a neighboring decision.
        // Retire the old press/focus even if the original choices return before release.
        let offer = (item["type"] == "approval_request").then(|| {
            rows(item, "options")
                .iter()
                .fold(egui::Id::new("approval"), |id, option| {
                    id.with((s(option, "decision"), scoped_accept(item, option)))
                })
        });
        let visit = match self.visit {
            Some((start, last, previous))
                if active && previous == offer && last.checked_add(1) == Some(pass) =>
            {
                start
            }
            _ => pass,
        };
        if visit == pass {
            self.approval = approval::Guard::default();
        }
        let checks = self.minimum.observe(item, &mut self.selected, pass);
        let gesture = if active && (offer.is_some() || checks.is_some()) {
            ui.input(|input| self.approval.observe(input))
        } else {
            approval::Gesture::None
        };
        let mut result = None;
        ui.push_id(("answer-visit", visit), |ui| card().show(ui,|ui|{
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui|{
                chip(ui,tr("Response required", "응답 필요"),accent());
                caption(ui,s(item,"requestKind"));
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    if button(ui,Icon::Stop,tr("Stop", "중지"),false).clicked(){result=Some(json!({"type":"thread.stop"}));}
                });
            });
            // The parent initially offers the old composer height. Measuring
            // against it here traps a new questionnaire in a 64pt viewport.
            // Let auto_shrink measure the actual content, bounded by both
            // the ordinary 210pt limit and room for the conversation above.
            let body_height=if item["type"]=="user_input_request" {
                (ui.clip_rect().height()-192.).clamp(64.,210.)
            } else {64.};
            egui::ScrollArea::vertical().id_salt(req).min_scrolled_height(body_height).max_height(210.).show(ui,|ui|{
                if item["type"]=="user_input_request"{
                    let mut answers=json!({});
                    let mut complete=true;
                    for q in rows(item,"questions"){
                        let key=s(q,"id");
                        let multi=q["multiSelect"]==true;
                        let minimum=minimum::limit(q);
                        ui.push_id(key,|ui|{
                            if let Some(title)=q["header"].as_str(){caption(ui,title);}
                            ui.label(s(q,"question"));
                            let answer=self.typed.entry(key.into()).or_default();
                            let chosen=self.selected.entry(key.into()).or_default();
                            for (index,option) in rows(q,"options").iter().enumerate(){
                                let label=s(option,"label");
                                let value=option["value"].as_str().unwrap_or(label);
                                let hint=s(option,"description");
                                if multi{
                                    let mut marked=chosen.iter().any(|s|s==value);
                                    let toggle=minimum::control(ui,minimum.and(checks),index,|ui|{
                                        ui.checkbox(&mut marked,label).on_hover_text(hint)
                                    });
                                    if toggle.changed() && (minimum.is_none() || gesture.permits(&toggle)){
                                        if marked{chosen.push(value.to_owned());}else{chosen.retain(|v|v!=value);}
                                    }
                                }else{ui.radio_value(answer,value.to_owned(),label).on_hover_text(hint);}
                            }
                            if q["allowCustomAnswer"]==true||rows(q,"options").is_empty(){
                                ui.add(egui::TextEdit::singleline(answer).hint_text(tr("Type your answer", "직접 입력")).desired_width(f32::INFINITY));
                            }
                            if let Some(min)=minimum {
                                complete &= minimum::ready(ui,item,q,chosen,min);
                            }
                            let mut all=chosen.clone();
                            if !answer.trim().is_empty(){all.push(answer.trim().to_string());}
                            let min=q["minSelections"].as_u64().unwrap_or(1) as usize;
                            if (q["required"]!=false||!all.is_empty())&&all.len()<min{complete=false;}
                            answers[key]=if multi{json!(all)}else{json!(answer.trim())};
                        });
                    }
                    let submit = if rows(item, "questions").len() > 1 {
                        tr("Submit answers", "답변 보내기")
                    } else {
                        tr("Submit answer", "답변 보내기")
                    };
                    let response=minimum::control(ui,checks,0,|ui|{
                        ui.add_enabled(complete,egui::Button::new(submit))
                    });
                    if response.clicked() && (checks.is_none() || gesture.permits(&response)){
                        result=Some(json!({"type":"runtime-request.respond","requestId":req,"answers":answers}));
                    }
                }else{
                    ui.monospace(s(item,"prompt"));
                    ui.horizontal_wrapped(|ui|{
                        for option in rows(item,"options"){
                            let choice=s(option,"decision");
                            let label = match choice {
                                "decline" => tr("Decline", "거절"),
                                "accept" => scoped_accept(item, option).unwrap_or_else(|| tr("Approve", "한 번 허용")),
                                "acceptForSession" => tr("Always allow this session", "세션 동안 허용"),
                                "cancel" => tr("Cancel", "취소"),
                                _ => s(option,"label"),
                            };
                            let response = button(ui,if choice.starts_with("accept"){Icon::Check}else{Icon::Close},label,choice=="accept");
                            let approval = offer.is_some() && matches!(choice, "accept" | "acceptForSession");
                            if response.clicked() && (!approval || gesture.permits(&response)){
                                result=Some(json!({"type":"runtime-request.respond","requestId":req,"decision":choice}));
                            }
                        }
                    });
                }
            });
        }));
        self.visit = (active && result.is_none()).then_some((visit, pass, offer));
        result
    }
}

#[cfg(test)]
mod tests;
