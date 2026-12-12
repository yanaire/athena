use super::*;

impl App {
    pub fn selection(&self) -> Value {
        let mut selected = json!({"instanceId":self.provider,"model":self.model});
        if self.options.as_object().is_some_and(|o| !o.is_empty()) {
            selected["options"] = self.options.clone();
        }
        selected
    }

    pub fn change_model(&mut self, provider: String, model: String) {
        if self.provider != provider || self.model != model {
            self.options = json!({});
        }
        self.provider = provider;
        self.model = model;
        if rows(&self.config, "providers")
            .iter()
            .find(|p| p["instanceId"] == self.provider)
            .is_some_and(|p| {
                !rows(p, "supportedRuntimeModes")
                    .iter()
                    .any(|v| v == &self.runtime)
            })
        {
            self.runtime = "approval-required".into();
        }
        self.command(
            Job::Mutate,
            json!({"type":"thread.model-selection.set","modelSelection":self.selection()}),
        );
    }

    pub(super) fn model_options(&mut self, ui: &mut Ui) {
        let provider = rows(&self.config, "providers")
            .iter()
            .find(|p| p["instanceId"] == self.provider);
        let driver = provider.map(|p| s(p, "driver")).unwrap_or("");
        let levels = match driver {
            "pi" => &["", "off", "minimal", "low", "medium", "high", "xhigh"][..],
            "claudeAgent" => &["", "low", "medium", "high", "xhigh", "max"],
            "muse" | "kiro" | "fx" | "codex" | "antigravity" => {
                &["", "low", "medium", "high", "xhigh"]
            }
            _ => return,
        };
        let previous = s(&self.options, "reasoningEffort").to_owned();
        let label = |v: &str| match v {
            "" => "기본",
            "low" => "낮음",
            "medium" => "보통",
            "high" => "높음",
            "xhigh" => "더 높음",
            "minimal" => "최소",
            "max" => "최대",
            _ => "끔",
        };
        let mut next = previous.clone();
        egui::ComboBox::from_id_salt("effort")
            .width(65.)
            .selected_text(label(&next))
            .show_ui(ui, |ui| {
                caption(ui, "추론 수준");
                for level in levels {
                    ui.selectable_value(&mut next, (*level).into(), label(level));
                }
            })
            .response
            .on_hover_text("추론 수준");
        if next != previous {
            if next.is_empty() {
                if let Some(map) = self.options.as_object_mut() {
                    map.remove("reasoningEffort");
                }
            } else {
                self.options["reasoningEffort"] = json!(next);
            }
            self.command(
                Job::Mutate,
                json!({"type":"thread.model-selection.set","modelSelection":self.selection()}),
            );
        }
    }
}
