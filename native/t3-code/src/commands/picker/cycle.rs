//! ModelPickerContent: browsing providers only changes the filter; jumping
//! selects an eligible model through the same ticket as an explicit click.
use super::*;
use egui::{Event, LayerId, Order};

pub(super) enum Step {
    Previous,
    Next,
    Jump(usize),
    Blocked,
}

impl Picker {
    pub(super) fn menu_step(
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
                                | Event::Copy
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
                // applicable* rule, not just the last picker command.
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
                    cmd => Step::Jump(jumps::index(cmd)?),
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

    /// Indices address the filtered menu order, not the catalogue or the
    /// viewport. The first nine enabled entries must match the preceding
    /// render, even when a settings response reorders identical slugs.
    pub(super) fn jump(
        &mut self,
        ctx: &Context,
        entries: &[Item<'_>],
        index: Option<usize>,
        labels: &jumps::Labels,
    ) -> Option<KeyPair> {
        let mut table = Id::new((&self.scope, self.current, labels));
        let mut choice = None;
        for (i, row) in entries
            .iter()
            .filter(|x| x.barrier == Barrier::Existing)
            .take(9)
            .enumerate()
        {
            table = table.with((&row.key, &row.name, &row.provider));
            if index == Some(i) {
                choice = Some(&row.key);
            }
        }
        let pass = ctx.cumulative_pass_nr();
        let (last, previous) = self.jumps.replace((pass, table))?;
        if last.checked_add(1) != Some(pass) || previous != table {
            return None;
        }
        choice.cloned()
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
        if matches!(step, Step::Blocked | Step::Jump(_)) {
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
