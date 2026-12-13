//! The thread-details shortcut is separate from opening the right tool
//! panel. Let the measured header choose its inline card or compact menu.
use super::{App, Context, Id, Response, Toggle, Workspace, s};
use egui::{Event, Popup};

#[derive(Clone, Copy)]
struct Header {
    pass: u64,
    visit: Id,
    popup: Id,
    inline: bool,
    requested: bool,
}

fn key(ctx: &Context) -> Id {
    Id::new(("thread-details-anchor", ctx.viewport_id()))
}

fn visit(env: &str, project: &str, root: &str, thread: &str, generation: u64) -> Id {
    Id::new((env, project, root, thread, generation))
}

fn single(ctx: &Context) -> bool {
    ctx.input(|i| {
        i.focused
            && !i.pointer.any_down()
            && i.events.iter().all(|event| {
                matches!(
                    event,
                    Event::Key { .. } | Event::MouseMoved(_) | Event::PointerMoved(_)
                )
            })
    }) && ctx.memory(|m| m.top_modal_layer().is_none())
}

impl App {
    pub(crate) fn request_thread_details(&self, ctx: &Context) {
        let Some(t) = self.command_target() else {
            return;
        };
        let Some(project) = self.settings.ready_checkout(&t) else {
            return;
        };
        let id = key(ctx);
        let Some(mut previous) = ctx.data(|d| d.get_temp::<Header>(id)) else {
            return;
        };
        let owner = visit(
            t.env,
            t.project,
            s(project, "workspaceRoot"),
            t.thread,
            t.generation,
        );
        if t.thread.trim().is_empty()
            || previous.visit != owner
            || previous.pass.checked_add(1) != Some(ctx.cumulative_pass_nr())
            || !single(ctx)
            || self.commands.maximized
            || self.outputs_sheet_layout(ctx)
            || self.forge.open()
            || self.permission_pending()
            || self.stash_open
            || !(Popup::is_id_open(ctx, previous.popup) || self.thread_navigation_owns_keys(ctx))
        {
            return;
        }
        previous.requested = true;
        ctx.data_mut(|d| d.insert_temp(id, previous));
    }
}

// Only a consecutive presentation of the same actual button can consume
// this key. A resized, replaced or hidden header cannot replay it later.
pub(in crate::inbox::chrome) fn anchor(bar: &Workspace<'_>, button: &Response) {
    let ctx = &button.ctx;
    if !button.enabled()
        || !button.rect.is_finite()
        || !button.interact_rect.contains(button.rect.center())
    {
        return;
    }
    let owner = visit(
        s(&bar.config["environment"], "environmentId"),
        s(bar.project, "id"),
        s(bar.project, "workspaceRoot"),
        s(bar.thread, "id"),
        bar.generation,
    );
    presented(ctx, owner, button, bar.inline);
}

fn presented(ctx: &Context, owner: Id, button: &Response, card: Option<Toggle>) {
    let popup = Popup::default_response_id(button);
    let id = key(ctx);
    let pass = ctx.cumulative_pass_nr();
    let current = Header {
        pass,
        visit: owner,
        popup,
        inline: card.is_some(),
        requested: false,
    };
    let old = ctx.data_mut(|d| {
        let old = d.get_temp::<Header>(id);
        d.insert_temp(id, current);
        old
    });
    if !button.enabled()
        || button.clicked()
        || !old.is_some_and(|h| {
            h.requested
                && h.pass.checked_add(1) == Some(pass)
                && h.visit == owner
                && h.popup == popup
                && h.inline == current.inline
        })
    {
        return;
    }
    if Popup::is_id_open(ctx, popup) {
        Popup::close_id(ctx, popup);
    } else if !Popup::is_any_open(ctx) {
        if let Some(toggle) = card {
            toggle.flip(ctx);
        } else {
            Popup::open_id(ctx, popup);
        }
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &Context, which: u8, inline: bool, request: bool) -> bool {
        let mut open = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            if request {
                let id = key(ctx);
                ctx.data_mut(|d| {
                    let mut h = d.get_temp::<Header>(id).unwrap();
                    h.requested = true;
                    d.insert_temp(id, h);
                });
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                let button = ui.button("Thread");
                let owner = Id::new(which);
                let toggle = inline.then(|| Toggle::for_thread(ctx, owner));
                presented(ctx, owner, &button, toggle);
                // The existing pointer menu and the shortcut must use one ID.
                Popup::menu(&button).show(|ui| {
                    ui.label("Thread details");
                });
                open = if inline {
                    Toggle::for_thread(ctx, owner).open
                } else {
                    Popup::is_id_open(ctx, Popup::default_response_id(&button))
                };
            });
        });
        open
    }

    #[test]
    fn card_visibility_is_per_thread_and_independent_from_the_menu() {
        let ctx = Context::default();
        assert!(frame(&ctx, 1, true, false));
        assert!(!frame(&ctx, 1, true, true));
        assert!(frame(&ctx, 2, true, false));
        assert!(!frame(&ctx, 1, true, false));
        assert!(!frame(&ctx, 1, false, false));
        assert!(frame(&ctx, 1, false, true));
        assert!(!frame(&ctx, 1, false, true));
        assert!(!frame(&ctx, 1, true, false));
        assert!(frame(&ctx, 1, true, true));
    }
    #[test]
    fn queued_toggle_never_retargets_a_new_visit_or_resized_canvas() {
        let ctx = Context::default();
        assert!(!frame(&ctx, 1, false, false));
        assert!(!frame(&ctx, 2, false, true));
        assert!(frame(&ctx, 2, true, true));
        assert!(!frame(&ctx, 2, false, true));
        assert!(!frame(&ctx, 2, false, false));
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        assert!(!frame(&ctx, 2, false, true));
    }
}
