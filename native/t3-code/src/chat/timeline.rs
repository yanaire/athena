use super::*;
use crate::locale::tr;

mod plan_insert;

impl App {
    pub(super) fn provider_label(&self, ui: &mut Ui, item: &Value) {
        let run = rows(&self.detail, "runs")
            .iter()
            .find(|r| r["id"] == item["runId"]);
        let instance = run
            .and_then(|r| r["providerInstanceId"].as_str())
            .unwrap_or(&self.provider);
        let label = rows(&self.config, "providers")
            .iter()
            .find(|p| p["instanceId"] == instance)
            .map(|p| s(p, "displayName"))
            .unwrap_or(instance);
        ui.label(RichText::new(label).strong().size(14.))
            .on_hover_text(
                run.map(|r| s(&r["modelSelection"], "model"))
                    .unwrap_or_default(),
            );
    }

    pub(super) fn activity_row(
        &self,
        ui: &mut Ui,
        item: &Value,
        opened: &mut Option<String>,
        use_plan: &mut Option<egui::Id>,
        recorded: &mut Option<egui::Id>,
        mark: crate::commands::find::Mark<'_>,
    ) {
        match s(item, "type") {
            "reasoning" if self.settings.prefs.show_tools => {
                egui::CollapsingHeader::new(if item["streaming"] == true {
                    tr("Thinking", "검토 중…")
                } else {
                    tr("Thought", "검토 요약")
                })
                .id_salt(s(item, "id"))
                .show(ui, |ui| {
                    ui.label(s(item, "text"));
                });
            }
            "todo_list" => {
                let steps = rows(item, "steps");
                let done = steps
                    .iter()
                    .filter(|step| step["status"] == "completed")
                    .count();
                let title = crate::locale::message!(
                    "Plan updated    {done}/{} completed",
                    "진행 상황    {done}/{}",
                    steps.len()
                );
                egui::CollapsingHeader::new(title)
                    .default_open(done != steps.len())
                    .id_salt(s(item, "id"))
                    .show(ui, |ui| {
                        if let Some(note) = item["explanation"].as_str() {
                            caption(ui, note);
                        }
                        for step in steps {
                            ui.horizontal_wrapped(|ui| {
                                match s(step, "status") {
                                    "completed" => {
                                        ui.colored_label(success(), "✓");
                                    }
                                    "running" => {
                                        ui.spinner();
                                    }
                                    _ => {
                                        ui.colored_label(muted(), "○");
                                    }
                                }
                                ui.label(s(step, "text"));
                            });
                        }
                    });
            }
            "proposed_plan" => {
                card().show(ui, |ui| {
                    let owner = plan_insert::card_owner(self, item);
                    let interactive = plan_insert::interactive(self, ui.ctx());
                    if let Some(file) = crate::markdown::plan::show(
                        ui,
                        s(item, "markdown"),
                        mark,
                        owner,
                        interactive,
                    ) {
                        *opened = Some(file);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if item["streaming"] != true
                            && let Some(intent) = plan_insert::button(self, ui, item)
                        {
                            *use_plan = Some(intent);
                        }
                        plan_insert::copy(ui, item, owner.filter(|_| interactive));
                    });
                });
            }
            "file_change" => {
                let name = s(item, "fileName");
                let title = crate::locale::message!("Changed {name}", "변경 · {name}");
                egui::CollapsingHeader::new(title)
                    .id_salt(s(item, "id"))
                    .show(ui, |ui| {
                        if ui.link(tr("Open file", "파일 열기")).clicked() {
                            let path = std::path::Path::new(name);
                            *opened = Some(
                                path.strip_prefix(self.cwd())
                                    .unwrap_or(path)
                                    .display()
                                    .to_string(),
                            );
                        }
                        if let Some(target) = self.recorded_change_link(ui, item) {
                            *recorded = Some(target);
                        }
                        if let Some(diff) = item["diffStr"].as_str() {
                            ui.monospace(diff);
                        } else {
                            if let Some(before) = item["oldStr"].as_str() {
                                ui.colored_label(error_color(), before);
                            }
                            if let Some(after) = item["newStr"].as_str() {
                                ui.colored_label(success(), after);
                            }
                        }
                    });
            }
            _ => {}
        }
    }
}
