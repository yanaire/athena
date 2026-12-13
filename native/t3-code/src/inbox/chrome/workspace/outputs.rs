//! The fork places Outputs between the breadcrumb and the panel toggles.
//! The only enabled destination in Rust is the opt-in, in-memory sample.
use super::*;
use egui::{Id, Pos2};

pub(super) fn caption() -> &'static str {
    tr("Outputs", "결과물")
}

fn selected(panel: Panel) -> bool {
    #[cfg(feature = "athena-preview")]
    {
        panel == Panel::AthenaPreview
    }
    #[cfg(not(feature = "athena-preview"))]
    {
        let _ = panel;
        false
    }
}

pub(super) struct Slot {
    pub width: f32,
    pub trailing: f32,
    pub tools: f32,
}

impl Slot {
    pub fn measure(ui: &Ui, panel: Panel) -> Self {
        // ResearchButton's label becomes visible at lg (64rem).
        let width = if ui.ctx().content_rect().width() >= 1024. && ui.available_width() >= 256. {
            let text =
                ui.painter()
                    .layout_no_wrap(caption().into(), FontId::proportional(14.5), ink());
            34. + text.size().x.ceil().max(if is_ko() { 40. } else { 54. })
        } else {
            ICON
        };
        // In the open view the details icon stays with the conversation;
        // the terminal and right-panel controls stay at the window edge.
        // Read the actual resized native panel rather than assuming 408pt.
        if selected(panel)
            && ui.ctx().content_rect().width() > 980.
            && let Some(state) =
                egui::containers::panel::PanelState::load(ui.ctx(), Id::new("athena-outputs"))
        {
            let tools = state.size().x + ICON;
            let trailing = width + 19. + tools;
            if tools >= TOOLS && trailing + 56. <= ui.available_width() {
                return Self {
                    width,
                    trailing,
                    tools,
                };
            }
        }
        Self {
            width,
            trailing: width + 11. + TOOLS,
            tools: TOOLS,
        }
    }
}

fn tip(enabled: bool, active: bool) -> &'static str {
    if !cfg!(feature = "athena-preview") {
        tr(
            "Outputs · Research engine disconnected",
            "결과물 · 연구 엔진 연결 안 됨",
        )
    } else if !enabled {
        tr(
            "Outputs · Sample preview unavailable for this thread",
            "결과물 · 이 대화에서는 예시 미리보기를 사용할 수 없습니다",
        )
    } else if active {
        tr(
            "Outputs · Close sample preview",
            "결과물 · 예시 미리보기 닫기",
        )
    } else {
        tr(
            "Outputs · Open sample preview (research engine disconnected)",
            "결과물 · 예시 미리보기 열기 (연구 엔진 연결 안 됨)",
        )
    }
}

pub(super) fn tab_fill() -> Color32 {
    hover_fill().lerp_to_gamma(side(), 0.35)
}

// The preview is intentionally not a second, editable workspace. No
// import tab or research action is exposed while its engine is disconnected.
#[cfg(feature = "athena-preview")]
pub(super) fn panel_badge(ui: &Ui, scope: Id, slot: &Slot) -> bool {
    if slot.tools <= TOOLS {
        return false;
    }
    let x = ui.max_rect().right() - slot.tools + ICON + WORKSPACE_MARGIN.right as f32;
    let center = ui.max_rect().center().y;
    let row = Rect::from_center_size(egui::pos2(x, center), vec2(1., 52.));
    let pen = Stroke::new(1_f32, crate::theme::border());
    ui.painter().vline(x, row.y_range(), pen);
    let label = tr("Athena · Preview", "아테나 · 미리보기");
    let p = ui.painter();
    let title = p.layout_job(labels::Face::Small(false).job(p, label, ink()));
    let rect = Rect::from_min_size(
        egui::pos2(x + 9., center - 12.),
        vec2(title.size().x.ceil() + 32., 24.),
    );
    p.rect_filled(rect, 6, tab_fill());
    flask(p, rect.left_center() + vec2(14., 0.), ink(), 0.75);
    p.galley(
        rect.left_center() + vec2(24., -title.size().y / 2.),
        title,
        ink(),
    );
    let hit = Rect::from_center_size(
        egui::pos2(
            ui.max_rect().right() - 2. * (ICON + GAP) - ICON / 2.,
            center,
        ),
        vec2(ICON, ICON),
    );
    let r = ui.interact(hit, scope.with("expand-outputs"), Sense::click());
    let label = tr("Expand panel", "패널 확대");
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(hit, 6, hover_fill());
    }
    let pen = Stroke::new(1.2_f32, ink().gamma_multiply(0.8));
    for d in [-1., 1.] {
        let point = hit.center() + vec2(d * 5.5, -d * 5.5);
        ui.painter()
            .line_segment([point, point - vec2(d * 4., 0.)], pen);
        ui.painter()
            .line_segment([point, point + vec2(0., d * 4.)], pen);
        ui.painter()
            .line_segment([point, point - vec2(d * 4., -d * 4.)], pen);
    }
    let r = r.on_hover_text(label);
    r.clicked() && row_release_is_valid(&r)
}

fn flask(p: &egui::Painter, at: Pos2, color: Color32, scale: f32) {
    let stroke = Stroke::new(1.2_f32 * scale, color);
    let pt = |x, y| at + vec2(x, y) * scale;
    p.line_segment([pt(-2.6, -6.4), pt(2.6, -6.4)], stroke);
    p.add(egui::Shape::line(
        vec![
            pt(-1.5, -6.4),
            pt(-1.5, -2.),
            pt(-5., 4.8),
            pt(-4.9, 5.9),
            pt(-4., 6.4),
            pt(4., 6.4),
            pt(4.9, 5.9),
            pt(5., 4.8),
            pt(1.5, -2.),
            pt(1.5, -6.4),
        ],
        stroke,
    ));
    p.line_segment([pt(-3.4, 1.8), pt(3.4, 1.8)], stroke);
}

impl Workspace<'_> {
    pub(super) fn outputs_button(&self, ui: &mut Ui, scope: Id, width: f32) -> Response {
        // The host derives this opaque key from sample_visit(). Changing
        // account, checkout, thread or visit invalidates a held press.
        #[cfg(feature = "athena-preview")]
        let visit = self.outputs;
        #[cfg(not(feature = "athena-preview"))]
        let visit: Option<Id> = None;
        let active = selected(self.panel);
        let key = scope.with(("outputs", visit, std::mem::discriminant(&self.panel)));
        let r = ui.add_enabled(visit.is_some(), |ui: &mut Ui| {
            let (_, rect) = ui.allocate_space(vec2(width, ICON));
            ui.interact(rect, key, Sense::click())
        });
        let tip = tip(r.enabled(), active);
        r.widget_info(|| WidgetInfo::selected(WidgetType::Button, r.enabled(), active, tip));
        let p = ui.painter();
        if active || r.hovered() {
            p.rect_filled(r.rect, 6, if r.hovered() { hover_fill() } else { side() });
        }
        if r.has_focus() {
            p.rect_stroke(
                r.rect,
                6,
                Stroke::new(1_f32, accent()),
                egui::StrokeKind::Inside,
            );
            if !r.hovered() {
                r.show_tooltip_text(tip);
            }
        }
        let foreground = if active {
            ink().lerp_to_gamma(text_color(), 0.38)
        } else {
            ink()
        };
        flask(
            p,
            r.rect.left_center() + vec2(14., 0.),
            if active { foreground } else { muted() },
            1.,
        );
        if width > ICON {
            labels::line(
                p,
                Rect::from_min_max(r.rect.min + vec2(26., 1.), r.rect.max + vec2(-3., 1.)),
                caption(),
                labels::Face::Title(true),
                if r.enabled() { foreground } else { muted() },
                false,
            );
        }
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip)
            .on_disabled_hover_text(tip)
    }
}

pub(super) fn request(r: &Response) -> Option<Panel> {
    if !r.enabled() || !r.clicked() || !row_release_is_valid(r) {
        return None;
    }
    #[cfg(feature = "athena-preview")]
    {
        let valid = r.ctx.input(|i| {
            i.focused
                && !i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::WindowFocused(false)
                            | egui::Event::Key {
                                key: egui::Key::Enter | egui::Key::Space,
                                pressed: true,
                                repeat: true,
                                ..
                            }
                    )
                })
        });
        valid.then_some(Panel::AthenaPreview)
    }
    #[cfg(not(feature = "athena-preview"))]
    None
}
