//! One local provider filter for the pointer and keyboard picker. No provider
//! setup, settings changes, or lookup beyond the already eligible catalogue.
use super::*;

#[derive(Clone, Default, Hash, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    All,
    Favorites,
    Instance(String, Id),
}

impl Scope {
    pub(super) fn provider(row: &Item<'_>) -> Self {
        Self::Instance(row.key.instance.clone(), row.key.profile)
    }

    pub(super) fn includes(&self, row: &Item<'_>, favorites: &HashSet<(&str, &str)>) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => {
                favorites.contains(&(row.key.instance.as_str(), row.key.slug.as_str()))
            }
            Self::Instance(instance, profile) => {
                *instance == row.key.instance && *profile == row.key.profile
            }
        }
    }
}

pub(super) fn favorites(config: &Value) -> HashSet<(&str, &str)> {
    rows(&config["settings"], "favorites")
        .iter()
        .map(|row| (s(row, "provider"), s(row, "model")))
        .collect()
}

pub(super) fn title(config: &Value, active: (&str, &str)) -> String {
    let providers = rows(config, "providers");
    let mut matches = providers.iter().filter(|p| p["instanceId"] == active.0);
    let Some(p) = matches
        .next()
        .filter(|_| matches.next().is_none() && valid_instance_id(active.0))
    else {
        return active.1.to_owned();
    };
    let mut models = rows(p, "models").iter().filter(|m| m["slug"] == active.1);
    let name = models
        .next()
        .filter(|_| models.next().is_none())
        .map(|m| s(m, "name"))
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(active.1);
    let label = s(p, "displayName");
    let provider = if label.trim().is_empty() {
        active.0.to_owned()
    } else if providers
        .iter()
        .any(|q| q["displayName"] == label && q["instanceId"] != active.0)
    {
        format!("[{}] {label}", active.0)
    } else {
        label.to_owned()
    };
    format!("{provider} · {name}")
}

fn compact_title<'a>(config: &'a Value, active: (&str, &str), full: &'a str) -> &'a str {
    let providers = rows(config, "providers");
    let mut selected = providers.iter().filter(|p| p["instanceId"] == active.0);
    let Some(p) = selected.next().filter(|_| selected.next().is_none()) else {
        return full;
    };
    let Some(model) = rows(p, "models").iter().find(|m| m["slug"] == active.1) else {
        return full;
    };
    let name = s(model, "name");
    if name.trim().is_empty()
        || !valid_instance_id(active.0)
        || full.starts_with('[')
        || providers
            .iter()
            .flat_map(|p| rows(p, "models"))
            .filter(|m| m["name"] == name || m["slug"] == active.1)
            .count()
            != 1
    {
        return full;
    }
    if s(p, "driver") == "codex"
        && let Some(short) = name.strip_prefix("GPT-")
        && short.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && !providers
            .iter()
            .flat_map(|row| rows(row, "models"))
            .any(|m| m["name"] == short)
    {
        return short;
    }
    name
}

impl Picker {
    pub(super) fn trigger(&mut self, ui: &mut Ui, config: &Value, active: (&str, &str)) {
        let label = title(config, active);
        // Keep duplicate accounts explicit. Only abbreviate the provider
        // when its model is unique, retaining the qualified tooltip.
        let condensed = compact_title(config, active, &label);
        let size = egui::vec2(
            (ui.painter()
                .layout_no_wrap(
                    condensed.to_owned(),
                    egui::FontId::proportional(14.),
                    crate::theme::ink(),
                )
                .size()
                .x
                + 24.)
                .clamp(72., 184.)
                .min(ui.available_width().max(36.)),
            ui.spacing().interact_size.y,
        );
        let button = ui
            .push_id(("model", self.epoch, active), |ui| {
                if self.visit.is_none() {
                    ui.disable();
                }
                ui.add_sized(
                    size,
                    egui::Button::new(egui::RichText::new(condensed).size(14.))
                        .frame(false)
                        .truncate(),
                )
                .on_hover_text(&label)
                .on_disabled_hover_text(crate::locale::tr(
                    "Checking the model catalog.",
                    "모델 목록을 확인하고 있습니다.",
                ))
            })
            .inner;
        #[cfg(feature = "smoke")]
        {
            self.trigger_id = Some(button.id);
        }
        #[cfg(test)]
        {
            self.control = button.interact_rect.center();
        }
        if let Some(search) = self.search.as_mut() {
            if search.anchor.is_some() {
                search.anchor = Some(button.rect);
            }
            return;
        }
        if button.clicked() {
            self.open_at(button.rect, config, active);
        }
    }

    pub(super) fn open_at(&mut self, anchor: egui::Rect, config: &Value, active: (&str, &str)) {
        if let Some(visit) = &self.visit {
            let entries = items(config, &visit.project);
            let favorites = favorites(config);
            let scope = if entries
                .iter()
                .any(|item| Scope::Favorites.includes(item, &favorites))
            {
                Scope::Favorites
            } else {
                entries
                    .iter()
                    .find(|v| v.key.instance == active.0)
                    .map(Scope::provider)
                    .unwrap_or_default()
            };
            // Preserve the explicit active model when it is not the first item.
            // This is a highlight only, never a selection or a dispatch.
            let highlighted = entries
                .iter()
                .find(|v| {
                    v.key.instance == active.0
                        && v.key.slug == active.1
                        && scope.includes(v, &favorites)
                })
                .map(|v| v.key.clone());
            self.search = Some(Search {
                scope,
                anchor: Some(anchor),
                highlighted,
                reveal: true,
                ..Default::default()
            });
        }
    }
}

// Keep selection modal (outside clicks never pass through). Pointer opening
// anchors at the trigger; the keyboard-only command stays centered.
pub(super) fn popup(id: Id, ctx: &Context, anchor: Option<egui::Rect>) -> egui::Modal {
    let modal = egui::Modal::new(id);
    let Some(anchor) = anchor else {
        return modal;
    };
    let above = anchor.center().y > ctx.content_rect().center().y;
    let (pivot, point) = if above {
        (
            egui::Align2::LEFT_BOTTOM,
            anchor.left_top() - egui::vec2(0., 4.),
        )
    } else {
        (
            egui::Align2::LEFT_TOP,
            anchor.left_bottom() + egui::vec2(0., 4.),
        )
    };
    let area = egui::Area::new(id)
        .kind(egui::UiKind::Modal)
        .order(egui::Order::Foreground)
        .sense(egui::Sense::hover())
        .pivot(pivot)
        .fixed_pos(point);
    modal.area(area).backdrop_color(egui::Color32::TRANSPARENT)
}

impl Search {
    // Install the side rail only while browsing. Preserve its exact scope
    // across global searches; selecting an account never selects its model.
    pub(super) fn list_area(
        &mut self,
        ui: &mut Ui,
        entries: &[Item<'_>],
        composing: bool,
    ) -> egui::Ui {
        let mut body = ui.available_rect_before_wrap();
        #[cfg(test)]
        self.tabs.clear();
        if self.query.trim().is_empty() {
            let mut left = body;
            left.set_width(body.width() * 0.28);
            body.set_left(left.right() + ui.spacing().item_spacing.x);
            let mut rail = ui.new_child(egui::UiBuilder::new().id_salt("accounts").max_rect(left));
            rail.set_clip_rect(left.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical()
                .id_salt("providers")
                .show(&mut rail, |ui| {
                    let mut tab = |scope: Scope, label: &str| {
                        let response = ui
                            .push_id(&scope, |ui| {
                                ui.add(
                                    egui::Button::selectable(self.scope == scope, label)
                                        .truncate()
                                        .min_size(egui::vec2(
                                            ui.available_width(),
                                            ui.spacing().interact_size.y,
                                        )),
                                )
                                .on_hover_text(label)
                            })
                            .inner;
                        #[cfg(test)]
                        self.tabs
                            .push((label.to_owned(), response.interact_rect.center()));
                        if response.clicked() && !composing {
                            self.scope = scope;
                            self.highlighted = None;
                            self.focused = false;
                            self.visible = false;
                        }
                    };
                    tab(Scope::All, crate::locale::tr("All", "전체"));
                    tab(Scope::Favorites, crate::locale::tr("Favorites", "즐겨찾기"));
                    let mut previous = None;
                    for entry in entries {
                        if previous != Some(&entry.key.instance) {
                            tab(Scope::provider(entry), &entry.provider);
                            previous = Some(&entry.key.instance);
                        }
                    }
                });
        }
        let mut list = ui.new_child(egui::UiBuilder::new().id_salt("models").max_rect(body));
        list.set_clip_rect(body.intersect(ui.clip_rect()));
        list
    }
}

#[cfg(test)]
mod compact_tests {
    use super::compact_title;
    use serde_json::json;
    #[test]
    fn abbreviate_only_unique_codex_models_and_never_hide_ambiguous_accounts() {
        let mut config = json!({"providers":[{"instanceId":"codex","driver":"codex","models":[{"slug":"test","name":"GPT-6 Astra"}]}]});
        let label = "Codex · GPT-6 Astra";
        let active = ("codex", "test");
        assert_eq!(compact_title(&config, active, label), "6 Astra");
        assert_eq!(
            compact_title(&config, active, "[codex] Team · GPT-6 Astra"),
            "[codex] Team · GPT-6 Astra"
        );
        config["providers"][0]["models"]
            .as_array_mut()
            .unwrap()
            .push(json!({"slug":"another","name":"6 Astra"}));
        assert_eq!(compact_title(&config, active, label), "GPT-6 Astra");
        config["providers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"instanceId":"team","models":[{"slug":"test","name":"GPT-6 Astra"}]}));
        assert_eq!(compact_title(&config, active, label), label);
    }
}
