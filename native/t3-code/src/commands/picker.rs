//! Both native model pickers issue the same existing thread command. A row
//! number or display name is never a provider identity.
use super::*;
use crate::{
    app::ThreadTarget,
    settings::{Policy, Settings},
    theme::ProviderMark,
};
use egui::Id;
use std::collections::HashSet;

mod cycle;
mod display;
mod filters;
mod handoff;
mod jumps;
mod launch;
mod transfer;
use transfer::Barrier;
mod search;
mod slash;
mod star;
use filters::Scope;

#[derive(PartialEq)]
struct Visit {
    environment: String,
    project: String,
    root: String,
    checkout: String,
    thread: String,
    generation: u64,
    clock: (i64, u64),
    transfer: Option<transfer::Transfer>,
}

impl Visit {
    fn current(
        target: &ThreadTarget<'_>,
        settings: &Settings,
        clock: (i64, u64),
        current: &str,
    ) -> Option<Self> {
        let project = settings.ready_checkout(target)?;
        let thread = &target.detail["thread"];
        if settings.visible
            || target.thread.is_empty()
            || prompt_pending(target.row, target.detail)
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
            transfer: transfer::Transfer::read(target, current),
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
    mark: Option<ProviderMark>,
    name: String,
    driver: &'a str,
    label: &'a str,
    short: &'a str,
    sub: &'a str,
    group: Option<&'a str>,
    barrier: Barrier,
    local_environment: bool,
}

impl Item<'_> {
    fn title(&self) -> String {
        format!("{}   /   {}", self.provider, self.name)
    }
}

pub(super) fn valid_instance_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

pub(super) fn eligible(config: &Value, provider: &Value, project: &str) -> bool {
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
        let mark = display::driver_mark(config, p);
        let local_environment = p
            .get("environmentId")
            .is_none_or(|id| id == &config["environment"]["environmentId"]);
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
                mark,
                driver: s(p, "driver"),
                label: if label.trim().is_empty() { id } else { label },
                short: s(m, "shortName"),
                sub: s(m, "subProvider"),
                group: p["continuation"]["groupKey"].as_str(),
                barrier: Barrier::Existing,
                local_environment,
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

// A held pointer keeps its original egui ID even if a viewport change
// moves the picker. Never treat a release outside that control as an AX click.
fn valid_click(r: &egui::Response) -> bool {
    r.clicked()
        && (!r.clicked_by(egui::PointerButton::Primary)
            || r.interact_pointer_pos()
                .is_some_and(|p| r.interact_rect.contains(p)))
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
    scope: Scope,
    anchor: Option<egui::Rect>,
    current: Option<Id>,
    #[cfg(test)]
    tabs: Vec<(String, egui::Pos2)>,
    query: String,
    highlighted: Option<KeyPair>,
    focused: bool,
    visible: bool,
    reveal: bool,
    star_press: Option<Id>,
    jumps: Option<(u64, Id)>,
}

#[derive(Default)]
pub(crate) struct Picker {
    completion: slash::Completion,
    displaced: Option<Id>,
    visit: Option<Visit>,
    epoch: u64,
    search: Option<Search>,
    #[cfg(feature = "smoke")]
    pub(crate) trigger_id: Option<Id>,
    #[cfg(test)]
    control: egui::Pos2,
    #[cfg(test)]
    points: Vec<(String, String, egui::Pos2)>,
    #[cfg(test)]
    stars: Vec<(Id, egui::Rect)>,
}

struct Ticket(u64, KeyPair);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FavoriteIntent {
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) favorite: bool,
}

enum Pick {
    Model(Ticket),
    Favorite(star::Request),
}

struct WindowInput {
    composing: bool,
    allow_favorites: bool,
    step: Option<cycle::Step>,
    jump_labels: jumps::Labels,
}

use crate::chat::prompt_pending;

impl Picker {
    // Replies are drained before keyboard dispatch. Retain only the popup
    // identity (not the query), even if a second reply clears the request.
    fn displace(&mut self) {
        if let Some(search) = self.search.as_ref() {
            self.displaced = Some(search.popup_id(self.epoch));
            self.reset();
        }
    }

    pub(super) fn take_input_barrier(&mut self, ctx: &Context, settings: bool) -> bool {
        if settings {
            self.displace();
        }
        let Some(popup) = self.displaced.take() else {
            return false;
        };
        let focused = ctx.memory(|m| m.focused());
        let owned = focused.is_none_or(|id| {
            id == popup.with("query")
                || ctx.read_response(id).is_some_and(|r| {
                    r.layer_id == egui::LayerId::new(egui::Order::Foreground, popup)
                })
        });
        // egui translates Enter and Space into button clicks even when the
        // original popup has disappeared. Don't move an IME composition
        // from the discarded search field into a private input. Preserve
        // unrelated editors, key releases and explicit future input.
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Enter | Key::Space,
                        pressed: true,
                        ..
                    }
                ) && !(owned
                    && matches!(
                        e,
                        egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Ime(_)
                    ))
            });
        });
        if owned && let Some(id) = focused {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        true
    }
}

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
        detail: &Value,
        Ticket(epoch, key): Ticket,
    ) -> Option<(String, String)> {
        let visit = current?;
        if self.epoch != epoch
            || self.visit.as_ref() != Some(&visit)
            || visit
                .transfer
                .as_ref()
                .is_some_and(|evidence| evidence.rejects(detail, &visit.thread, &key.instance))
            || !items(config, &visit.project)
                .iter()
                .any(|item| item.key == key)
        {
            return None;
        }
        Some((key.instance, key.slug))
    }

    fn window(
        &mut self,
        ctx: &Context,
        config: &Value,
        active: (&str, &str),
        status: display::Status,
        input: WindowInput,
    ) -> Option<Pick> {
        let WindowInput {
            composing,
            allow_favorites,
            step,
            jump_labels,
        } = input;
        let search = self.search.as_mut()?;
        #[cfg(test)]
        self.stars.clear();
        let visit = self.visit.as_ref()?;
        let mut entries = visit.entries(config);
        let current = entries
            .iter()
            .find(|v| v.key.instance == active.0 && v.key.slug == active.1);
        let bound = Id::new((active, current.map(|v| v.key.profile)));
        let available = current.is_some();
        let favorites = filters::favorites(config);
        if search.current.replace(bound).is_some_and(|id| id != bound)
            || (matches!(search.scope, Scope::Instance(_, _))
                && !entries.iter().any(|row| {
                    row.barrier != Barrier::Provider && search.scope.includes(row, &favorites)
                }))
        {
            self.close();
            return None;
        }
        let mut selected = None;
        let mut favorite = None;
        let mut stars = star::Frame {
            previous: search.star_press.take(),
            ..Default::default()
        };
        let can_star = star::allowed(config, visit, allow_favorites)
            && current.is_some_and(|item| item.local_environment);
        let mut invalid = false;
        let popup = search.popup_id(self.epoch);
        // A menu shortcut owns this frame. Only a resolved, fresh jump can
        // accept a model; simultaneous clicks or Enter must not pick another.
        let opening = !search.focused || step.is_some();
        let jump = match step {
            Some(cycle::Step::Jump(index)) => Some(index),
            _ => None,
        };
        if let Some(step) = step
            && !composing
        {
            if search
                .highlighted
                .as_ref()
                .is_some_and(|key| !entries.iter().any(|row| &row.key == key))
            {
                self.close();
                return None;
            }
            search.cycle(step, &entries, current, &favorites, ctx, popup);
        }
        let bounds = display::bounds(ctx.content_rect(), search.anchor);
        let modal = display::popup(
            popup,
            bounds,
            search.anchor.is_some(),
            ctx.style().visuals.dark_mode,
        )
        .show(ctx, |ui| {
            ui.set_width(bounds.width() - 2.);
            ui.set_height(bounds.height() - 2.);
            let title = filters::title(config, active);
            let model = available.then(|| filters::compact_title(config, active, &title));
            let (mut pane, field) = search.layout(
                ui,
                popup,
                &entries,
                composing,
                model,
                if model.is_some() {
                    status
                } else {
                    display::Status::default()
                },
            );
            entries.retain(|row| row.barrier != Barrier::Provider);
            let ui = &mut pane;
            let qualified =
                !matches!(search.scope, Scope::Instance(_, _)) || !search.query.trim().is_empty();
            let entries = if search.query.trim().is_empty() {
                entries.retain(|row| search.scope.includes(row, &favorites));
                if matches!(search.scope, Scope::Instance(..)) {
                    // Stable grouping: keep catalog order within both groups.
                    entries.sort_by_key(|row| !Scope::Favorites.includes(row, &favorites));
                }
                entries
            } else {
                search::ranked(entries, config, &search.query)
            };
            if field.changed() {
                search.highlighted = None;
            }
            // Never clamp an obsolete keyboard index onto a different row.
            let enabled = |row: &Item<'_>| row.barrier == Barrier::Existing;
            let mut cursor = entries.iter().position(enabled);
            if let Some(key) = &search.highlighted {
                let Some(index) = entries.iter().position(|row| &row.key == key) else {
                    invalid = true;
                    return;
                };
                if !enabled(&entries[index]) {
                    invalid = true;
                    return;
                }
                cursor = Some(index);
            }
            let target = search.jump(ctx, &entries, jump, &jump_labels);
            if let Some(key) = target
                && !composing
                && !field.changed()
            {
                selected = Some(Ticket(self.epoch, key));
            }
            if entries.is_empty() {
                caption(
                    ui,
                    crate::locale::tr("No matches found.", "일치하는 항목이 없습니다."),
                );
                return;
            }
            if !composing
                && field.has_focus()
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown))
            {
                cursor = cursor.and_then(|at| {
                    (1..=entries.len())
                        .map(|i| (at + i) % entries.len())
                        .find(|&i| enabled(&entries[i]))
                });
            }
            if !composing
                && field.has_focus()
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp))
            {
                cursor = cursor.and_then(|at| {
                    (1..=entries.len())
                        .map(|i| (at + entries.len() - i) % entries.len())
                        .find(|&i| enabled(&entries[i]))
                });
            }
            // Don't treat a simultaneous query change, focus transfer or
            // keyboard repeat as acceptance of a newly highlighted result.
            let highlight = cursor.map(|index| &entries[index].key);
            let moved = search.highlighted.as_ref() != highlight;
            let enter = !moved
                && !composing
                && field.has_focus()
                && ui.memory(|m| m.had_focus_last_frame(field.id))
                && ui.input(plain_enter);
            search.highlighted = highlight.cloned();
            search.reveal |= moved;
            egui::ScrollArea::vertical()
                .max_height(ui.available_height())
                .show(ui, |ui| {
                    let mut hints = jump_labels.iter();
                    for (i, item) in entries.iter().enumerate() {
                        let hint = if enabled(item) {
                            hints.next().and_then(Option::as_deref)
                        } else {
                            None
                        };
                        let highlighted = cursor == Some(i);
                        let saved = Scope::Favorites.includes(item, &favorites);
                        let editable = can_star && enabled(item) && item.local_environment;
                        let (response, button) = ui
                            .push_id((self.epoch, &item.key), |ui| {
                                if !enabled(item) {
                                    ui.disable();
                                }
                                display::model(
                                    ui,
                                    item,
                                    item.key.instance == active.0 && item.key.slug == active.1,
                                    highlighted,
                                    qualified || item.provider != item.label,
                                    display::Star {
                                        saved,
                                        editable,
                                        hover_only: search.scope == Scope::Favorites
                                            && search.query.trim().is_empty(),
                                    },
                                    hint,
                                )
                            })
                            .inner;
                        let response = response.on_disabled_hover_text(transfer::blocked_reason());
                        #[cfg(test)]
                        {
                            self.points.push((
                                item.key.instance.clone(),
                                item.provider.clone(),
                                response.interact_rect.union(button.interact_rect).center(),
                            ));
                            self.stars.push((button.id, button.interact_rect));
                        }
                        if stars.clicked(
                            &button,
                            editable && !opening && !composing && !field.changed(),
                        ) {
                            favorite = Some(star::Request {
                                choice: Ticket(self.epoch, item.key.clone()),
                                favorite: !saved,
                            });
                        }
                        if !enabled(item) {
                            continue;
                        }
                        // A pointer already hit this row. Keyboard/AX can also
                        // produce clicked(), even on a completely clipped row.
                        let pointer = response.clicked_by(egui::PointerButton::Primary);
                        let clicked = response.clicked() && !pointer;
                        let mut accept = pointer && valid_click(&response);
                        if highlighted || clicked {
                            let center = response.rect.center();
                            let visible = response.interact_rect.contains(center)
                                && ctx.content_rect().contains(center)
                                && ctx.layer_id_at(center) == Some(response.layer_id);
                            if !composing {
                                if (highlighted && (search.reveal || (enter && !visible)))
                                    || (clicked && !visible)
                                {
                                    response.scroll_to_me_animation(
                                        None,
                                        egui::style::ScrollAnimation::none(),
                                    );
                                }
                                accept |= visible
                                    && (clicked || (highlighted && enter && search.visible));
                            }
                            if highlighted {
                                search.visible = visible;
                                search.reveal &= composing;
                            }
                        }
                        if accept && !opening && !composing && !field.changed() {
                            selected = Some(Ticket(self.epoch, item.key.clone()));
                        }
                    }
                });
        });
        search.star_press = stars.hold;
        if invalid || (!opening && modal.should_close()) {
            self.close();
            return None;
        }
        if stars.owned || stars.previous.is_some() {
            return favorite.map(Pick::Favorite);
        }
        if selected.is_some() {
            self.close();
        }
        selected.map(Pick::Model)
    }
}

impl App {
    fn current_model_visit(&self) -> Option<Visit> {
        let target = self.command_target()?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock) {
            return None;
        }
        Visit::current(&target, &self.settings, clock, &self.provider)
    }

    pub(crate) fn observe_model_picker(&mut self) {
        let visit = self.current_model_visit();
        if visit.is_none() && self.commands.picker.open() && self.awaiting_composer_reply() {
            self.commands.picker.displace();
        }
        self.commands.picker.observe(visit);
    }

    pub(super) fn open_models(&mut self) {
        self.observe_model_picker();
        self.commands.palette = false;
        self.commands.picker.start();
    }

    fn choose_model(&mut self, ticket: Ticket) {
        if let Some((instance, slug)) = self.commands.picker.checked(
            self.current_model_visit(),
            &self.config,
            &self.detail,
            ticket,
        ) {
            self.change_model(instance, slug);
        }
    }

    pub(crate) fn models(&mut self, ui: &mut Ui) {
        // An open trigger only updates its anchor. The window rechecks the
        // visit before handling input, even when this toolbar is not drawn.
        // Keep reply-time and explicit-choice checks independent.
        if !self.commands.picker.open() {
            self.observe_model_picker();
        }
        self.commands
            .picker
            .trigger(ui, &self.config, (&self.provider, &self.model));
    }

    pub(super) fn model_window(&mut self, ctx: &Context) {
        let _ = self.model_window_with_favorites(ctx, false);
    }

    pub(super) fn model_window_with_favorites(
        &mut self,
        ctx: &Context,
        allow_favorites: bool,
    ) -> Option<FavoriteIntent> {
        self.observe_model_picker();
        if !self.commands.picker.open() {
            return None;
        }
        let composing = self.commands.ime_owner.is_some();
        let editing = ctx.wants_keyboard_input();
        let step = if self.settings.visible || self.rename.is_some() || self.commands.palette {
            None
        } else {
            self.commands
                .picker
                .menu_step(ctx, &self.config, composing, |when| {
                    self.shortcut_when(when, editing)
                })
        };
        let jump_labels = jumps::labels(&self.config, |when| self.shortcut_when(when, editing));
        // An in-flight mutation is not evidence of a saved option. The picker
        // already requires a live visit and an available, unambiguous model.
        let observed =
            if !self.pending_sync
                && !self.permission_pending()
                && self.sending.is_none()
                && ![
                    Job::Mutate,
                    Job::Thread,
                    Job::Shell,
                    Job::Create,
                    Job::Send,
                    Job::ModeLimits,
                ]
                .into_iter()
                .any(|job| self.jobs.busy(job))
            {
                self.command_target()
                    .filter(|target| {
                        // Preserve the legacy saved array path. For a configuration
                        // note require the same live project, detail and catalog.
                        self.detail["thread"]["modelSelection"]["options"]
                            .as_array()
                            .is_some_and(|a| !a.is_empty())
                            || (self.jobs.current_revision().is_some_and(|n| {
                                self.shell["snapshotSequence"].as_u64() == Some(n)
                            }) && self.jobs.provider_catalog_ready(self.jobs.provider_clock())
                                && target.resolve().is_some()
                                && self.settings.ready_checkout(target).is_some())
                    })
                    .map(|target| target.row)
            } else {
                None
            };
        let status = display::Status::for_current(
            &self.config,
            (&self.provider, &self.model),
            &self.runtime,
            &self.options,
            &self.detail["thread"],
            self.settings.accounts.blocked(&self.runtime).is_some(),
            observed,
        );
        match self.commands.picker.window(
            ctx,
            &self.config,
            (&self.provider, &self.model),
            status,
            WindowInput {
                composing,
                allow_favorites,
                step,
                jump_labels,
            },
        )? {
            Pick::Model(ticket) => {
                self.choose_model(ticket);
                None
            }
            Pick::Favorite(request) => self.commands.picker.checked_favorite(
                self.current_model_visit(),
                &self.config,
                &self.detail,
                allow_favorites,
                request,
            ),
        }
    }
}

#[cfg(test)]
mod tests;
