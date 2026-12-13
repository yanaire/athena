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
        // Only a missing key means Default. Unknown saved values are not a
        // selectable level and must survive viewing the menu unchanged.
        let previous = match self.options.get("reasoningEffort") {
            None => Some(""),
            Some(value) => value
                .as_str()
                .filter(|v| !v.is_empty() && levels.contains(v)),
        };
        let label = |v: Option<&str>| match v {
            Some("") => crate::locale::tr("Default", "기본"),
            Some("low") => crate::locale::tr("Low", "낮음"),
            Some("medium") => crate::locale::tr("Medium", "보통"),
            Some("high") => crate::locale::tr("High", "높음"),
            Some("xhigh") => crate::locale::tr("Extra high", "더 높음"),
            Some("minimal") => crate::locale::tr("Minimal", "최소"),
            Some("max") => crate::locale::tr("Max", "최대"),
            Some("off") => crate::locale::tr("Off", "끔"),
            _ => crate::locale::tr("Unknown", "알 수 없음"),
        };
        let mut next = previous;
        egui::ComboBox::from_id_salt("effort")
            .width(65.)
            .selected_text(label(next))
            .show_ui(ui, |ui| {
                caption(ui, crate::locale::tr("Reasoning effort", "추론 수준"));
                for &level in levels {
                    ui.selectable_value(&mut next, Some(level), label(Some(level)));
                }
            })
            .response
            .on_hover_text(crate::locale::tr("Reasoning effort", "추론 수준"));
        if let Some(next) = next
            && Some(next) != previous
        {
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
