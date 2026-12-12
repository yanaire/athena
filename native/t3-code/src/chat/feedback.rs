use super::*;

pub(super) fn card_view(ui: &mut Ui, item: &Value, config: &Value, busy: bool) -> Option<Value> {
    let id = ui.id().with("feedback-text");
    let mut include = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut answer = None;
    let preview = &item["preview"];
    let destination = config["feedbackDestination"].as_str();
    card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            chip(ui, "T3 Code 피드백", accent());
            ui.strong(s(preview, "subject"));
            caption(ui, s(preview, "kind"));
        });
        for (key, title) in [
            ("expected", "기대 동작"),
            ("actual", "실제 동작"),
            ("workaround", "우회 방법"),
        ] {
            if !s(preview, key).is_empty() {
                ui.strong(title);
                ui.label(s(preview, key));
            }
        }
        if item["feedbackStatus"] != "pending" {
            caption(
                ui,
                match s(item, "feedbackStatus") {
                    "sent" => "보냈습니다.",
                    "declined" => "거절했습니다.",
                    _ => "외부로 전송되지 않았습니다.",
                },
            );
            return;
        }
        if let Some(dest) = destination {
            caption(ui, &format!("전송 대상  {dest}"));
        } else {
            caption(ui, "이 기기에만 저장합니다.");
        }
        if item["conversationTrace"].is_object() {
            ui.checkbox(&mut include, "관련 대화 내용 포함");
        }
        let trace = if include {
            &item["conversationTrace"]
        } else {
            &preview["trace"]
        };
        if trace.is_object() {
            ui.collapsing("포함할 기록 보기", |ui| {
                for row in rows(trace, "entries") {
                    let label = match s(row, "type") {
                        "tool" => s(row, "tool"),
                        "user" => "나",
                        _ => "도우미",
                    };
                    if row["text"].is_string() {
                        ui.strong(label);
                        ui.label(s(row, "text"));
                    } else if let Some(len) = row["length"].as_u64() {
                        caption(ui, &format!("{label} · {len}자"));
                    } else {
                        caption(ui, &format!("{label} · {}", s(row, "outcome")));
                    }
                }
                if trace["truncated"] == true {
                    caption(ui, "일부 항목은 길이 제한으로 생략되었습니다.");
                }
            });
        }
        let disabled = config["settings"]["agentFeedback"]["mode"] == "off";
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !busy && !disabled,
                    egui::Button::new(if destination.is_some() {
                        "피드백 보내기"
                    } else {
                        "보고서 저장"
                    }),
                )
                .clicked()
            {
                answer = Some("send");
            }
            if ui.add_enabled(!busy, egui::Button::new("거절")).clicked() {
                answer = Some("decline");
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(id, include));
    answer.map(|value|json!({"threadId":item["threadId"],"turnItemId":item["id"],"answer":value,"includeConversation":include}))
}
