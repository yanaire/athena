use egui::{
    Align2, Color32, FontId, Painter, Pos2, Response, Shape, Stroke, StrokeKind, Ui,
    text::{Galley, LayoutJob},
    vec2,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub fg: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

impl Colors {
    pub fn new(ui: &Ui) -> Self {
        let v = ui.visuals();
        Self {
            fg: v.text_color(),
            muted: v.weak_text_color(),
            accent: v.hyperlink_color,
            warning: v.warn_fg_color,
            danger: v.error_fg_color,
        }
    }
}

pub(crate) fn highlight(ui: &Ui, response: &Response, selected: bool, colors: Colors) {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if !ui.is_rect_visible(response.rect) {
        return;
    }
    let r = response.rect.shrink(1.);
    if selected || response.is_pointer_button_down_on() || response.hovered() {
        let fill = if selected {
            ui.visuals().selection.bg_fill
        } else {
            ui.visuals().widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(r, 20, fill);
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(r, 20, Stroke::new(2_f32, colors.accent), StrokeKind::Inside);
    }
}

pub(crate) fn text(p: &Painter, at: Pos2, label: &str, size: f32, color: Color32) {
    p.text(
        at,
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(size),
        color,
    );
}

pub(crate) fn wrap(
    p: &Painter,
    label: &str,
    size: f32,
    width: f32,
    color: Color32,
    lines: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(label.into(), FontId::proportional(size), color);
    job.wrap.max_width = width.max(1.);
    job.wrap.max_rows = lines;
    job.wrap.break_anywhere = lines == 1;
    p.layout_job(job)
}

pub(crate) fn centered(
    p: &Painter,
    label: &str,
    size: f32,
    width: f32,
    color: Color32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple(label.into(), FontId::proportional(size), color, width);
    job.halign = egui::Align::Center;
    p.layout_job(job)
}

// Same point grid and pen weight as the desktop theme, without a dependency on its runtime.
pub(crate) enum Glyph {
    Search,
    Filter,
    Plus,
    Folder,
    Pin,
    Right,
    Down,
}

impl Glyph {
    pub fn draw(self, p: &Painter, c: Pos2, color: Color32) {
        let stroke = Stroke::new(1.45_f32, color);
        let path = |points: &[(f32, f32)]| {
            p.add(Shape::line(
                points.iter().map(|&(x, y)| c + vec2(x, y)).collect(),
                stroke,
            ));
        };
        match self {
            Self::Search => {
                p.circle_stroke(c - vec2(2., 2.), 6.5, stroke);
                path(&[(3., 3.), (8., 8.)]);
            }
            Self::Filter => {
                path(&[(-8., -5.), (8., -5.)]);
                path(&[(-5., 0.), (5., 0.)]);
                path(&[(-2., 5.), (2., 5.)]);
            }
            Self::Plus => {
                path(&[(-7., 0.), (7., 0.)]);
                path(&[(0., -7.), (0., 7.)]);
            }
            Self::Folder => {
                path(&[
                    (-8., -5.),
                    (-7., -6.),
                    (-2., -6.),
                    (0., -4.),
                    (7., -4.),
                    (8., -3.),
                    (8., 5.),
                    (7., 6.),
                    (-7., 6.),
                    (-8., 5.),
                    (-8., -5.),
                ]);
            }
            Self::Pin => {
                path(&[(-4., -6.), (4., -6.)]);
                path(&[
                    (-3., -6.),
                    (-3., 0.),
                    (-5., 3.),
                    (5., 3.),
                    (3., 0.),
                    (3., -6.),
                ]);
                path(&[(0., 3.), (0., 7.)]);
            }
            Self::Down => path(&[(-4., -2.), (0., 2.), (4., -2.)]),
            Self::Right => path(&[(-2., -4.), (2., 0.), (-2., 4.)]),
        }
    }
}
