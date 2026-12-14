//! Read-only notes from this instance's custom model definition. They are
//! neither discovered provider capabilities nor submitted model options.
use super::*;

#[derive(Default, Clone, Copy)]
pub(super) struct Levels([Option<&'static str>; 4]);

impl Levels {
    pub(super) fn read(
        config: &Value,
        thread: &Value,
        shell: &Value,
        provider: &Value,
        model: &Value,
    ) -> Option<Self> {
        let id = s(provider, "instanceId");
        let env = s(&config["environment"], "environmentId");
        let project = s(thread, "projectId");
        let instance = &config["settings"]["providerInstances"][id];
        let slug = s(model, "slug");
        if provider["driver"] != "codex"
            || provider["auth"]["status"] != "authenticated"
            || instance["driver"] != "codex"
            || config.get("managedPolicy").is_some()
            || !config["settings"]["projectSettingsOverrides"][project]["providerInstances"][id]
                .is_null()
            || !config["settings"]["projectSettingsOverrides"][project]["providers"]["codex"]
                .is_null()
            || s(thread, "updatedAt").trim().is_empty()
            || slug.is_empty()
            || slug.trim() != slug
            || !matches_current(config, thread, shell, provider, model)
            || [thread, shell].iter().any(|t| {
                !t["guestShare"].is_null()
                    || !t["deletedAt"].is_null()
                    || !t["archivedAt"].is_null()
            })
        {
            return None;
        }
        let definitions = instance["config"]["customModels"].as_array()?;
        // Use the catalog's own slug precedence, but never its first-wins
        // behavior for collisions (including string and id-only definitions).
        let mut matching = definitions.iter().filter(|m| {
            m.as_str()
                .or(m["slug"].as_str())
                .or(m["id"].as_str())
                .is_some_and(|key| key.trim() == slug)
        });
        let definition = matching.next()?;
        if matching.next().is_some()
            || definition["slug"] != slug
            || definition.get("id").is_some_and(|other| other != slug)
            || s(definition, "name").trim().is_empty()
            || definition["name"] != model["name"]
            || [instance, &instance["config"], definition].iter().any(|v| {
                v.get("environmentId").is_some_and(|key| key != env)
                    || v.get("instanceId").is_some_and(|key| key != id)
                    || v.get("driver").is_some_and(|key| key != "codex")
            })
        {
            return None;
        }
        let descriptors = definition["capabilities"]["optionDescriptors"].as_array()?;
        let mut effort = None;
        let mut speed = false;
        for descriptor in descriptors {
            match s(descriptor, "id") {
                "serviceTier" if !speed && descriptor["type"] == "select" => speed = true,
                "reasoningEffort" if effort.is_none() && descriptor["type"] == "select" => {
                    effort = Some(descriptor)
                }
                _ => return None,
            }
        }
        let effort = effort?;
        let choices = effort["options"].as_array()?;
        if !(1..=4).contains(&choices.len()) {
            return None;
        }
        let mut levels = Self::default();
        let mut default = None;
        for (i, choice) in choices.iter().enumerate() {
            let id = choice["id"].as_str()?;
            if choices[..i].iter().any(|c| c["id"] == id) || s(choice, "label").trim().is_empty() {
                return None;
            }
            match choice.get("isDefault") {
                Some(Value::Bool(true)) if default.is_none() => default = Some(id),
                Some(Value::Bool(false)) | None => {}
                _ => return None,
            }
            levels.0[i] = Some(match id {
                "low" => tr("Low", "낮음"),
                "medium" => tr("Medium", "보통"),
                "high" => tr("High", "높음"),
                "xhigh" => tr("Extra high", "더 높음"),
                _ => return None,
            });
        }
        // The custom-model editor records the declared default, not a live
        // selection. A conflicting value is not a usable definition.
        if effort
            .get("currentValue")
            .is_some_and(|v| v.as_str().is_none() || v.as_str() != default)
        {
            return None;
        }
        Some(levels)
    }

    pub(super) fn draw(&self, ui: &Ui, side: Rect) {
        let count = self.0.iter().flatten().count();
        if count == 0 || side.height() < 112. + 24. * count as f32 {
            return;
        }
        let paint = |y: f32, value: &str, size: f32| {
            let bounds = Rect::from_min_size(side.min + vec2(16., y), vec2(DETAIL - 32., 23.));
            let font = popup_font(ui, value, size, bounds.width())
                .unwrap_or_else(|| FontId::proportional(size));
            label(ui, bounds, value, font, muted());
        };
        paint(84., tr("Configured levels", "직접 설정한 수준"), 12.);
        for (i, value) in self.0.iter().flatten().enumerate() {
            paint(109. + i as f32 * 24., value, 14.);
        }
    }
}
