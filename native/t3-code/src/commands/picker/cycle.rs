//! v0.1.15 ModelPickerContent: provider browsing is local, separate from
//! selecting a model or asking the host to change any setting.
use super::*;
use egui::{Event, LayerId, Order};

pub(super) enum Step {
    Previous,
    Next,
    Blocked,
}

impl Picker {
    pub(super) fn provider_step(
        &self,
        ctx: &Context,
        config: &Value,
        composing: bool,
        applies: impl Fn(&Value) -> bool,
    ) -> Option<Step> {
        let search = self.search.as_ref()?;
        if composing || !search.focused {
            return None;
        }
        let layer = LayerId::new(Order::Foreground, search.popup_id(self.epoch));
        let focused = ctx.memory(|m| m.focused().filter(|_| m.top_modal_layer() == Some(layer)))?;
        if ctx.read_response(focused)?.layer_id != layer {
            return None;
        }
        let (key, mods, step) = ctx.input(|input| {
            if !input.focused {
                return None;
            }
            let mixed = input.pointer.any_down()
                || input
                    .events
                    .iter()
                    .filter(|event| {
                        matches!(
                            event,
                            Event::Key { pressed: true, .. }
                                | Event::PointerButton { .. }
                                | Event::Text(_)
                                | Event::Paste(_)
                                | Event::Cut
                                | Event::Ime(_)
                                | Event::WindowFocused(_)
                        )
                    })
                    .count()
                    != 1;
            input.events.iter().find_map(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } = event
                else {
                    return None;
                };
                let key_name = key_id(*key);
                // The modal editor is not the composer. Look up the *last
                // applicable* rule, not just the last provider command.
                let binding = unassigned::resolve(
                    rows(config, "keybindings"),
                    &key_name,
                    *modifiers,
                    false,
                    &applies,
                )
                .active?;
                let step = match s(binding, "command") {
                    "modelPicker.previousProvider" => Step::Previous,
                    "modelPicker.nextProvider" => Step::Next,
                    _ => return None,
                };
                Some((
                    *key,
                    *modifiers,
                    if *repeat || mixed {
                        Step::Blocked
                    } else {
                        step
                    },
                ))
            })
        })?;
        // Unlike consume_key, match modifiers exactly. Keep releases and all
        // unrelated events, including text and composition, for their owners.
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                !matches!(event,
            Event::Key{key:k, pressed:true, modifiers, ..} if (*k,*modifiers)==(key,mods))
            })
        });
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        Some(step)
    }
}

impl Search {
    pub(super) fn popup_id(&self, epoch: u64) -> Id {
        Id::new(("model-palette", epoch, self.anchor.is_some()))
    }

    pub(super) fn cycle(
        &mut self,
        step: Step,
        entries: &[Item<'_>],
        current: Option<&Item<'_>>,
        favorites: &HashSet<(&str, &str)>,
        ctx: &Context,
        popup: Id,
    ) {
        if matches!(step, Step::Blocked) {
            return;
        }
        let mut scopes: Vec<_> = std::iter::once(Scope::Favorites)
            .chain(
                filters::providers(entries)
                    .filter(|row| row.barrier != Barrier::Provider)
                    .map(Scope::provider),
            )
            .collect();
        let n = scopes.len();
        let at = scopes.iter().position(|item| item == &self.scope);
        // All is a native convenience, not an extra step in the web cycle.
        let to = if matches!(step, Step::Next) {
            at.map_or(0, |i| (i + 1) % n)
        } else {
            (at.unwrap_or(0) + n - 1) % n
        };
        self.scope = scopes.swap_remove(to);
        self.query.clear();
        egui::TextEdit::store_state(ctx, popup.with("query"), Default::default());
        self.focused = false;
        self.visible = false;
        self.reveal = true;
        self.highlighted = current
            .filter(|item| self.scope.includes(item, favorites))
            .map(|item| item.key.clone());
    }
}
