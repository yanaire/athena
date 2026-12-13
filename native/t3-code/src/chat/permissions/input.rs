//! Never transfer a permission choice to a newly arrived prompt. The
//! ordinary overflow menu also contains unrelated controls, so track the
//! radio IDs, not just the popup's layer.
use super::*;
use egui::{Context, Event};

#[derive(Clone)]
struct InputOwner {
    popup: Id,
    radios: Vec<Id>,
    target: Id,
    pass: u64,
    standalone: bool,
}

fn key() -> Id {
    Id::new("desktop-permission-owner")
}

pub(super) fn remember(ui: &Ui, target: Id, standalone: bool, radios: &[Id]) {
    let owner = InputOwner {
        popup: ui.layer_id().id,
        radios: radios.to_vec(),
        target,
        pass: ui.ctx().cumulative_pass_nr(),
        standalone,
    };
    ui.data_mut(|d| d.insert_temp(key(), owner));
}

impl App {
    pub(crate) fn displace_permission_menu(&self, ctx: &Context, settings: bool) -> bool {
        let Some(owner) = ctx.data_mut(|d| {
            let result = d.get_temp::<InputOwner>(key());
            d.remove::<InputOwner>(key());
            result
        }) else {
            return false;
        };
        if owner.pass.checked_add(1) != Some(ctx.cumulative_pass_nr())
            || !Popup::is_id_open(ctx, owner.popup)
        {
            return false;
        }
        let obscured = settings
            || self.outputs_sheet_layout(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some_and(|l| l.id != owner.popup));
        if !obscured && owner.target == self.permission_menu().owner {
            return false;
        }
        owner.displace(ctx)
    }
}

impl InputOwner {
    fn displace(&self, ctx: &Context) -> bool {
        let focused = ctx.memory(|m| m.focused());
        let owned = focused.map_or(self.standalone, |id| self.radios.contains(&id));
        if owned || self.standalone {
            Popup::close_id(ctx, self.popup);
        }
        if !owned {
            return false;
        }
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                !matches!(
                    event,
                    Event::Key {
                        key: Key::Enter | Key::Space,
                        pressed: true,
                        ..
                    } | Event::Text(_)
                        | Event::Paste(_)
                        | Event::Ime(_)
                )
            })
        });
        if let Some(id) = focused {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{ImeEvent, RawInput};
    #[test]
    fn overflow_only_owns_the_radios_and_not_sibling_or_other_editors() {
        for (separate, other) in [(true, true), (false, true), (false, false), (true, false)] {
            let ctx = Context::default();
            let popup = Id::new("menu");
            let mode = popup.with("mode");
            let focus = if other { popup.with("other") } else { mode };
            let owner = InputOwner {
                popup,
                radios: vec![mode],
                target: Id::new("target"),
                pass: 0,
                standalone: separate,
            };
            let events = vec![
                Event::Key {
                    key: Key::Space,
                    pressed: true,
                    physical_key: None,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                Event::Key {
                    key: Key::Enter,
                    pressed: false,
                    physical_key: None,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                Event::Ime(ImeEvent::Commit("한".into())),
                Event::Paste("user".into()),
            ];
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    Popup::open_id(ctx, popup);
                    ctx.memory_mut(|m| m.request_focus(focus));
                    assert_eq!(owner.displace(ctx), !other);
                    assert_eq!(ctx.input(|i| i.events.len()), if other { 4 } else { 1 });
                    assert_eq!(ctx.memory(|m| m.focused()), other.then_some(focus));
                    assert_eq!(Popup::is_id_open(ctx, popup), other && !separate);
                },
            );
        }
    }
}
