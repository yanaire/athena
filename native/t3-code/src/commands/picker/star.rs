//! A star never borrows a model-selection click. This layer emits only the
//! desired state for the current frame; the caller owns authorization and I/O.
use super::*;
use egui::{Event, PointerButton, Response};

pub(super) struct Request {
    pub(super) choice: Ticket,
    pub(super) favorite: bool,
}

pub(super) fn allowed(config: &Value, visit: &Visit, permit: bool) -> bool {
    let values = &config["settings"]["favorites"];
    permit
        && !visit.environment.trim().is_empty()
        && config["environment"]["environmentId"] == visit.environment
        && !Policy::from_config(config).locked("favorites")
        && (values.is_null()
            || values.as_array().is_some_and(|list| {
                list.iter().all(|v| {
                    !s(v, "provider").trim().is_empty() && !s(v, "model").trim().is_empty()
                })
            }))
}

fn in_environment(config: &Value, visit: &Visit, instance: &str) -> bool {
    filters::provider(config, instance).is_some_and(|p| {
        p.get("environmentId")
            .is_none_or(|id| id == &visit.environment)
    })
}

impl Picker {
    pub(super) fn checked_favorite(
        &self,
        current: Option<Visit>,
        config: &Value,
        detail: &Value,
        permit: bool,
        request: Request,
    ) -> Option<FavoriteIntent> {
        let visit = current.as_ref()?;
        if self.search.is_none()
            || !allowed(config, visit, permit)
            || !in_environment(config, visit, &request.choice.1.instance)
        {
            return None;
        }
        let (provider, model) = self.checked(current, config, detail, request.choice)?;
        let intent = FavoriteIntent {
            provider,
            model,
            favorite: request.favorite,
        };
        let saved =
            filters::favorites(config).contains(&(intent.provider.as_str(), intent.model.as_str()));
        (saved != intent.favorite).then_some(intent)
    }
}

#[derive(Default)]
pub(super) struct Frame {
    pub(super) previous: Option<Id>,
    pub(super) hold: Option<Id>,
    pub(super) owned: bool,
}

impl Frame {
    pub(super) fn clicked(&mut self, button: &Response, ready: bool) -> bool {
        let ctx = &button.ctx;
        let center = button.rect.center();
        let primary = button.clicked_by(PointerButton::Primary);
        let down = button.is_pointer_button_down_on();
        let on_button = button.contains_pointer()
            && ctx.input(|i| i.pointer.primary_pressed() || i.pointer.primary_released());
        let focused = button.has_focus();
        let keys = (focused || on_button || primary || down)
            && ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space));
        if !(down || primary || keys || on_button) {
            return false;
        }
        self.owned = true;
        let visible = button.interact_rect.contains(center)
            && ctx.content_rect().contains(center)
            && ctx.layer_id_at(center) == Some(button.layer_id);
        if keys {
            // Do not leave an activation for a highlighted model. Tab focus
            // transfer, several keys together and repeat are not confirmation.
            let mut fresh = false;
            let mut count = 0;
            ctx.input_mut(|i| {
                i.events.retain(|event| {
                    if let Event::Key {
                        key: Key::Enter | Key::Space,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } = event
                    {
                        count += 1;
                        fresh = !*repeat && *modifiers == Modifiers::NONE;
                        return false;
                    }
                    true
                });
            });
            if !visible {
                button.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
            }
            return ready
                && focused
                && !on_button
                && visible
                && count == 1
                && fresh
                && !primary
                && !down
                && ctx.memory(|m| m.had_focus_last_frame(button.id));
        }
        if !ready || !visible || !ctx.input(|i| i.focused) {
            return false;
        }
        // If the row, permission, saved state, profile or scope disappears
        // for even one frame, do not re-arm a held or delayed release.
        let started_here = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, Event::PointerButton {
                    pos, button: PointerButton::Primary, pressed: true, ..
                } if button.interact_rect.contains(*pos))
            })
        });
        if !(started_here || self.previous == Some(button.id)) {
            return false;
        }
        if down && ctx.input(|i| i.pointer.primary_down()) {
            self.hold = Some(button.id);
        }
        primary && valid_click(button)
    }
}
