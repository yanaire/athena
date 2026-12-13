//! Previous/Next turn in the chat gutter. Keep navigation local to this
//! viewport: no find query, fold expansion, pagination or draft changes.
use super::{copy_button, hidden_queued_turn, rows, s};
use crate::{
    locale::tr,
    theme::{hover_fill, ink, muted},
};
use egui::{
    Align, Event, Id, Key, PointerButton, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType,
    scroll_area::ScrollAreaOutput, vec2,
};
use serde_json::Value;

const INSET: f32 = 24.;

#[derive(Hash)]
pub(super) struct Visit<'a> {
    pub environment: &'a str,
    pub project: &'a str,
    pub thread: &'a str,
    pub generation: u64,
    pub clock: (i64, u64),
    pub archived: bool,
}

impl Visit<'_> {
    fn owns(&self, row: &Value) -> bool {
        row.get("threadId").is_none_or(|v| v == self.thread)
            && row.get("projectId").is_none_or(|v| v == self.project)
            && row
                .get("environmentId")
                .is_none_or(|v| v == self.environment)
    }

    fn slots(&self, detail: &Value) -> Vec<(usize, Id)> {
        let thread = &detail["thread"];
        if [self.environment, self.project, self.thread]
            .iter()
            .any(|v| v.trim().is_empty())
            || thread["id"] != self.thread
            || thread["projectId"] != self.project
            || !self.owns(detail)
            || !self.owns(thread)
        {
            return vec![];
        }
        let items = rows(detail, "turnItems");
        let mut unique = std::collections::HashMap::new();
        for item in items {
            unique
                .entry(s(item, "id"))
                .and_modify(|one| *one = false)
                .or_insert(true);
        }
        items
            .iter()
            .enumerate()
            .filter_map(|(slot, row)| {
                let id = s(row, "id");
                (row["type"] == "user_message"
                    && row["createdBy"] == "user"
                    && row["context"]["guest"].is_null()
                    && !id.trim().is_empty()
                    && unique[id]
                    && self.owns(row)
                    && !hidden_queued_turn(detail, row))
                .then(|| (slot, Id::new(id)))
            })
            .collect()
    }
}

// Only opaque row IDs survive a frame. The ordered set, current row and
// visit must be continuous across mouse-down/up, even for A -> B -> A.
#[derive(Clone, Copy)]
struct Last {
    owner: Id,
    pass: u64,
    since: u64,
    current: usize,
    at_end: bool,
    jump: Option<usize>,
}

pub(super) struct Turns {
    slot: Id,
    last: Last,
    rows: Vec<(usize, Id)>,
    bounds: Vec<Rect>,
    buttons: [Rect; 2],
}

fn buttons(canvas: Rect, viewport: Rect, count: usize) -> Option<[Rect; 2]> {
    if count < 2 || viewport.left() - canvas.left() < 48. {
        return None;
    }
    // TimelineMinimap: 8pt steps, 6pt gaps and 20pt icon-micro buttons.
    let height = ((count - 1) as f32 * 8.).min((viewport.height() - 236.).max(64.));
    let center = egui::pos2(canvas.left() + 36., viewport.center().y);
    let rects = [-1., 1.].map(|sign| {
        Rect::from_center_size(
            center + vec2(0., sign * (height / 2. + 16.)),
            vec2(20., 20.),
        )
    });
    let gutter = Rect::from_x_y_ranges(canvas.left()..=viewport.left(), viewport.y_range());
    rects
        .iter()
        .all(|r| gutter.contains_rect(*r) && canvas.contains_rect(*r))
        .then_some(rects)
}

impl Turns {
    pub(super) fn begin(
        canvas: &Ui,
        area: &Ui,
        detail: &Value,
        visit: Visit<'_>,
        blocked: bool,
    ) -> Option<Self> {
        let slot = canvas.id().with("turn-navigation");
        if blocked
            || !area.is_enabled()
            || !canvas.is_enabled()
            || egui::Popup::is_any_open(canvas.ctx())
            || canvas.memory(|m| m.top_modal_layer().is_some())
            || canvas.input(|i| !i.focused || (i.pointer.any_down() && !only_press(i)))
        {
            return None;
        }
        let view = area.max_rect().intersect(area.clip_rect());
        let available = canvas.max_rect();
        let rows = visit.slots(detail);
        let buttons = buttons(available, view, rows.len())?;
        if !buttons.iter().all(|r| canvas.clip_rect().contains_rect(*r)) {
            return None;
        }
        // egui's interaction radius can extend into the lane. A selection
        // beginning there must never become a button press on release.
        if canvas.input(|i| {
            i.pointer.any_down()
                && !i
                    .pointer
                    .press_origin()
                    .is_some_and(|p| buttons.iter().any(|r| r.contains(p)))
        }) {
            return None;
        }
        let pass = canvas.ctx().cumulative_pass_nr();
        let owner = Id::new(visit)
            .with(&rows)
            .with(buttons.map(|r| [r.min.x.to_bits(), r.min.y.to_bits()]));
        let prior = canvas
            .data(|d| d.get_temp::<Last>(slot))
            .filter(|p| p.owner == owner && p.pass.checked_add(1) == Some(pass));
        let mut last = prior.unwrap_or(Last {
            owner,
            pass,
            since: pass,
            current: usize::MAX,
            at_end: false,
            jump: None,
        });
        last.pass = pass;
        if last.jump.is_some()
            && canvas.input(|i| {
                i.pointer.any_down()
                    || i.raw.events.iter().any(|e| {
                        !matches!(
                            e,
                            Event::PointerMoved(_)
                                | Event::MouseMoved(_)
                                | Event::Key { pressed: false, .. }
                        )
                    })
            })
        {
            last.jump = None;
        }
        Some(Self {
            slot,
            last,
            rows,
            bounds: vec![],
            buttons,
        })
    }

    pub(super) fn jumping(&self) -> bool {
        self.last.jump.is_some()
    }

    pub(super) fn row(&mut self, ui: &Ui, slot: usize, rect: Rect) {
        if self
            .rows
            .get(self.bounds.len())
            .is_some_and(|r| r.0 == slot)
        {
            if self.last.jump == Some(self.bounds.len()) {
                // Align::Min subtracts item_spacing; the fork leaves 24pt.
                ui.scroll_to_rect(
                    rect.translate(vec2(0., ui.spacing().item_spacing.y - INSET)),
                    Some(Align::Min),
                );
            }
            self.bounds.push(rect);
        }
    }

    pub(super) fn show(mut self, canvas: &mut Ui, scroll: &ScrollAreaOutput<()>, composer: Id) {
        if self.bounds.len() != self.rows.len() {
            return;
        }
        let viewport = scroll.inner_rect;
        let Some(current) = current(&self.bounds, viewport) else {
            return;
        };
        let end = scroll.content_size.y - viewport.height() - scroll.state.offset.y <= 1.;
        if self.last.current != current || self.last.at_end != end {
            self.last.since = self.last.pass;
        }
        self.last.current = current;
        self.last.at_end = end;
        self.last.jump = None;
        let targets = [
            current.checked_sub(1),
            (!end && current + 1 < self.rows.len()).then_some(current + 1),
        ];
        for (index, target) in targets.into_iter().enumerate() {
            let Some(target) = target else { continue };
            let id = self.last.owner.with((self.last.since, index));
            if clicked(canvas, self.buttons[index], id, composer, index == 0) {
                self.last.jump = Some(target);
                canvas.ctx().request_repaint();
            }
        }
        canvas.data_mut(|d| d.insert_temp(self.slot, self.last));
    }
}

// Ignore the 24pt left by navigation plus one point for rounding.
// Prefer a visible question to the answer fragment just above it.
fn current(bounds: &[Rect], view: Rect) -> Option<usize> {
    let first = bounds.partition_point(|r| r.bottom() <= view.top() + INSET + 1.);
    if bounds.get(first).is_some_and(|r| r.top() < view.bottom()) {
        Some(first)
    } else {
        first.checked_sub(1)
    }
}

fn only_press(input: &egui::InputState) -> bool {
    let mut seen = false;
    input.modifiers.is_none()
        && input.pointer.primary_down()
        && input.raw.events.iter().all(|e| match e {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed: true,
                modifiers,
                ..
            } if !seen && modifiers.is_none() => {
                seen = true;
                true
            }
            Event::PointerMoved(_) | Event::MouseMoved(_) => true,
            _ => false,
        })
}

fn clicked(ui: &Ui, rect: Rect, id: Id, composer: Id, previous: bool) -> bool {
    let label = if previous {
        tr("Previous turn", "이전 질문")
    } else {
        tr("Next turn", "다음 질문")
    };
    let response = ui
        .interact(rect, id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let hot = response.hovered() || response.has_focus();
    let p = ui.painter().with_clip_rect(rect);
    if hot {
        p.rect_filled(rect, 4., hover_fill());
    }
    let center = rect.center();
    let dy = if previous { 2. } else { -2. };
    p.add(egui::Shape::line(
        vec![
            center + vec2(-4., dy),
            center - vec2(0., dy),
            center + vec2(4., dy),
        ],
        Stroke::new(1.5_f32, if hot { ink() } else { muted() }),
    ));
    let pointer = response.clicked_by(PointerButton::Primary);
    if pointer || response.is_pointer_button_down_on() {
        ui.memory_mut(|m| {
            if m.had_focus_last_frame(composer) && m.focused().is_none() {
                m.request_focus(composer)
            }
        });
    }
    response.clicked()
        && copy_button::single_action(ui)
        && ui.input(|i| {
            i.modifiers.is_none()
                && i.raw.events.iter().all(|e| match e {
                    Event::Key { modifiers, .. } => modifiers.is_none(),
                    Event::PointerButton { pos, modifiers, .. } => {
                        modifiers.is_none() && rect.contains(*pos)
                    }
                    Event::Text(text) => !pointer && text == " " && i.key_pressed(Key::Space),
                    _ => true,
                })
        })
        && if pointer {
            response
                .interact_pointer_pos()
                .is_some_and(|p| rect.contains(p))
        } else {
            response.has_focus() && !response.gained_focus()
        }
}

#[cfg(test)]
mod tests;
