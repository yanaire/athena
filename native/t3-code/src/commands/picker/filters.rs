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

pub(super) fn provider<'a>(config: &'a Value, id: &str) -> Option<&'a Value> {
    let mut matches = rows(config, "providers")
        .iter()
        .filter(|p| p["instanceId"] == id);
    matches
        .next()
        .filter(|_| matches.next().is_none() && valid_instance_id(id))
}

pub(super) fn title(config: &Value, active: (&str, &str)) -> String {
    let providers = rows(config, "providers");
    let Some(p) = provider(config, active.0) else {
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

pub(super) fn compact_title<'a>(config: &'a Value, active: (&str, &str), full: &'a str) -> &'a str {
    let providers = rows(config, "providers");
    let Some(p) = provider(config, active.0) else {
        return full;
    };
    let Some(model) = rows(p, "models").iter().find(|m| m["slug"] == active.1) else {
        return full;
    };
    let name = s(model, "name");
    if name.trim().is_empty()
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

const EFFORT_REQUEST: &str = "composer.effort.request";

impl Picker {
    // Keep just one pass-local marker. An omitted trigger must not cause
    // the next frame (or the next conversation) to open a picker.
    fn effort_owner(&self, config: &Value, active: (&str, &str)) -> Option<u64> {
        let visit = self.visit.as_ref()?;
        if visit.environment.is_empty()
            || config["environment"]["environmentId"] != visit.environment
        {
            return None;
        }
        let row = visit.entries(config).into_iter().find(|row| {
            row.local_environment
                && row.barrier == Barrier::Existing
                && row.key.instance == active.0
                && row.key.slug == active.1
        })?;
        Some(Id::new((self.epoch, row.key)).value())
    }

    pub(in crate::commands) fn request_effort(
        &self,
        ctx: &Context,
        config: &Value,
        active: (&str, &str),
    ) {
        if !self.open()
            && let Some(owner) = self.effort_owner(config, active)
        {
            let stamp = (ctx.cumulative_pass_nr(), owner);
            ctx.data_mut(|d| d.insert_temp(Id::new(EFFORT_REQUEST), stamp));
        }
    }

    pub(super) fn trigger(&mut self, ui: &mut Ui, config: &Value, active: (&str, &str)) {
        let label = title(config, active);
        // Keep duplicate accounts explicit. Only abbreviate the provider
        // when its model is unique, retaining the qualified tooltip.
        let condensed = compact_title(config, active, &label);
        let provider = provider(config, active.0).and_then(|p| {
            let name = s(p, "displayName");
            let mark = self.visit.as_ref().and_then(|visit| {
                let mark = display::driver_mark(config, p)?;
                (visit.environment == config["environment"]["environmentId"]
                    && eligible(config, p, &visit.project))
                .then_some(mark)
            });
            (!name.trim().is_empty() || mark.is_some()).then_some((name, mark))
        });
        let button = ui
            .push_id(("model", self.epoch, active), |ui| {
                if self.visit.is_none() {
                    ui.disable();
                }
                display::trigger(ui, &label, condensed, provider, self.open())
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
        let requested = ui
            .ctx()
            .data_mut(|d| d.remove_temp::<(u64, u64)>(Id::new(EFFORT_REQUEST)));
        let center = button.rect.center();
        let reveal = requested.is_some_and(|(pass, owner)| {
            pass == ui.ctx().cumulative_pass_nr()
                && button.enabled()
                && ui.is_visible()
                && button.interact_rect.contains(center)
                && ui.ctx().layer_id_at(center) == Some(button.layer_id)
                && self.effort_owner(config, active) == Some(owner)
        });
        if valid_click(&button) || reveal {
            self.open_at(button.rect, config, active);
        }
    }

    pub(super) fn open_at(&mut self, anchor: egui::Rect, config: &Value, active: (&str, &str)) {
        if let Some(visit) = &self.visit {
            let entries = visit.entries(config);
            let favorites = favorites(config);
            let scope = if entries.iter().any(|item| {
                item.barrier != Barrier::Provider && Scope::Favorites.includes(item, &favorites)
            }) {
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

// Each eligible instance owns one contiguous group, regardless of how
// many slugs it exposes. The rail and keyboard share this exact ordering.
pub(super) fn providers<'a, 'b>(entries: &'a [Item<'b>]) -> impl Iterator<Item = &'a Item<'b>> {
    entries
        .chunk_by(|a, b| a.key.instance == b.key.instance)
        .map(|group| &group[0])
}

impl Search {
    // Every tab has a full localized name for hover and keyboard/AX.
    // Keep the All scope available without displacing the active provider.
    pub(super) fn rail(&mut self, left: &mut Ui, entries: &[Item<'_>], composing: bool, field: Id) {
        let from_query = !composing
            && self.query.is_empty()
            && left.memory(|m| m.has_focus(field))
            // consume_key(NONE, ...) also matches Shift/Alt. Only transfer
            // focus for a plain Left press. Preserve every other event.
            && left.input_mut(|input| {
                if !input.focused {
                    return false;
                }
                let before = input.events.len();
                input.events.retain(|event| {
                    !matches!(event, egui::Event::Key {
                        key: Key::ArrowLeft, pressed: true, modifiers, ..
                    } if *modifiers == Modifiers::NONE)
                });
                input.events.len() != before
            });
        left.spacing_mut().item_spacing.y = 4.;
        egui::ScrollArea::vertical()
            .id_salt("providers")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(left, |ui| {
                let mut tab = |ui: &mut Ui, scope: Scope, name: &str, mark, disabled: bool| {
                    let selected = self.scope == scope;
                    let response = ui
                        .push_id(&scope, |ui| {
                            if disabled {
                                ui.disable();
                            }
                            display::tab(ui, &scope, selected, name, mark)
                                .on_disabled_hover_text(transfer::blocked_reason())
                        })
                        .inner;
                    #[cfg(test)]
                    self.tabs
                        .push((name.to_owned(), response.interact_rect.center()));
                    if selected && from_query {
                        response.request_focus();
                    }
                    if response.gained_focus() || (!self.focused && selected) {
                        response.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
                    }
                    if response.has_focus()
                        && !response.hovered()
                        && response.interact_rect.contains(response.rect.center())
                    {
                        response.show_tooltip_text(name);
                    }
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            response.enabled(),
                            selected,
                            name,
                        )
                    });
                    if !composing
                        && response.has_focus()
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight))
                    {
                        self.focused = false;
                    }
                    if !disabled && valid_click(&response) && !composing && !from_query {
                        self.scope = scope;
                        self.highlighted = None;
                        self.focused = false;
                        self.visible = false;
                    }
                };
                tab(
                    ui,
                    Scope::Favorites,
                    tr("Favorites", "즐겨찾기"),
                    None,
                    false,
                );
                let (rect, _) = ui.allocate_exact_size(egui::vec2(36., 1.), egui::Sense::hover());
                ui.painter().rect_filled(rect, 0, border());
                for disabled in [false, true] {
                    for entry in providers(entries)
                        .filter(|row| (row.barrier == Barrier::Provider) == disabled)
                    {
                        tab(
                            ui,
                            Scope::provider(entry),
                            &entry.provider,
                            entry.mark,
                            disabled,
                        );
                    }
                }
                tab(ui, Scope::All, tr("All", "전체"), None, false);
            });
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
