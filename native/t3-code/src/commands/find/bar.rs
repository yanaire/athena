//! One-row contents only. The caller owns the frame, visit, IME, keyboard
//! navigation and focus. Nothing here reads or consumes shortcut events.
use crate::{locale::tr, theme};
use egui::{Id, Rect, Response, Sense, Stroke, Ui, WidgetInfo, WidgetType, pos2, vec2};

pub(super) struct Bar {
    editor: Id,
    count: Rect,
    buttons: [Rect; 3],
}

pub(super) struct Controls {
    bar: Bar,
    total: usize,
    pub(super) previous: Response,
    pub(super) next: Response,
    pub(super) close: Response,
}

pub(super) fn field(ui: &mut Ui, editor: Id, query: &mut String) -> (Response, Bar) {
    let width = ui.available_width().min(280.);
    let (_, row) = ui.allocate_space(vec2(width, 36.));
    // Reserve all four trailing slots before editing, even for an empty
    // query. Keep TextEdit's 24 pt minimum when the canvas is very narrow.
    let size = if ui.ctx().content_rect().width() < 640. {
        28.
    } else {
        24.
    };
    let scale = ((width - 24.) / (72. + 3. * size)).clamp(0., 1.);
    let slot = |right: f32, w: f32| {
        Rect::from_center_size(
            pos2(row.right() - (right + w / 2.) * scale, row.center().y),
            vec2(w, size) * scale,
        )
    };
    let buttons = std::array::from_fn(|i| slot(4. + (2 - i) as f32 * (size + 2.), size));
    let count = slot(4. + 3. * (size + 2.), 40.);
    let mut input = row.shrink2(vec2(0., 3.));
    input.min.x += 16. * scale;
    input.max.x = count.left() - 6. * scale;
    let field = ui.place(
        input,
        egui::TextEdit::singleline(query)
            .id(editor)
            .frame(false)
            .margin(0)
            .font(theme::heading::font(ui.painter(), 14., false))
            .vertical_align(egui::Align::Center)
            .hint_text(tr("Find in thread", "스레드에서 찾기")),
    );
    (
        field,
        Bar {
            editor,
            count,
            buttons,
        },
    )
}

impl Bar {
    pub(super) fn controls(self, ui: &mut Ui, total: usize) -> Controls {
        let mut button = |i: usize, key: &str, label: &str| {
            let rect = self.buttons[i];
            ui.add_enabled(total > 0 || i == 2, |ui: &mut Ui| {
                let r = ui.interact(rect, self.editor.with(key), Sense::click());
                r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), label));
                let p = ui.painter_at(rect);
                let center = rect.center();
                let radius = rect.width() / 2.;
                if r.hovered() || r.is_pointer_button_down_on() {
                    p.circle_filled(center, radius, theme::hover_fill());
                }
                if r.has_focus() {
                    p.circle_stroke(
                        center,
                        (radius - 1.).max(0.),
                        Stroke::new(1.25_f32, theme::accent()),
                    );
                }
                let pen = Stroke::new(1.5_f32, theme::ink());
                let d = radius / 3.;
                if i == 2 {
                    for dy in [d, -d] {
                        let delta = vec2(d, dy);
                        p.line_segment([center - delta, center + delta], pen);
                    }
                } else {
                    let dy = if i == 0 { d / 2. } else { -d / 2. };
                    p.add(egui::Shape::line(
                        vec![
                            center + vec2(-d, dy),
                            center - vec2(0., dy),
                            center + vec2(d, dy),
                        ],
                        pen,
                    ));
                }
                r.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(label)
                    .on_disabled_hover_text(label)
            })
        };
        Controls {
            previous: button(0, "previous", tr("Previous match", "이전 일치 항목")),
            next: button(1, "next", tr("Next match", "다음 일치 항목")),
            close: button(2, "close", tr("Close find", "찾기 닫기")),
            bar: self,
            total,
        }
    }
}

impl Controls {
    // Paint the updated index in this same pass, after navigation is resolved.
    pub(super) fn count(&self, ui: &mut Ui, has_query: bool, index: usize) {
        let rect = self.bar.count;
        let r = ui.interact(rect, self.bar.editor.with("count"), Sense::hover());
        if !has_query {
            return;
        }
        let (text, color) = if self.total == 0 {
            ("0/0".to_owned(), theme::error_color())
        } else {
            (
                format!("{}/{}", index.min(self.total - 1) + 1, self.total),
                theme::muted(),
            )
        };
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Label, r.enabled(), &text));
        let p = ui.painter_at(rect);
        let layout = |text: &str, size| {
            p.layout_no_wrap(text.into(), theme::heading::font(&p, size, false), color)
        };
        let mut line = layout(&text, 12.);
        if line.size().x > rect.width() {
            line = layout(&text, (11.8 * rect.width() / line.size().x).max(9.));
            if line.size().x > rect.width() {
                line = layout("…", 12.);
            }
            r.on_hover_text(text);
        }
        p.galley(rect.center() - line.size() / 2., line, color);
    }
}
