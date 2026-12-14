//! A paperclip press belongs to the conversation that was visible when
//! it began. The control can keep its egui ID even when its owner changes.
use super::*;

#[derive(Clone, Copy)]
struct Contact {
    owner: Id,
    button: Id,
    pass: u64,
    held: Option<(Id, Rect)>,
}

pub(in crate::chat) fn requested(app: &App, ui: &mut Ui) -> bool {
    let busy = app.jobs.busy(Job::Attachment);
    let allowed = !busy
        && !app.commands.ime_active()
        && !app.commands.palette
        && !app.commands.picker.open()
        && !app.composer_covered()
        && !app.stash_open
        && app.rename.is_none()
        && !app.guest.dialog_open()
        && !app.inbox.tag_dialog_open()
        && !app.tools.review.dialog_open();
    let owner = if allowed {
        app.attachment_visit()
    } else {
        None
    };
    control(ui, owner, busy)
}

fn control(ui: &mut Ui, owner: Option<Id>, busy: bool) -> bool {
    let r = button(ui, Icon::Paperclip, "", false);
    let hint = if busy {
        // No byte count or upload fraction is available from the host.
        // Paint inside the existing button, without another tab stop.
        let center = r.rect.right_top() + vec2(-7., 7.);
        let p = ui.painter_at(r.rect);
        p.circle_filled(center, 6., surface());
        let pen = Stroke::new(1.2_f32, ink());
        p.circle_stroke(center, 4.5, pen);
        p.line_segment([center, center - vec2(0., 2.6)], pen);
        p.line_segment([center, center + vec2(2., 1.)], pen);
        crate::locale::tr("Attaching file…", "파일 첨부 중…")
    } else {
        crate::locale::tr("Attach file", "파일 첨부")
    };
    let r = r.on_hover_text(hint);
    let slot = Id::new(("pick-draft-file", ui.ctx().viewport_id()));
    let Some(owner) = owner.filter(|_| {
        !busy
            && r.enabled()
            && ui.input(|i| i.focused)
            && ui.memory(|m| m.allows_interaction(r.layer_id) && m.top_modal_layer().is_none())
            && !egui::Popup::is_any_open(ui.ctx())
    }) else {
        ui.data_mut(|d| d.remove::<Contact>(slot));
        return false;
    };
    let pass = ui.ctx().cumulative_pass_nr();
    let prior = ui.data(|d| d.get_temp::<Contact>(slot)).filter(|old| {
        old.owner == owner && old.button == r.id && old.pass.checked_add(1) == Some(pass)
    });
    let mut next = Contact {
        owner,
        button: r.id,
        pass,
        held: None,
    };
    let clicked = prior.is_some_and(|old| activate(&r, old.held, &mut next.held));
    ui.data_mut(|d| d.insert_temp(slot, next));
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Modifiers, Pos2, RawInput};

    #[derive(Default)]
    struct Scene {
        ctx: Context,
        opened: usize,
        point: Pos2,
    }
    impl Scene {
        fn frame(&mut self, owner: Option<usize>, busy: bool, events: Vec<Event>) {
            let _ = self.ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |c| {
                    egui::CentralPanel::default().show(c, |ui| {
                        self.point = ui.next_widget_position() + vec2(14., 14.);
                        self.opened += usize::from(control(ui, owner.map(Id::new), busy));
                    });
                },
            );
        }
    }
    fn pointer(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    #[test]
    fn same_button_needs_a_continuous_live_owner_and_an_idle_host() {
        for mode in 0..5 {
            let mut t = Scene::default();
            for _ in 0..2 {
                t.frame(Some(1), false, vec![]);
            }
            let p = t.point;
            t.frame(
                Some(1),
                mode == 1,
                vec![Event::PointerMoved(p), pointer(p, true)],
            );
            let end = if mode == 2 { Some(2) } else { Some(1) };
            if mode == 3 {
                t.frame(Some(2), false, vec![]);
            }
            if mode == 4 {
                t.frame(None, false, vec![]);
            }
            t.frame(end, false, vec![pointer(p, false)]);
            assert_eq!(t.opened, usize::from(mode == 0));
            t.frame(end, false, vec![pointer(p, true)]);
            t.frame(end, false, vec![pointer(p, false)]);
            assert_eq!(t.opened, 1 + usize::from(mode == 0));
        }
    }
}
