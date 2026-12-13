//! Both native model pickers issue the same existing thread command. A row
//! number or display name is never a provider identity.
use super::*;
use crate::{
    app::ThreadTarget,
    settings::{Policy, Settings},
};
use egui::Id;
use std::collections::HashSet;

mod search;

#[derive(PartialEq)]
struct Visit {
    environment: String,
    project: String,
    root: String,
    checkout: String,
    thread: String,
    generation: u64,
    clock: (i64, u64),
}

impl Visit {
    fn current(target: &ThreadTarget<'_>, settings: &Settings, clock: (i64, u64)) -> Option<Self> {
        let project = settings.ready_checkout(target)?;
        let thread = &target.detail["thread"];
        if target.thread.is_empty()
            || [target.row, thread]
                .iter()
                .any(|t| matches!(s(&t["handoff"], "state"), "departing" | "departed"))
        {
            return None;
        }
        Some(Self {
            environment: target.env.into(),
            project: target.project.into(),
            root: s(project, "workspaceRoot").into(),
            checkout: s(thread, "worktreePath").into(),
            thread: target.thread.into(),
            generation: target.generation,
            clock,
        })
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct KeyPair {
    instance: String,
    slug: String,
    // A local widget salt, never sent to the model or displayed as an account.
    profile: Id,
}

struct Item<'a> {
    key: KeyPair,
    provider: String,
    name: String,
    driver: &'a str,
    label: &'a str,
    short: &'a str,
    sub: &'a str,
}

impl Item<'_> {
    fn title(&self) -> String {
        format!("{}   /   {}", self.provider, self.name)
    }
}

fn valid_instance_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn eligible(config: &Value, provider: &Value, project: &str) -> bool {
    let id = s(provider, "instanceId");
    let driver = s(provider, "driver");
    let settings = &config["settings"];
    let instance = &settings["providerInstances"][id];
    let base = &settings["providers"][driver];
    let local = &settings["projectSettingsOverrides"][project]["providerInstances"][id];
    let policy = &config["managedPolicy"];
    let limits = &policy["limits"];
    let allows = |list: Option<&Value>, key: &str| {
        list.is_none_or(|v| {
            v.as_array()
                .is_some_and(|a| a.iter().all(Value::is_string) && a.iter().any(|s| s == key))
        })
    };
    valid_instance_id(id)
        && !driver.trim().is_empty()
        && provider["enabled"] == true
        && provider["installed"] == true
        && provider["status"] == "ready"
        && provider["availability"] != "unavailable"
        && provider["auth"]["status"] != "unauthenticated"
        && settings.is_object()
        && settings
            .get("providerInstances")
            .is_none_or(Value::is_object)
        && settings.get("providers").is_none_or(Value::is_object)
        && instance.get("driver").map_or(id == driver, |v| v == driver)
        && [instance, &instance["config"], base, local]
            .iter()
            .all(|v| v.is_null() || (v.is_object() && v.get("enabled").is_none_or(|e| e == true)))
        && (config.get("managedPolicy").is_none()
            || (!s(policy, "organization").trim().is_empty()
                && policy["lockedSettings"]
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string))
                && policy.get("limits").is_none_or(Value::is_object)
                && limits.get("providers").is_none_or(Value::is_object)
                && allows(limits.get("clients"), "desktop")
                && allows(limits["providers"].get("allowedDrivers"), driver)))
        && !Policy::from_config(config).driver_denied(driver)
}

fn duplicate_keys<'a>(rows: &'a [Value], field: &str) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    rows.iter()
        .map(|v| s(v, field))
        .filter(|key| !seen.insert(*key))
        .collect()
}

fn items<'a>(config: &'a Value, project: &str) -> Vec<Item<'a>> {
    let providers = rows(config, "providers");
    let duplicates = duplicate_keys(providers, "instanceId");
    let names = duplicate_keys(providers, "displayName");
    let settings = &config["settings"];
    let mut result = Vec::new();
    for p in providers {
        let id = s(p, "instanceId");
        if duplicates.contains(id) || !eligible(config, p, project) {
            continue;
        }
        let label = s(p, "displayName");
        let provider = if label.trim().is_empty() {
            id.to_owned()
        } else if names.contains(label) {
            format!("[{id}] {label}")
        } else {
            label.to_owned()
        };
        let entry = &settings["providerInstances"][id];
        let profile = Id::new((
            s(p, "driver"),
            entry,
            &settings["providers"][s(p, "driver")],
            &p["auth"],
        ));
        let models = rows(p, "models");
        let ambiguous = duplicate_keys(models, "slug");
        let prefs = &settings["providerModelPreferences"][id];
        if prefs
            .get("hiddenModels")
            .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
        {
            continue;
        }
        for m in models {
            let slug = s(m, "slug");
            let hidden = rows(prefs, "hiddenModels").iter().any(|v| v == slug);
            // A custom model explicitly configured on this exact instance
            // can reuse a hidden built-in slug (server db/bootstrap.rs).
            let custom = m["isCustom"] == true
                && rows(&entry["config"], "customModels")
                    .iter()
                    .any(|v| v.as_str().or(v["slug"].as_str()).map(str::trim) == Some(slug));
            if slug.is_empty()
                || slug.trim() != slug
                || ambiguous.contains(slug)
                || (hidden && !custom)
                || m["isUnavailable"] == true
                || m["unavailableReason"].is_string()
                || (m["subProvider"].is_string()
                    && p["subProviders"].is_array()
                    && !rows(p, "subProviders").iter().any(|sub| {
                        sub["name"] == m["subProvider"] && sub["unavailableReason"].is_null()
                    }))
                || (p["driver"] == "antigravity" && slug == "antigravity-default")
            {
                continue;
            }
            let name = s(m, "name");
            result.push(Item {
                key: KeyPair {
                    instance: id.into(),
                    slug: slug.into(),
                    profile,
                },
                provider: provider.clone(),
                driver: s(p, "driver"),
                label: if label.trim().is_empty() { id } else { label },
                short: s(m, "shortName"),
                sub: s(m, "subProvider"),
                name: if name.trim().is_empty() {
                    slug.into()
                } else {
                    name.into()
                },
            });
        }
    }
    result
}

fn plain_enter(input: &egui::InputState) -> bool {
    input.focused
        && input.events.iter().any(|event| {
            matches!(event,
                egui::Event::Key {
                    key: Key::Enter, pressed: true, repeat: false, modifiers, ..
                } if *modifiers == Modifiers::NONE
            )
        })
}

#[derive(Default)]
struct Search {
    query: String,
    highlighted: Option<KeyPair>,
    focused: bool,
    visible: bool,
    reveal: bool,
}

#[derive(Default)]
pub(crate) struct Picker {
    visit: Option<Visit>,
    epoch: u64,
    search: Option<Search>,
    #[cfg(test)]
    control: egui::Pos2,
    #[cfg(test)]
    points: Vec<(String, String, egui::Pos2)>,
}

struct Ticket(u64, KeyPair);

impl Picker {
    pub(crate) fn open(&self) -> bool {
        self.search.is_some()
    }
    pub(crate) fn reset(&mut self) {
        self.observe(None);
    }
    pub(super) fn close(&mut self) {
        self.search = None;
    }
    fn start(&mut self) {
        self.search = self.visit.as_ref().map(|_| Search::default());
    }

    fn observe(&mut self, visit: Option<Visit>) {
        if self.visit != visit {
            self.epoch += 1;
            self.visit = visit;
            self.close();
        }
    }

    fn checked(
        &self,
        current: Option<Visit>,
        config: &Value,
        Ticket(epoch, key): Ticket,
    ) -> Option<(String, String)> {
        let visit = current?;
        if self.epoch != epoch
            || self.visit.as_ref() != Some(&visit)
            || !items(config, &visit.project)
                .iter()
                .any(|item| item.key == key)
        {
            return None;
        }
        Some((key.instance, key.slug))
    }

    fn combo(&mut self, ui: &mut Ui, config: &Value, active: (&str, &str)) -> Option<Ticket> {
        let mut selected = None;
        let providers = rows(config, "providers");
        let provider = providers.iter().find(|p| p["instanceId"] == active.0);
        let name = provider
            .and_then(|p| rows(p, "models").iter().find(|m| m["slug"] == active.1))
            .map(|m| s(m, "name"))
            .unwrap_or(active.1);
        let current = if valid_instance_id(active.0)
            && provider.is_some_and(|p| {
                providers
                    .iter()
                    .any(|q| q["displayName"] == p["displayName"] && q["instanceId"] != active.0)
            }) {
            format!("[{}] {name}", active.0)
        } else {
            name.to_owned()
        };
        let _combo = egui::ComboBox::from_id_salt(("model", self.epoch))
            .selected_text(current)
            .truncate()
            .width(ui.available_width().clamp(72., 144.))
            .show_ui(ui, |ui| {
                let Some(visit) = self.visit.as_ref() else {
                    caption(ui, "모델 목록을 확인하고 있습니다.");
                    return;
                };
                let entries = items(config, &visit.project);
                let mut previous = None;
                for item in &entries {
                    if previous != Some(&item.key.instance) {
                        caption(ui, &item.provider);
                        previous = Some(&item.key.instance);
                    }
                    let response = ui
                        .push_id((self.epoch, &item.key), |ui| {
                            ui.selectable_label(
                                item.key.instance == active.0 && item.key.slug == active.1,
                                &item.name,
                            )
                        })
                        .inner;
                    #[cfg(test)]
                    self.points.push((
                        item.key.instance.clone(),
                        item.provider.clone(),
                        response.interact_rect.center(),
                    ));
                    if response.clicked() {
                        selected = Some(Ticket(self.epoch, item.key.clone()));
                    }
                }
                if entries.is_empty() {
                    caption(ui, "선택할 수 있는 모델이 없습니다.");
                }
            });
        #[cfg(test)]
        {
            self.control = _combo.response.interact_rect.center();
        }
        selected
    }

    fn window(&mut self, ctx: &Context, config: &Value, composing: bool) -> Option<Ticket> {
        let search = self.search.as_mut()?;
        let visit = self.visit.as_ref()?;
        let mut selected = None;
        let mut invalid = false;
        let modal = egui::Modal::new(Id::new(("model-palette", self.epoch))).show(ctx, |ui| {
            ui.set_width(515_f32.min(ctx.content_rect().width() - 100.));
            let field = ui.add(
                egui::TextEdit::singleline(&mut search.query)
                    // Enter may need to reveal the result first. Keep focus
                    // in this field instead of taking it back after a blur.
                    .return_key(None)
                    .desired_width(f32::INFINITY)
                    .hint_text("제공자 · 모델 검색"),
            );
            if !search.focused {
                field.request_focus();
                search.focused = true;
            }
            let entries = search::ranked(items(config, &visit.project), config, &search.query);
            if field.changed() {
                search.highlighted = None;
            }
            // Never clamp an obsolete keyboard index onto a different row.
            let mut cursor = 0;
            if let Some(key) = &search.highlighted {
                let Some(index) = entries.iter().position(|row| &row.key == key) else {
                    invalid = true;
                    return;
                };
                cursor = index;
            }
            if entries.is_empty() {
                caption(ui, "일치하는 항목이 없습니다.");
                return;
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                cursor = (cursor + 1) % entries.len();
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                cursor = (cursor + entries.len() - 1) % entries.len();
            }
            // Don't treat a simultaneous query change, focus transfer or
            // keyboard repeat as acceptance of a newly highlighted result.
            let moved = search.highlighted.as_ref() != Some(&entries[cursor].key);
            let enter = !moved
                && !composing
                && field.has_focus()
                && ui.memory(|m| m.had_focus_last_frame(field.id))
                && ui.input(plain_enter);
            search.highlighted = Some(entries[cursor].key.clone());
            search.reveal |= moved;
            egui::ScrollArea::vertical()
                .max_height(370.)
                .show(ui, |ui| {
                    for (i, item) in entries.iter().enumerate() {
                        let response = ui
                            .push_id((self.epoch, &item.key), |ui| {
                                row(ui, Icon::Chat, &item.title(), cursor == i)
                            })
                            .inner;
                        #[cfg(test)]
                        self.points.push((
                            item.key.instance.clone(),
                            item.provider.clone(),
                            response.interact_rect.center(),
                        ));
                        // A pointer already hit this row. Keyboard/AX can also
                        // produce clicked(), even on a completely clipped row.
                        let pointer = response.clicked_by(egui::PointerButton::Primary);
                        let clicked = response.clicked() && !pointer;
                        let mut accept = pointer;
                        if cursor == i || clicked {
                            let center = response.rect.center();
                            let visible = response.interact_rect.contains(center)
                                && ctx.content_rect().contains(center)
                                && ctx.layer_id_at(center) == Some(response.layer_id);
                            if !composing {
                                if (cursor == i && (search.reveal || (enter && !visible)))
                                    || (clicked && !visible)
                                {
                                    response.scroll_to_me_animation(
                                        None,
                                        egui::style::ScrollAnimation::none(),
                                    );
                                }
                                accept |= visible
                                    && (clicked || (cursor == i && enter && search.visible));
                            }
                            if cursor == i {
                                search.visible = visible;
                                search.reveal &= composing;
                            }
                        }
                        if accept {
                            selected = Some(Ticket(self.epoch, item.key.clone()));
                        }
                    }
                });
        });
        if invalid || modal.should_close() || selected.is_some() {
            self.close();
        }
        selected
    }
}

impl App {
    fn current_model_visit(&self) -> Option<Visit> {
        let target = self.command_target()?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock) {
            return None;
        }
        Visit::current(&target, &self.settings, clock)
    }

    pub(crate) fn observe_model_picker(&mut self) {
        let visit = self.current_model_visit();
        self.commands.picker.observe(visit);
    }

    pub(super) fn open_models(&mut self) {
        self.observe_model_picker();
        self.commands.palette = false;
        self.commands.picker.start();
    }

    fn choose_model(&mut self, ticket: Ticket) {
        if let Some((instance, slug)) =
            self.commands
                .picker
                .checked(self.current_model_visit(), &self.config, ticket)
        {
            self.change_model(instance, slug);
        }
    }

    pub(crate) fn models(&mut self, ui: &mut Ui) {
        self.observe_model_picker();
        if let Some(ticket) =
            self.commands
                .picker
                .combo(ui, &self.config, (&self.provider, &self.model))
        {
            self.choose_model(ticket);
        }
    }

    pub(super) fn model_window(&mut self, ctx: &Context) {
        self.observe_model_picker();
        if let Some(ticket) =
            self.commands
                .picker
                .window(ctx, &self.config, self.commands.ime_owner.is_some())
        {
            self.choose_model(ticket);
        }
    }
}

#[cfg(test)]
mod tests;
