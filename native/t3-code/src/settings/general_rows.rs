//! Presentation for the General page. No settings are stored here: the caller
//! owns each value, policy check, warning and server update.
use crate::{
    locale::{self, Language, tr},
    theme::{accent, border, canvas, heading::font, ink, muted, surface},
};
use egui::{
    Align, Button, Frame, Label, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, WidgetType, vec2,
};

pub(super) struct Rows<'a> {
    ui: &'a mut Ui,
    first: bool,
}

pub(super) fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Rows<'_>)) {
    // max-w-4xl including the two 24-point page gutters.
    let area = ui.available_rect_before_wrap();
    let gutter = ((area.width() - 848.) * 0.5).max(0.);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(area.shrink2(vec2(gutter, 0.))),
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add_space(16.);
                    ui.label(RichText::new(title).font(font(ui.painter(), 16., true)));
                },
            );
            ui.add_space(10.);
            Frame::new()
                .corner_radius(12)
                .fill(surface().gamma_multiply(0.4))
                .stroke(Stroke::new(1_f32, border().gamma_multiply(0.6)))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    content(&mut Rows { ui, first: true });
                });
            ui.add_space(25.);
        },
    );
}

// A release may still belong to last frame's widget after scrolling or
// resizing. Keyboard and accessibility clicks don't have a pointer target.
pub(super) fn pressed(r: &Response) -> bool {
    if r.gained_focus() {
        r.scroll_to_me(None);
    }
    r.enabled()
        && r.clicked()
        && r.interact_rect.is_positive()
        && (!r.clicked_by(egui::PointerButton::Primary)
            || r.interact_pointer_pos()
                .is_some_and(|p| r.interact_rect.contains(p)))
}

fn labels(ui: &mut Ui, title: &str, note: &str) {
    ui.spacing_mut().item_spacing.y = 4.;
    let text = |ui: &mut Ui, label: &str, size, bold, color| {
        let style = RichText::new(label)
            .font(font(ui.painter(), size, bold))
            .line_height(Some(if bold { 20. } else { 18. }))
            .color(color);
        ui.add(Label::new(style).selectable(false).wrap());
    };
    text(ui, title, 14., true, ink());
    if !note.is_empty() {
        text(ui, note, 12., false, muted());
    }
}

impl Rows<'_> {
    pub(super) fn block<R>(&mut self, content: impl FnOnce(&mut Ui) -> R) -> R {
        let ui = &mut self.ui;
        if !self.first {
            let (_, line) = ui.allocate_space(vec2(ui.available_width(), 1.));
            ui.painter().hline(
                line.x_range(),
                line.center().y,
                Stroke::new(1_f32, border().gamma_multiply(0.5)),
            );
        }
        self.first = false;
        Frame::new()
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 7.;
                content(ui)
            })
            .inner
    }

    pub(super) fn toggle(
        &mut self,
        key: &str,
        title: &str,
        note: &str,
        value: &mut bool,
        lock: Option<String>,
    ) -> bool {
        self.block(|ui| {
            let changed = ui
                .add_enabled_ui(lock.is_none(), |ui| {
                    let area = ui.available_rect_before_wrap();
                    let text = ui
                        .scope(|ui| {
                            ui.set_width((area.width() - 62.).max(1.));
                            ui.set_min_height(30.);
                            labels(ui, title, note);
                        })
                        .response
                        .rect;
                    let rect =
                        Rect::from_min_max(area.min, egui::pos2(area.right(), text.bottom()));
                    let mut r = ui.interact(rect, ui.id().with(key), Sense::click());
                    if pressed(&r) {
                        *value = !*value;
                        r.mark_changed();
                    }
                    r.widget_info(|| {
                        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *value, title)
                    });
                    let p = ui.painter();
                    let track =
                        Rect::from_center_size(rect.right_center() - vec2(15., 0.), vec2(30., 18.));
                    p.rect_filled(track, 9, if *value { ink() } else { border() });
                    let thumb = track.center() + vec2(if *value { 6. } else { -6. }, 0.);
                    p.circle_filled(
                        thumb,
                        7.,
                        if !*value && ui.visuals().dark_mode {
                            muted()
                        } else {
                            canvas()
                        },
                    );
                    if r.has_focus() || r.hovered() {
                        p.rect_stroke(
                            track.expand(2.),
                            11,
                            Stroke::new(1_f32, accent()),
                            StrokeKind::Outside,
                        );
                    }
                    r.on_hover_cursor(egui::CursorIcon::PointingHand).changed()
                })
                .inner;
            super::lock_note(ui, lock);
            changed
        })
    }

    pub(super) fn language(&mut self, language: &mut Language) {
        self.block(|ui| {
            if ui.available_width() < 512. {
                // Reuse the compact native chooser; do not activate a new
                // locale halfway through a frame, even after reflow.
                let mut next = *language;
                let r = ui
                    .push_id("compact-language", |ui| locale::control(ui, &mut next))
                    .response;
                if r.interact_rect.is_positive()
                    && ui.input(|i| {
                        !i.pointer.primary_released()
                            || i.pointer
                                .interact_pos()
                                .is_some_and(|p| r.interact_rect.contains(p))
                    })
                {
                    *language = next;
                }
            } else {
                let old = *language;
                choices(
                    ui,
                    tr("Language", "언어"),
                    tr(
                        "Interface language on this device.",
                        "이 기기의 화면에 표시할 언어입니다.",
                    ),
                    language,
                    &[
                        (Language::English, "English", true),
                        (Language::Korean, "한국어", true),
                    ],
                );
                if old != *language {
                    ui.ctx().request_repaint();
                }
            }
        });
    }
}

// Measure only text. Never probe controls twice: one pointer release must
// produce at most one selection and one corresponding settings update.
pub(super) fn choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    title: &str,
    note: &str,
    value: &mut T,
    options: &[(T, &str, bool)],
) {
    let face = font(ui.painter(), 13., false);
    let width = options
        .iter()
        .map(|(_, label, _)| {
            let text = ui
                .painter()
                .layout_no_wrap((*label).to_owned(), face.clone(), ink());
            (text.size().x.ceil() + 17.).max(ui.spacing().interact_size.x) + 6.
        })
        .sum::<f32>()
        - 6.;
    let controls = |ui: &mut Ui| {
        ui.spacing_mut().button_padding.x = 8.;
        ui.spacing_mut().item_spacing.x = 6.;
        ui.horizontal_wrapped(|ui| {
            for &(key, label, enabled) in options {
                let text = RichText::new(label).font(face.clone());
                let mut r = ui.add_enabled(enabled, Button::selectable(*value == key, text));
                if pressed(&r) && *value != key {
                    *value = key;
                    r.mark_changed();
                }
            }
        });
    };
    let available = ui.available_width();
    let left = available - 32. - width;
    if available >= 512. && left >= 112. {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 32.;
            ui.vertical(|ui| {
                ui.set_width(left);
                labels(ui, title, note);
            });
            ui.vertical(controls);
        });
    } else {
        ui.scope(|ui| labels(ui, title, note));
        ui.add_space(5.);
        ui.scope(controls);
    }
}

#[cfg(test)]
mod tests;
