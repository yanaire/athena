//! Small controls shared by task, workflow and project editors.
use super::*;

pub(crate) mod keybindings;

pub(crate) fn text(
    ui: &mut Ui,
    value: &mut Value,
    key: &str,
    hint: &str,
    width: f32,
) -> egui::Response {
    let mut current = s(value, key).to_string();
    let response = ui.add(
        egui::TextEdit::singleline(&mut current)
            .margin(egui::Margin::symmetric(9, 7))
            .hint_text(hint)
            .desired_width(width),
    );
    if response.changed() {
        value[key] = json!(current);
    }
    response
}
pub(crate) fn multiline(ui: &mut Ui, value: &mut Value, key: &str, hint: &str, lines: usize) {
    let mut current = s(value, key).to_string();
    if ui
        .add(
            egui::TextEdit::multiline(&mut current)
                .margin(egui::Margin::symmetric(10, 9))
                .hint_text(hint)
                .desired_width(f32::INFINITY)
                .desired_rows(lines),
        )
        .changed()
    {
        value[key] = json!(current);
    }
}
pub(crate) fn checkbox(ui: &mut Ui, value: &mut Value, key: &str, label: &str) {
    let mut state = value[key] == true;
    if ui.checkbox(&mut state, label).changed() {
        value[key] = json!(state);
    }
}
pub(crate) fn model(ui: &mut Ui, config: &Value, value: &mut Value) {
    let selection = &mut value["modelSelection"];
    ui.horizontal_wrapped(|ui| {
        ui.label("모델");
        egui::ComboBox::from_id_salt("model-selection")
            .width(183.)
            .selected_text(s(selection, "instanceId"))
            .show_ui(ui, |ui| {
                for p in rows(config, "providers") {
                    if p["enabled"] == false {
                        continue;
                    }
                    caption(ui, s(p, "displayName"));
                    for m in rows(p, "models") {
                        let active = p["instanceId"] == selection["instanceId"]
                            && m["slug"] == selection["model"];
                        if ui.selectable_label(active, s(m, "name")).clicked() {
                            *selection = json!({"instanceId":p["instanceId"],"model":m["slug"]});
                        }
                    }
                    ui.separator();
                }
            });
        if text(ui, selection, "model", "모델 ID", 220.).changed() {
            selection.as_object_mut().unwrap().remove("options");
        }
    });
    let provider = rows(config, "providers")
        .iter()
        .find(|p| p["instanceId"] == selection["instanceId"]);
    let supported = provider
        .map(|p| rows(p, "supportedRuntimeModes"))
        .unwrap_or_default();
    let policy = Policy::from_config(config);
    ui.horizontal_wrapped(|ui| {
        ui.label("권한");
        for (mode, title) in [
            ("approval-required", "승인 필요"),
            ("auto-accept-edits", "편집 허용"),
            ("auto", "자동 검토"),
            ("full-access", "전체 접근"),
        ] {
            if supported.is_empty() || supported.iter().any(|v| v == mode) {
                ui.add_enabled_ui(!policy.mode_denied(mode), |ui| {
                    ui.selectable_value(&mut value["runtimeMode"], json!(mode), title);
                });
            }
        }
        ui.separator();
        ui.selectable_value(&mut value["interactionMode"], json!("default"), "실행");
        ui.selectable_value(&mut value["interactionMode"], json!("plan"), "계획");
    });
    lock_note(ui, policy.ceiling());
    if value["runtimeMode"] == "full-access" {
        ui.colored_label(
            error_color(),
            "전체 접근을 선택하면 에이전트가 추가 승인 없이 명령을 실행할 수 있습니다.",
        );
    }
}
pub(crate) fn date(v: &Value) -> String {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
pub(crate) fn card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(12)
        .fill(surface())
        .corner_radius(9)
        .stroke(egui::Stroke::new(1_f32, border()))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
    ui.add_space(6.);
}
