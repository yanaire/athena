//! Small controls shared by task, workflow and project editors.
use super::*;
use crate::{chat::known_mode_label, locale::tr};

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
// The server explicitly reports no modes when a driver is blocked. An empty
// list is not a wildcard, and a stale or ambiguous instance is not a match.
fn task_modes<'a>(config: &'a Value, instance: &str) -> &'a [Value] {
    let mut matches = rows(config, "providers")
        .iter()
        .filter(|p| s(p, "instanceId") == instance);
    match (matches.next(), matches.next()) {
        (Some(provider), None) if !instance.is_empty() && provider["enabled"] == true => {
            rows(provider, "supportedRuntimeModes")
        }
        _ => &[],
    }
}

pub(crate) fn model(ui: &mut Ui, config: &Value, value: &mut Value) -> bool {
    let selection = &mut value["modelSelection"];
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Model", "모델"));
        egui::ComboBox::from_id_salt("model-selection")
            .width(183.)
            .selected_text(s(selection, "instanceId"))
            .show_ui(ui, |ui| {
                for p in rows(config, "providers") {
                    if p["enabled"] != true {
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
        if text(ui, selection, "model", tr("Model ID", "모델 ID"), 220.).changed() {
            selection.as_object_mut().unwrap().remove("options");
        }
    });
    let supported = task_modes(config, s(selection, "instanceId"));
    let policy = Policy::from_config(config);
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Permissions", "권한"));
        for mode in [
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ] {
            if let Some(title) = known_mode_label(mode)
                && supported.iter().any(|v| v == mode)
            {
                // A child UI only sees the tail left on this row. Let the
                // wrapping parent move the whole permission button instead.
                let mut button = ui.add_enabled(
                    !policy.mode_denied(mode),
                    egui::Button::selectable(value["runtimeMode"] == mode, title)
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
                if button.clicked() && value["runtimeMode"] != mode {
                    value["runtimeMode"] = json!(mode);
                    button.mark_changed();
                }
            }
        }
        ui.separator();
        ui.selectable_value(
            &mut value["interactionMode"],
            json!("default"),
            tr("Run", "실행"),
        );
        ui.selectable_value(
            &mut value["interactionMode"],
            json!("plan"),
            tr("Plan", "계획"),
        );
    });
    lock_note(ui, policy.ceiling());
    let mode = s(value, "runtimeMode");
    let permitted = known_mode_label(mode).is_some()
        && supported.iter().any(|v| v == mode)
        && !policy.mode_denied(mode);
    if !permitted {
        ui.colored_label(
            error_color(),
            tr(
                "Choose an available provider and permission level before saving.",
                "저장하려면 사용 가능한 제공자와 권한을 선택하세요.",
            ),
        );
    }
    if mode == "full-access" {
        ui.colored_label(
            error_color(),
            tr(
                "With full access, the agent can run commands without asking for approval.",
                "전체 접근을 선택하면 에이전트가 추가 승인 없이 명령을 실행할 수 있습니다.",
            ),
        );
    }
    permitted
}

#[cfg(test)]
mod model_tests;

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
