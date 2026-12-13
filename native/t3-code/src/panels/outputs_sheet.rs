//! Transient, local input ownership for the narrow Outputs preview.
//! Draw before application shortcuts: egui's modal layer alone only guards
//! widget interaction, not direct readers of Context::input.
use egui::{
    Area, Color32, Context, Event, FocusDirection, Frame, Id, Key, LayerId, Modal, Modifiers,
    Order, PointerState, Rect, Response, Sense, Ui, UiKind, Vec2, pos2,
};

#[cfg(feature = "athena-preview")]
mod host;

pub(super) fn wants_sheet(outputs: bool, maximized: bool, width: f32) -> bool {
    outputs && !maximized && width <= 980.
}

#[derive(Default)]
pub(super) struct State {
    active: Option<Visit>,
    held: Vec<Key>,
}

struct Visit {
    owner: Id,
    bounds: Rect,
    return_to: Option<Id>,
    armed: bool,
}

// RightPanelSheet.tsx uses the viewport, not the remaining chat lane.
fn bounds(screen: Rect) -> Rect {
    let width = if screen.width() < 760. {
        (screen.width() * 0.88).min(384.)
    } else {
        (screen.width() * 0.42).clamp(320., 448.)
    };
    Rect::from_min_max(pos2(screen.right() - width, screen.top()), screen.max)
}

fn layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new("athena-preview-sheet"))
}

fn competing(ctx: &Context) -> bool {
    egui::Popup::is_any_open(ctx)
        || ctx.memory(|m| {
            m.top_modal_layer().is_some_and(|top| top != layer())
                || m.areas()
                    .visible_layer_ids()
                    .iter()
                    .any(|l| *l != layer() && matches!(l.order, Order::Middle | Order::Foreground))
        })
}

// Keep the actual pointer history for the backend and next pass without
// exposing a modal release, scroll, or key to the background app. No global
// hooks or copies of clipboard, IME, file, or message payloads are kept.
#[must_use]
pub(crate) struct Shield {
    ctx: Context,
    pointer: PointerState,
    focus: Option<Id>,
    trap: bool,
}

impl Shield {
    fn take(ctx: &Context, focus: Option<Id>, trap: bool) -> Self {
        let pointer = ctx.input_mut(|i| {
            i.events.retain(|event| {
                matches!(
                    event,
                    Event::WindowFocused(_)
                        | Event::Screenshot { .. }
                        | Event::Key { pressed: false, .. }
                )
            });
            i.raw_scroll_delta = Vec2::ZERO;
            i.smooth_scroll_delta = Vec2::ZERO;
            std::mem::take(&mut i.pointer)
        });
        Self {
            ctx: ctx.clone(),
            pointer,
            focus,
            trap,
        }
    }
}

impl Drop for Shield {
    fn drop(&mut self) {
        let ctx = &self.ctx;
        // Editors can request focus explicitly even behind an egui modal.
        if self.trap || ctx.memory(|m| m.focused().is_none()) {
            let wanted = self.focus.filter(|&id| {
                ctx.read_response(id).is_some_and(|r| {
                    r.enabled() && r.sense.is_focusable() && (r.layer_id == layer()) == self.trap
                })
            });
            ctx.memory_mut(|m| {
                if let Some(id) = wanted {
                    if !m.has_focus(id) {
                        m.request_focus(id);
                    }
                } else if self.trap
                    && let Some(id) = m.focused()
                {
                    m.surrender_focus(id);
                }
            });
        }
        ctx.input_mut(|i| i.pointer = std::mem::take(&mut self.pointer));
    }
}

impl State {
    pub(super) fn visible(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        owner: Option<Id>,
        requested: bool,
        safe: bool,
        backdrop: Color32,
        render: impl FnOnce(&mut Ui) -> Response,
    ) -> (Option<Shield>, bool) {
        let previous = self.active.take();
        // A held dismissal key cannot immediately activate the old editor.
        if !self.held.is_empty() {
            ctx.input_mut(|input| {
                input.events.retain(|e| !matches!(e,
                    Event::Key { key, pressed: true, repeat: true, .. } if self.held.contains(key)
                ));
                self.held.retain(|k| input.keys_down.contains(k));
            });
        }
        // App::switch replaces Tools before update reaches this method.
        // A new owner must not inherit the previous layer's last gesture.
        let detached = previous.is_none() && ctx.memory(|m| m.top_modal_layer() == Some(layer()));
        if previous.is_none() && !requested && !detached {
            return (None, false);
        }
        let (focused, ime) = ctx.input(|i| {
            (
                i.focused,
                i.events.iter().any(|e| matches!(e, Event::Ime(_))),
            )
        });
        let available = safe && !competing(ctx);
        let Some(owner) = owner.filter(|_| {
            !detached && requested && available && (previous.is_some() || (focused && !ime))
        }) else {
            // The hit test and modal layer are from the previous pass. Do not
            // deliver its last click/Escape to a newly foregrounded dialog.
            if previous.is_none() && !detached {
                return (None, false);
            }
            ctx.request_discard("Outputs sheet released its modal layer");
            self.held = ctx.input(|i| i.keys_down.iter().copied().collect());
            let restore = previous
                .filter(|old| focused && available && owner == Some(old.owner))
                .and_then(|old| old.return_to);
            if let Some(id) = ctx.memory(|m| m.focused())
                && ctx.read_response(id).is_some_and(|r| r.layer_id == layer())
            {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            return (Some(Shield::take(ctx, restore, false)), false);
        };
        let rect = bounds(ctx.content_rect());
        let same = previous
            .as_ref()
            .is_some_and(|v| v.owner == owner && v.bounds == rect);
        let first = previous.is_none();
        // egui can report a valid click when the window regained focus
        // between press and release. Only a matching live press may commit.
        let (armed, live) = ctx.input(|i| {
            let mixed = i.pointer.any_released()
                && i.events.iter().any(|e| {
                    matches!(
                        e,
                        Event::Key { pressed: true, .. }
                            | Event::Text(_)
                            | Event::Paste(_)
                            | Event::Cut
                    )
                });
            let ready = focused && same && !ime && !mixed;
            let valid =
                ready && (i.pointer.any_pressed() || previous.as_ref().is_some_and(|v| v.armed));
            (
                valid && i.pointer.any_down(),
                ready && (valid || !i.pointer.any_released()),
            )
        });
        let focus = ctx.memory(|m| m.focused());
        let return_to = match previous {
            Some(v) if v.owner == owner => v.return_to,
            Some(_) => None,
            None => focus,
        };
        if same && focused && !live {
            // An ignored release must not disable hit testing for the next press.
            ctx.request_discard("Refresh Outputs hit targets after canceled input");
        }
        if !same {
            ctx.memory_mut(|m| {
                if let Some(id) = focus {
                    m.surrender_focus(id);
                }
                m.move_focus(FocusDirection::None);
            });
            ctx.request_discard("Measure Outputs sheet before interaction");
        }
        self.active = Some(Visit {
            owner,
            bounds: rect,
            return_to,
            armed,
        });
        let escape = ctx.input_mut(|i| {
            self.held = i.keys_down.iter().copied().collect();
            let esc = live
                && i.events.iter().any(|event| {
                    matches!(event,
                        Event::Key { key: Key::Escape, pressed: true, repeat: false, modifiers, .. }
                            if *modifiers == Modifiers::NONE
                    )
                });
            // egui buttons otherwise treat even Ctrl+Enter and held Enter as
            // clicks. Only fresh, plain keyboard activation belongs to us.
            i.events.retain(|e| {
                !matches!(e, Event::Key {
                key: Key::Enter | Key::Space, pressed: true, modifiers, repeat, ..
            } if !live || esc || *repeat || *modifiers != Modifiers::NONE)
            });
            esc
        });
        let id = layer().id;
        let area = Area::new(id)
            .kind(UiKind::Modal)
            .order(Order::Foreground)
            .sense(Sense::hover())
            .fixed_pos(rect.min)
            .default_size(rect.size())
            .movable(false)
            .constrain(false)
            .fade_in(false);
        let modal = Modal::new(id)
            .area(area)
            .frame(Frame::NONE)
            .backdrop_color(backdrop)
            .show(ctx, |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                ui.set_clip_rect(rect);
                ui.push_id(
                    (owner, rect.left().to_bits(), rect.height().to_bits()),
                    |ui| {
                        if !live || escape {
                            ui.disable();
                        }
                        render(ui)
                    },
                )
                .inner
            });
        let close = live
            && modal.is_top_modal
            && !modal.any_popup_open
            && (escape
                || modal.inner.clicked()
                || (modal
                    .backdrop_response
                    .clicked_by(egui::PointerButton::Primary)
                    && ctx.input(|i| i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)))));
        let inside = ctx
            .memory(|m| m.focused())
            .filter(|&id| ctx.read_response(id).is_some_and(|r| r.layer_id == layer()));
        let tabbing = ctx.input(|i| i.key_pressed(Key::Tab));
        let target = if !focused || close || (inside.is_none() && tabbing) {
            None
        } else if first || inside.is_none() {
            Some(modal.inner.id)
        } else {
            inside
        };
        if close {
            ctx.request_discard("Dismissed Outputs sheet");
        }
        (Some(Shield::take(ctx, target, true)), close)
    }
}

#[cfg(test)]
mod tests;
