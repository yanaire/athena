//! Project categories from Athena's research panel. Only built-in examples
//! can reach this strip. There is no import, download or engine control.
use super::{Kind, Tab};
use crate::theme::{heading::font, ink, muted, side};
use egui::{Atom, Button, Color32, Id, Pos2, RichText, Stroke, TextWrapMode, Ui, vec2};

impl Tab {
    pub(super) fn for_kind(kind: Kind) -> Self {
        match kind {
            Kind::Report => Self::Library,
            Kind::Model => Self::Cad,
            Kind::Data => Self::Results,
        }
    }

    // The sample has exactly one model and one series. No intermediate
    // gallery is needed for these tabs. A report still opens from a list.
    pub(super) fn viewer(self) -> Option<Kind> {
        match self {
            Self::Cad => Some(Kind::Model),
            Self::Results => Some(Kind::Data),
            Self::Conversation | Self::Library => None,
        }
    }

    fn glyph(self, ui: &Ui, center: Pos2, color: Color32) {
        let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
            ui.painter().line_segment(
                [center + vec2(x1, y1), center + vec2(x2, y2)],
                Stroke::new(1.25_f32, color),
            );
        };
        match self {
            Self::Conversation => documents(ui, center, 16., color),
            Self::Library => {
                for x in [-5., -2., 1.] {
                    line(x, -5., x, 5.);
                }
                line(3., -5., 6., 5.);
            }
            Self::Cad => {
                for x in [-6., 6.] {
                    line(0., -7., x, -3.5);
                    line(x, -3.5, x, 3.5);
                    line(x, -3.5, 0., 0.);
                    line(x, 3.5, 0., 7.);
                }
                line(0., 0., 0., 7.);
            }
            Self::Results => {
                line(-6., 1., -2., -3.);
                line(-2., -3., 1., -1.);
                line(1., -1., 6., -6.);
                for (x, y) in [(-5., 3.), (-2., 0.), (1., 2.), (5., -2.)] {
                    line(x, y, x, 6.);
                }
            }
        }
    }
}

// A folded sheet and the corner of the page behind it, at both icon sizes.
pub(super) fn documents(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    let point = |x: f32, y: f32| center + vec2(x, y) * (size / 24.);
    let draw = |path| {
        ui.painter()
            .add(egui::Shape::line(path, Stroke::new(size / 13., color)));
    };
    draw(vec![
        point(-6., -5.),
        point(-8., -5.),
        point(-9., -4.),
        point(-9., 9.),
        point(-8., 10.),
        point(2., 10.),
        point(3., 9.),
    ]);
    draw(vec![
        point(3., -10.),
        point(-2., -10.),
        point(-3., -9.),
        point(-3., 4.),
        point(-2., 5.),
        point(8., 5.),
        point(9., 4.),
        point(9., -4.),
        point(3., -10.),
        point(3., -4.),
        point(9., -4.),
    ]);
}

pub(super) fn strip(ui: &mut Ui, active: Tab) -> Option<Tab> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        // Keep the narrow two-row layout of Athena's four-tab strip,
        // without showing a non-functional import or engine button.
        if ui.available_width() >= 380. {
            ui.set_max_width(ui.available_width() - 36.);
        }
        ui.set_row_height(28.);
        ui.spacing_mut().item_spacing = vec2(2., 2.);
        ui.spacing_mut().icon_spacing = 2.;
        if !ui.visuals().dark_mode {
            ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
        }
        ui.spacing_mut().button_padding = vec2(8., 4.);
        ui.spacing_mut().interact_size.y = 28.;
        for tab in [Tab::Conversation, Tab::Library, Tab::Cad, Tab::Results] {
            let selected = tab == active;
            let tint = if selected { ink() } else { muted() };
            let glyph = Id::new(("preview-tab", tab));
            let label = RichText::new(tab.label())
                .font(font(ui.painter(), 14., true))
                .line_height(Some(20.))
                .color(tint);
            let button = Button::selectable(selected, (Atom::custom(glyph, vec2(16., 16.)), label))
                .wrap_mode(TextWrapMode::Extend)
                .corner_radius(6);
            let button = if selected {
                button.fill(side())
            } else {
                button
            };
            let layout = button.atom_ui(ui);
            layout.response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    selected,
                    tab.label(),
                )
            });
            if let Some(rect) = layout.rect(glyph) {
                // Compact buttons have 6 pt leading, a 4 pt gap and 8 pt trailing.
                tab.glyph(ui, rect.center() - vec2(2., 0.), tint);
            }
            if layout.response.clicked() {
                chosen = Some(tab);
            }
        }
    });
    chosen
}
