//! Mobile egui views shared by native hosts. No window, transport or file access.
#![forbid(unsafe_code)]

pub mod conversation;
pub mod host;
mod paint;
mod row;

use egui::{Rect, ScrollArea, Sense, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};
use paint::{Colors, Glyph, highlight, text};
use std::collections::HashMap;
use t3_mobile_state::{
    MobileState, Scene, ThreadKey,
    home::{Filter, Group, Layout},
};

/// Only resolved display labels, never a connection address, account, path or internal ID.
#[derive(Clone, Copy, Debug, Default)]
pub struct Labels<'a> {
    pub environment: &'a str,
    pub time: &'a str,
    pub provider: &'a str,
}

/// Opt in only to actions actually available to this host and current viewer.
#[derive(Clone, Copy, Debug, Default)]
pub struct Commands {
    pub environments: bool,
    pub search: bool,
    pub filter: bool,
    pub new_thread: bool,
    pub add_environment: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Empty {
    Loading,
    NoEnvironments,
    NoProjects,
    #[default]
    NoThreads,
    NoMatches,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shelf {
    Working,
    Snoozed,
    Settled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Environments,
    Search,
    Filter,
    AddEnvironment,
    NewThread,
    Toggle(Shelf),
    Open(ThreadKey),
}

/// Build from the authorized projection, its original filter and display labels for this frame.
/// The host must rotate the non-secret scope on viewer or navigation lifetime changes.
pub struct Home<'a> {
    pub scope: u64,
    pub layout: &'a Layout<'a>,
    pub filter: Filter<'a>,
    pub labels: &'a HashMap<ThreadKey, Labels<'a>>,
    pub commands: Commands,
    pub empty: Empty,
    pub text_scale: f32,
}

impl Home<'_> {
    /// Render in an available, safe-area-inset host Ui. Never navigate or send automatically.
    pub fn show(&self, ui: &mut Ui, app: &MobileState) -> Option<Intent> {
        if app.scene() != Scene::Home {
            return None;
        }
        let bounds = ui.available_rect_before_wrap();
        if !bounds.is_finite() || bounds.width() < 200. || bounds.height() < 120. {
            return None;
        }
        let scale = if self.text_scale.is_finite() {
            self.text_scale.clamp(0.8, 2.)
        } else {
            1.
        };
        let colors = Colors::new(ui);
        ui.push_id(("mobile-home", self.scope), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let mut result = self.header(ui, colors);
            let layout = self.layout;
            let empty = layout.rows.is_empty()
                && layout.working == 0
                && layout.snoozed == 0
                && layout.settled == 0;
            let compose = self.commands.new_thread
                && (!empty || !matches!(self.empty, Empty::Loading | Empty::NoEnvironments))
                && bounds.height() >= 240.;
            let footer = if compose { 88. } else { 0. };
            ScrollArea::vertical()
                .max_height(ui.available_height() - footer)
                .min_scrolled_height(1.)
                .id_salt("threads")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if empty {
                        result = self.empty_view(ui, scale, colors).or(result.take());
                    } else {
                        result = self.list(ui, scale, colors).or(result.take());
                    }
                });
            if compose {
                // Keep focused rows and their trailing status above the button, including at 200%.
                ui.add_space(footer);
                let bottom = bounds.max - vec2(16., 16.);
                let rect = Rect::from_min_max(bottom - vec2(148., 56.), bottom);
                if pill(ui, rect, "New thread", colors) {
                    return Some(Intent::NewThread);
                }
            }
            result
        })
        .inner
    }

    fn header(&self, ui: &mut Ui, colors: Colors) -> Option<Intent> {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 60.));
        let mut result = None;
        let right = rect.right() - 8.;
        let left = rect.left() + 8.;
        let y = rect.center().y;
        let n = u8::from(self.commands.filter) + u8::from(self.commands.search);
        let mut action_x = right - 48. * f32::from(n) + 24.;
        let brand = Rect::from_center_size(pos2(left + 53., y), vec2(106., 48.));
        let brand = Rect::from_min_max(
            brand.min,
            pos2(
                brand.right().min(right - 48. * f32::from(n)),
                brand.bottom(),
            ),
        );
        if self.commands.environments && control(ui, brand, "Environments", colors) {
            result = Some(Intent::Environments);
        }
        let p = ui.painter_at(brand);
        text(&p, pos2(left + 10., y), "T3", 21., colors.fg);
        text(&p, pos2(left + 39., y), "Code", 21., colors.muted);
        for (enabled, label, glyph, intent) in [
            (
                self.commands.search,
                "Search threads",
                Glyph::Search,
                Intent::Search,
            ),
            (
                self.commands.filter,
                "Filter threads",
                Glyph::Filter,
                Intent::Filter,
            ),
        ] {
            if enabled {
                let r = Rect::from_center_size(pos2(action_x, y), vec2(48., 48.));
                if control(ui, r, label, colors) {
                    result = Some(intent);
                }
                glyph.draw(ui.painter(), r.center(), colors.fg);
                action_x += 48.;
            }
        }
        result
    }

    fn list(&self, ui: &mut Ui, scale: f32, colors: Colors) -> Option<Intent> {
        let mut result = None;
        let mut rows = self.layout.rows.iter().peekable();
        for (group, shelf) in [
            (Group::Pinned, None),
            (Group::Active, None),
            (
                Group::Working,
                Some((
                    Shelf::Working,
                    "Working",
                    self.layout.working,
                    self.filter.working_expanded == Some(true),
                )),
            ),
            (
                Group::Snoozed,
                Some((
                    Shelf::Snoozed,
                    "Snoozed",
                    self.layout.snoozed,
                    self.filter.snoozed_expanded,
                )),
            ),
            (
                Group::Settled,
                Some((
                    Shelf::Settled,
                    "Settled",
                    self.layout.settled,
                    self.filter.settled_expanded,
                )),
            ),
        ] {
            if let Some((kind, label, count, expanded)) = shelf
                && count > 0
                && heading(ui, kind, label, count, expanded, scale, colors)
            {
                result = Some(Intent::Toggle(kind));
            }
            while let Some(row) = rows.next_if(|row| row.group == group) {
                let key = &row.thread.key;
                let labels = self.labels.get(key).copied().unwrap_or_default();
                if row::show(
                    ui,
                    row,
                    labels,
                    self.filter.selected == Some(key),
                    scale,
                    colors,
                ) {
                    result = Some(Intent::Open(key.clone()));
                }
            }
        }
        result
    }

    fn empty_view(&self, ui: &mut Ui, scale: f32, colors: Colors) -> Option<Intent> {
        let (title, body) = match self.empty {
            Empty::NoEnvironments => (
                "No environments connected",
                "Add an environment to load projects and start coding sessions.",
            ),
            Empty::Loading => ("Loading…", ""),
            Empty::NoThreads => (
                "No threads yet",
                "Create a task to start a new coding session.",
            ),
            Empty::NoProjects => ("No projects yet", ""),
            Empty::NoMatches => ("No matching threads", ""),
        };
        let add = self.empty == Empty::NoEnvironments && self.commands.add_environment;
        let width = ui.available_width() - 40.;
        let label = paint::centered(ui.painter(), title, 19. * scale, width, colors.fg);
        let note = paint::centered(
            ui.painter(),
            body,
            14. * scale,
            width.min(280.),
            colors.muted,
        );
        let h = label.size().y + note.size().y + 8. + if add { 72. } else { 0. };
        let space = ui.available_height();
        ui.add_space(((space - h) * 0.5).max(8.));
        for galley in [label, note] {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), galley.size().y));
            ui.painter()
                .galley(pos2(rect.center().x, rect.top()), galley, colors.fg);
            ui.add_space(8.);
        }
        if add {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 52.));
            if pill(
                ui,
                Rect::from_center_size(rect.center(), vec2(180., 52.)),
                "Add environment",
                colors,
            ) {
                return Some(Intent::AddEnvironment);
            }
        }
        None
    }
}

fn control(ui: &mut Ui, r: Rect, label: &str, colors: Colors) -> bool {
    let response = ui.interact(r, ui.make_persistent_id(label), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    highlight(ui, &response, false, colors);
    response.clicked()
}

fn pill(ui: &mut Ui, r: Rect, label: &str, colors: Colors) -> bool {
    let response = ui.interact(r, ui.make_persistent_id(label), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let bg = if response.is_pointer_button_down_on() {
        colors.muted
    } else {
        colors.fg
    };
    let fg = ui.visuals().panel_fill;
    let p = ui.painter();
    p.rect_filled(r, 27, bg);
    if response.has_focus() {
        p.rect_stroke(
            r.expand(3.),
            30,
            egui::Stroke::new(2_f32, colors.accent),
            egui::StrokeKind::Inside,
        );
    }
    Glyph::Plus.draw(p, pos2(r.left() + 25., r.center().y), fg);
    text(p, pos2(r.left() + 44., r.center().y), label, 15., fg);
    response.clicked()
}

fn heading(
    ui: &mut Ui,
    kind: Shelf,
    label: &str,
    count: usize,
    expanded: bool,
    scale: f32,
    colors: Colors,
) -> bool {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), (26. * scale).max(44.)));
    let rect = rect.shrink2(vec2(8., 0.));
    let response = ui.interact(rect, ui.make_persistent_id(kind), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::CollapsingHeader,
            response.enabled(),
            expanded,
            format!("{label}, {count}"),
        )
    });
    highlight(ui, &response, false, colors);
    let p = ui.painter_at(rect);
    let y = rect.center().y;
    (if expanded { Glyph::Down } else { Glyph::Right }).draw(
        &p,
        pos2(rect.left() + 18., y),
        colors.muted,
    );
    text(
        &p,
        pos2(rect.left() + 35., y),
        label,
        14. * scale,
        colors.muted,
    );
    p.text(
        pos2(rect.right() - 12., y),
        egui::Align2::RIGHT_CENTER,
        count.to_string(),
        egui::FontId::proportional(13. * scale),
        colors.muted,
    );
    response.clicked()
}
