//! The filename is inert. Only the trailing button can remove a draft
//! attachment; no file access, URL, or attachment data is needed to draw it.
use super::*;
use egui::{
    Event, Id, Key, PointerButton, Rect, Response, Sense, WidgetInfo, WidgetType,
    scroll_area::ScrollSource,
};

pub(super) mod picker;
#[cfg(test)]
mod tests;

impl App {
    fn attachment_owner(&self) -> Option<Id> {
        if !self.can_send_draft()
            || self.commands.ime_active()
            || self.commands.palette
            || self.commands.picker.open()
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.rename.is_some()
            || self.stash_open
            || self.jobs.busy(Job::Send)
            || self.jobs.busy(Job::Create)
        {
            return None;
        }
        let t = self.command_target()?;
        let project = self.settings.ready_checkout(&t)?;
        let owner = Id::new((
            "composer-attachments",
            t.env,
            t.project,
            t.thread,
            t.generation,
            s(project, "workspaceRoot"),
            &t.row["worktreePath"],
            self.jobs.provider_clock(),
        ));
        Some(stamp(owner, &self.draft.attachments))
    }

    pub(super) fn draft_attachments(&mut self, ui: &mut Ui) {
        if self.draft.attachments.is_empty() {
            return;
        }
        let owner = self.attachment_owner();
        if let Some(index) = strip(ui, owner, &self.draft.attachments)
            && owner.is_some()
            && owner == self.attachment_owner()
            && unique(&self.draft.attachments, index)
        {
            let a = self.draft.attachments.remove(index);
            self.load(
                Job::Mutate,
                "attachments.delete",
                json!({"attachmentId":a["id"]}),
            );
        }
    }
}

// A changed neighbor also invalidates the press: list order determines the
// mouse target. Never store the message text or any file content here.
fn stamp(owner: Id, files: &[Value]) -> Id {
    files.iter().fold(owner, |v, a| {
        v.with((
            s(a, "id"),
            s(a, "name"),
            s(a, "type"),
            s(a, "mimeType"),
            a["sizeBytes"].as_u64(),
        ))
    })
}
fn unique(files: &[Value], index: usize) -> bool {
    let Some(a) = files.get(index) else {
        return false;
    };
    let id = s(a, "id");
    !id.is_empty()
        && id.trim() == id
        && files.iter().filter(|b| s(b, "id").trim() == id).count() == 1
}

// Match client-runtime/state/attachments.ts: round upwards before choosing
// the unit, and round half up (not to even) for a positive tenth of a MB.
fn size(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    match kb {
        0 => crate::locale::tr("0 bytes", "0바이트").to_owned(),
        1..=1023 => format!("{kb} KB"),
        _ => {
            let tenths = (u128::from(bytes) * 10 + 524288) / 1048576;
            format!("{}.{} MB", tenths / 10, tenths % 10)
        }
    }
}

#[derive(Clone, Copy)]
struct Visit {
    pass: u64,
    owner: Option<Id>,
    held: Option<(Id, Rect)>,
    removed: Option<(Rect, f64)>,
}

fn strip(ui: &mut Ui, owner: Option<Id>, files: &[Value]) -> Option<usize> {
    let ctx = ui.ctx().clone();
    let slot = Id::new(("draft-attachment-visit", ctx.viewport_id()));
    let owner = owner.filter(|_| {
        ui.is_enabled()
            && ctx.input(|i| i.focused)
            && ctx.memory(|m| m.allows_interaction(ui.layer_id()) && m.top_modal_layer().is_none())
            && !egui::Popup::is_any_open(&ctx)
    });
    let pass = ctx.cumulative_pass_nr();
    let last_frame = ctx.data(|d| d.get_temp::<Visit>(slot));
    let previous = last_frame.filter(|v| v.pass.checked_add(1) == Some(pass) && v.owner == owner);
    let mut visit = Visit {
        pass,
        owner,
        held: None,
        removed: last_frame.and_then(|v| v.removed),
    };
    let mut remove = None;
    let height = ui.text_style_height(&egui::TextStyle::Body).max(28.);
    egui::ScrollArea::vertical()
        .id_salt(("draft-files", owner))
        .scroll_source(ScrollSource::SCROLL_BAR | ScrollSource::MOUSE_WHEEL)
        .min_scrolled_height(height)
        .max_height(3. * height + 2. * ui.spacing().item_spacing.y)
        .show(ui, |ui| {
            let bar = ui.spacing().scroll;
            if files.len() > 3 && bar.floating {
                ui.set_width((ui.available_width() - bar.bar_width).max(1.));
            }
            for (i, a) in files.iter().enumerate() {
                let enabled = owner.is_some() && unique(files, i);
                let id = slot.with((owner, i, s(a, "id")));
                let r = row(ui, a, id, enabled, height);
                if r.gained_focus() && !r.interact_rect.contains(r.rect.center()) {
                    r.scroll_to_me(None);
                }
                if enabled
                    && let Some(last) = previous
                    && activate(&r, last.held, &mut visit.held)
                {
                    // The next file can slide under the pointer after removal. A
                    // click on the inert name, however, must not swallow a quick ×.
                    if r.clicked_by(PointerButton::Primary) {
                        let time = ctx.input(|i| i.time);
                        let delay = ctx.options(|o| o.input_options.max_double_click_delay);
                        let again = visit
                            .removed
                            .is_some_and(|(rect, t)| time - t < delay && rect.intersects(r.rect));
                        visit.removed = Some((r.rect, time));
                        if again {
                            continue;
                        }
                    }
                    remove = Some(i);
                }
            }
        });
    ctx.data_mut(|d| d.insert_temp(slot, visit));
    remove
}

fn row(ui: &mut Ui, a: &Value, id: Id, enabled: bool, height: f32) -> Response {
    let name = s(a, "name");
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let mut hit = rect;
    hit.min.x = (rect.max.x - 28.).max(rect.min.x);
    let mut body = rect;
    body.max.x = hit.left() - 6.;
    if let Some(bytes) = a["sizeBytes"].as_u64() {
        let text =
            ui.painter()
                .layout_no_wrap(size(bytes), egui::FontId::proportional(12.), muted());
        let origin = body.right_center() - vec2(text.size().x, text.size().y / 2.);
        if origin.x - body.left() > 36. {
            ui.painter().galley(origin, text, muted());
            body.max.x = origin.x - 6.;
        }
    }
    if body.is_positive() {
        ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::left_to_right(Align::Center)),
        )
        .add(egui::Label::new(name).selectable(false).truncate());
    }
    let r = ui.interact(
        hit,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if enabled && (r.hovered() || r.has_focus()) {
        ui.painter().rect_stroke(
            hit.shrink(1.),
            5,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    icon(
        ui,
        hit.center(),
        Icon::Close,
        if enabled { ink() } else { muted() },
    );
    let label = crate::locale::message!("Remove {name}", "{name} 제거");
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, &label));
    r.on_hover_text(label)
}

fn activate(r: &Response, prior: Option<(Id, Rect)>, held: &mut Option<(Id, Rect)>) -> bool {
    if !r.enabled()
        || !(r.is_pointer_button_down_on() || r.clicked())
        || !r.interact_rect.contains(r.rect.center())
        || r.ctx.layer_id_at(r.rect.center()) != Some(r.layer_id)
    {
        return false;
    }
    let primary = PointerButton::Primary;
    let mouse = r.clicked_by(primary);
    let down = r.is_pointer_button_down_on();
    let focused = r.has_focus() && !r.gained_focus();
    r.ctx.input(|input| {
        let mut armed = prior == Some((r.id, r.rect));
        let mut released = false;
        let mut keyboard = None;
        for event in &input.raw.events {
            match event {
                Event::PointerButton {
                    button,
                    pressed,
                    pos,
                    modifiers,
                } if *button == primary
                    && modifiers.is_none()
                    && r.interact_rect.contains(*pos)
                    && !released
                    && armed != *pressed =>
                {
                    armed = true;
                    released = !*pressed;
                }
                Event::Key {
                    key: key @ (Key::Enter | Key::Space),
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.is_none() && keyboard.is_none() => keyboard = Some(*key),
                Event::Text(text) if text == " " && keyboard == Some(Key::Space) => {}
                Event::PointerButton { .. }
                | Event::Key { pressed: true, .. }
                | Event::Ime(_)
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Cut
                | Event::Copy
                | Event::WindowFocused(_) => return false,
                _ => {}
            }
        }
        if let Some(key) = keyboard {
            return focused
                && !armed
                && !mouse
                && !input.pointer.any_down()
                && input.key_pressed(key);
        }
        if armed && down && !released {
            *held = Some((r.id, r.rect));
        }
        mouse && released
    })
}
