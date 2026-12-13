use super::*;
use crate::locale::tr;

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

    pub(super) fn draft_plan(&mut self, body: String) {
        if !self.draft.text.is_empty() {
            self.draft.text.push_str("\n\n");
        }
        self.draft
            .text
            .push_str(&format!("다음 계획을 구현해 주세요.\n\n{body}"));
        if self.plan {
            self.plan = false;
            self.command(
                Job::Mutate,
                json!({"type":"thread.interaction-mode.set","interactionMode":"default"}),
            );
        }
        self.focus = true;
    }

    pub(super) fn activity_row(
        &self,
        ui: &mut Ui,
        item: &Value,
        opened: &mut Option<String>,
        use_plan: &mut Option<String>,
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
                    ui.strong(tr("Proposed plan", "제안된 계획"));
                    if let Some(file) = crate::markdown::render(ui, s(item, "markdown")) {
                        *opened = Some(file);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if item["streaming"] != true
                            && ui
                                .button(tr("Draft from plan", "이 계획으로 작성"))
                                .clicked()
                        {
                            *use_plan = Some(s(item, "markdown").to_owned());
                        }
                        if ui.button(tr("Copy to clipboard", "계획 복사")).clicked() {
                            ui.ctx().copy_text(s(item, "markdown").to_owned());
                        }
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
