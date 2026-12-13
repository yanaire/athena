//! Settings chrome only. A section is the index understood by App::open_settings,
//! not its position in the sidebar or a translated label.
use super::Align2;
use crate::{
    locale::tr,
    theme::{self, Icon, heading::font},
};
use egui::{
    Context, Frame, Id, Modal, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo,
    WidgetType, vec2,
};

mod filter;
pub(super) use filter::clear as clear_search;

const LABELS: [(&str, &str); 13] = [
    ("General", "일반"),
    ("Project", "프로젝트"),
    ("Providers", "제공자"),
    ("Keyboard shortcuts", "단축키"),
    ("Appearance", "모양"),
    ("Diagnostics", "진단"),
    ("Usage", "사용량"),
    ("Scheduled tasks", "예약 작업"),
    ("Workflows", "워크플로"),
    ("Tools", "도구"),
    ("Connections", "연결"),
    ("Devices", "기기"),
    ("Voice", "음성"),
];

fn label(index: usize) -> &'static str {
    let (en, ko) = LABELS.get(index).copied().unwrap_or(LABELS[5]);
    tr(en, ko)
}

const RAIL: f32 = 240.;
const HEADER: f32 = 48.;

fn desktop_size(view: Vec2, tab: usize) -> Option<Vec2> {
    // AppRouteModal's desktop insets and 80rem x 60rem maximum, minus the border.
    let inset = if view.x >= 1024. { 40. } else { 24. };
    let inner = (view - Vec2::splat(2. * inset)).min(vec2(1280., 960.)) - Vec2::splat(2.);
    // Never squeeze the existing wide editors/grids just to show the rail.
    let min_page = match tab {
        0 | 3 | 4 | 7 => 640.,
        8 => 954.,
        _ => 820.,
    };
    (inner.x >= RAIL + 48. + min_page && inner.y >= 350.).then_some(inner)
}

pub(super) fn show(
    ctx: &Context,
    active: usize,
    open: &mut bool,
    page: impl FnOnce(&mut Ui, f32, Option<usize>),
) {
    let size = ctx.content_rect().size();
    let desktop = desktop_size(size, active);
    // Match the route modal: the dimmed workspace stays visible, not interactive.
    // Keep the preferences area and page ids as the layout changes.
    let id = Id::new("preferences");
    let area = if let Some(inner) = desktop {
        let outer = Rect::from_center_size(ctx.content_rect().center(), inner + Vec2::splat(2.));
        egui::Area::new(id)
            .kind(egui::UiKind::Modal)
            .sense(Sense::hover())
            .order(egui::Order::Foreground)
            .fixed_pos(outer.min)
            .default_size(outer.size())
            .constrain(false)
            .movable(false)
    } else {
        clear_search(ctx);
        Modal::default_area(id)
    };
    let tint = if ctx.style().visuals.dark_mode {
        0.64
    } else {
        0.60
    };
    let frame = Frame::window(&ctx.style())
        .inner_margin(if desktop.is_some() { 0 } else { 10 })
        .corner_radius(16)
        .fill(theme::canvas());
    let mut close_clicked = false;
    let modal = Modal::new(id)
        .area(area)
        .frame(frame)
        .backdrop_color(theme::canvas().gamma_multiply(tint))
        .show(ctx, |ui| {
            let (rect, height, next) = if let Some(inner) = desktop {
                ui.set_width(inner.x);
                ui.set_height(inner.y);
                let mut rect = Rect::from_min_size(ui.next_widget_position(), inner);
                // A previous, smaller window can clip the last row for a single frame.
                // This top-level window has exact new bounds; never draw outside them.
                ui.set_clip_rect(rect.intersect(ctx.content_rect()));
                let mut rail = rect;
                rail.max.x = rail.left() + RAIL;
                let next = sidebar(ui, rail, active);
                rect.min.x = rail.right();
                close_clicked = header(ui, rect, next.unwrap_or(active));
                rect.min.y += HEADER;
                rect = rect.shrink2(vec2(24., 16.));
                (rect, rect.height(), next)
            } else {
                // Wrapped sections retain a keyboard-accessible close control.
                let top = ui.next_widget_position().y;
                ui.set_width((size.x - 82.).clamp(340., if active == 8 { 954. } else { 820. }));
                let (_, bar) = ui.allocate_space(vec2(ui.available_width(), HEADER));
                close_clicked = header(ui, bar, active);
                let mut next = None;
                ui.horizontal_wrapped(|ui| {
                    for i in 0..LABELS.len() {
                        if clicked(&ui.selectable_label(active == i, label(i))) {
                            next = Some(i);
                        }
                    }
                });
                ui.separator();
                // Account for every wrapped line at high zoom instead of assuming two.
                let mut body = ui.available_rect_before_wrap();
                let height = (size.y - 64. - (body.top() - top)).clamp(96., 690.);
                body.max.y = body.top() + height;
                (body, height, next)
            };
            if next.is_some() {
                clear_search(ctx);
            }
            // Anchor editor/undo state to a page, independent of the responsive chrome.
            ui.scope_builder(
                UiBuilder::new()
                    .id(("preferences-page", next.unwrap_or(active)))
                    .max_rect(rect),
                |ui| page(ui, height, next),
            );
        });
    if !modal.is_top_modal || modal.any_popup_open || egui::Popup::is_any_open(ctx) {
        return;
    }
    // A drag from inside the panel, an IME cancellation, and repeated Esc from
    // a nested menu are not requests to dismiss the parent.
    let outside = modal
        .backdrop_response
        .clicked_by(egui::PointerButton::Primary)
        && modal
            .backdrop_response
            .interact_pointer_pos()
            .is_some_and(|pos| !modal.response.rect.contains(pos));
    let escape = ctx.input_mut(|i| {
        i.focused
            && !i.events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
            && i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Escape,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
            && i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
    });
    *open &= !(close_clicked || outside || escape);
}

fn clicked(r: &egui::Response) -> bool {
    r.clicked()
        && r.interact_pointer_pos()
            .is_none_or(|pos| r.interact_rect.contains(pos))
}

fn header(ui: &mut Ui, area: Rect, active: usize) -> bool {
    let mut bar = area;
    bar.max.y = bar.top() + HEADER;
    let p = ui.painter();
    p.hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1_f32, theme::border()),
    );
    let path = p.text(
        bar.left_center() + vec2(20., 0.),
        Align2::LEFT_CENTER,
        tr("Settings   /", "설정   /"),
        font(p, 14., false),
        theme::muted(),
    );
    p.text(
        path.right_center() + vec2(12., 0.),
        Align2::LEFT_CENTER,
        label(active),
        font(p, 14., true),
        theme::ink(),
    );
    let close = Rect::from_center_size(bar.right_center() - vec2(24., 0.), Vec2::splat(32.));
    let name = tr("Close (Esc)", "닫기 (Esc)");
    let response = ui
        .interact(close, ui.id().with("settings-close"), Sense::click())
        .on_hover_text(name);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
    if response.hovered() || response.has_focus() {
        p.rect_filled(close, 6, theme::hover_fill());
    }
    theme::icon(ui, close.center(), Icon::Close, theme::ink());
    clicked(&response)
}

fn sidebar(ui: &mut Ui, area: Rect, active: usize) -> Option<usize> {
    let p = ui.painter();
    let corners = egui::CornerRadius {
        nw: 15,
        sw: 15,
        ..Default::default()
    };
    p.rect_filled(area, corners, theme::side());
    p.vline(
        area.right() - 0.5,
        area.y_range(),
        Stroke::new(1_f32, theme::border()),
    );
    let mut ui = ui.new_child(
        UiBuilder::new()
            .id_salt("settings-nav")
            .max_rect(area.shrink(8.)),
    );
    ui.shrink_clip_rect(area);
    ui.spacing_mut().item_spacing.y = 4.;
    let filter = filter::show(&mut ui, active);
    ui.add_space(4.);
    let mut next = None;
    let mut categories = egui::ScrollArea::vertical()
        .id_salt("categories")
        .auto_shrink([false, false]);
    if filter.changed {
        categories = categories.vertical_scroll_offset(0.);
    }
    categories.show(&mut ui, |ui| {
        let mut found = false;
        for (group, tabs) in [
            ("", &[0, 4, 3, 12][..]),
            (tr("Agents", "에이전트"), &[2, 9, 11, 7, 8]),
            (tr("Code", "코드"), &[1]),
            ("", &[10, 6, 5]),
        ] {
            if !tabs.iter().any(|&tab| filter.matches(tab)) {
                continue;
            }
            if found {
                ui.add_space(if area.height() < 600. { 4. } else { 12. });
            }
            found = true;
            if !group.is_empty() {
                let (_, row) = ui.allocate_space(vec2(ui.available_width(), 16.));
                let p = ui.painter();
                p.text(
                    row.left_center() + vec2(8., 0.),
                    Align2::LEFT_CENTER,
                    group,
                    font(p, 12., true),
                    theme::muted(),
                );
            }
            for &tab in tabs.iter().filter(|&&tab| filter.matches(tab)) {
                let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
                let r = ui.interact(row, ui.id().with(("tab", tab)), Sense::click());
                let selected = tab == active;
                let text = label(tab);
                r.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        text,
                    )
                });
                if r.gained_focus() {
                    r.scroll_to_me(None);
                }
                if !filter.blocked && clicked(&r) {
                    next = Some(tab);
                }
                let p = ui.painter();
                if selected || r.hovered() {
                    p.rect_filled(
                        row,
                        6,
                        if selected {
                            theme::surface()
                        } else {
                            theme::hover_fill()
                        },
                    );
                }
                if r.has_focus() {
                    p.rect_stroke(
                        row,
                        6,
                        Stroke::new(1_f32, theme::accent()),
                        StrokeKind::Inside,
                    );
                }
                let color = if selected || r.hovered() {
                    theme::ink()
                } else {
                    theme::muted()
                };
                glyph(ui, row.left_center() + vec2(18., 0.), tab, color);
                p.text(
                    row.left_center() + vec2(34., 0.),
                    Align2::LEFT_CENTER,
                    text,
                    font(p, 14., true),
                    color,
                );
            }
        }
        if !found {
            theme::caption(ui, tr("No matching sections", "일치하는 항목이 없습니다"));
        }
    });
    next
}

fn glyph(ui: &Ui, at: egui::Pos2, tab: usize, color: egui::Color32) {
    let p = ui.painter();
    let pen = Stroke::new(1.35_f32, color);
    match tab {
        3 => {
            p.rect_stroke(
                Rect::from_center_size(at, vec2(16., 12.)),
                2,
                pen,
                StrokeKind::Middle,
            );
            for x in [-4., 0., 4.] {
                p.circle_filled(at + vec2(x, -2.), 1., color);
            }
            p.line_segment([at + vec2(-3., 2.), at + vec2(3., 2.)], pen);
        }
        4 => {
            p.circle_stroke(at, 7., pen);
            for (x, y) in [(-3., 0.), (0., -3.), (3., 0.)] {
                p.circle_filled(at + vec2(x, y), 1.1, color);
            }
            p.circle_stroke(at + vec2(0., 4.5), 1.8, pen);
        }
        6 => {
            for (x, h) in [(-5., 4.), (0., 13.), (5., 9.)] {
                p.line_segment([at + vec2(x, 6. - h), at + vec2(x, 6.)], pen);
            }
        }
        _ => theme::icon(
            ui,
            at,
            match tab {
                0 => Icon::Settings,
                1 => Icon::Folder,
                2 => Icon::Chat,
                5 => Icon::Issue,
                7 => Icon::Clock,
                8 => Icon::Branch,
                9 => Icon::Terminal,
                10 => Icon::Globe,
                11 => Icon::Device,
                _ => Icon::Mic,
            },
            color,
        ),
    }
}

#[cfg(test)]
mod tests;
