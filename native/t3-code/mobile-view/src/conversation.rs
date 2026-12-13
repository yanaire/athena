//! A foreground transcript is never accepted as an already detached Feed.
//! Validate the reader and snapshot again before painting even the title.
mod message;

use crate::paint::{Colors, centered, highlight, wrap};
use egui::{
    Color32, Rect, ScrollArea, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};
use t3_mobile_state::{
    MobileState, Visit,
    history::{Button, Control, Notice},
    timeline::{Feed, FeedError, Line, LocalRead, Phase, Reader, Snapshot},
};

/// The host consumes these immediately, after revalidating the same reader.
/// There are intentionally no provider, file, send, retry or approval operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Back,
    LoadEarlier,
}

/// Labels, scope and permissions belong to this reader and frame, not a prior selection.
pub struct Conversation<'a> {
    pub reader: &'a Visit<Reader>,
    /// Non-secret generation. Rotate when (re)binding or replacing the history snapshot.
    pub scope: u64,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub text_scale: f32,
    pub back: bool,
    /// Enable only if the host can handle the resulting explicit intent.
    pub history: bool,
}

impl Conversation<'_> {
    pub fn show(
        &self,
        ui: &mut Ui,
        app: &mut MobileState,
        snapshot: Snapshot<'_>,
        local: Option<LocalRead<'_>>,
    ) -> Result<Option<Intent>, FeedError> {
        let control = app
            .history(self.reader)
            .ok_or(FeedError::StaleVisit)?
            .control();
        let key = snapshot.key;
        let feed = if let Some(local) = local {
            app.pending_timeline(self.reader, snapshot, local)?
        } else {
            app.timeline(self.reader, snapshot)?
        };
        let bounds = ui.available_rect_before_wrap();
        if !bounds.is_finite() || bounds.width() < 200. || bounds.height() < 120. {
            return Ok(None);
        }
        let colors = Colors::new(ui);
        let scale = if self.text_scale.is_finite() {
            self.text_scale.clamp(0.8, 2.)
        } else {
            1.
        };
        let action = ui
            .push_id(
                ("mobile-conversation", self.scope, key, feed.read_only),
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let back = self.header(ui, scale, colors);
                    let earlier = ScrollArea::vertical()
                        .id_salt("feed")
                        .stick_to_bottom(true)
                        .min_scrolled_height(1.)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(12.);
                            let clicked = self.history && history(ui, control, scale, colors);
                            transcript(ui, feed, scale, colors);
                            ui.add_space(18.);
                            clicked
                        })
                        .inner;
                    if back {
                        Some(Intent::Back)
                    } else if earlier {
                        Some(Intent::LoadEarlier)
                    } else {
                        None
                    }
                },
            )
            .inner;
        Ok(action)
    }

    fn header(&self, ui: &mut Ui, scale: f32, colors: Colors) -> bool {
        let padding = if self.back { 60. } else { 16. };
        let max_width = ui.available_width() - padding - 16.;
        let name = if self.title.trim().is_empty() {
            "Thread"
        } else {
            self.title
        };
        let title = wrap(ui.painter(), name, 17. * scale, max_width, colors.fg, 1);
        let sub = (!self.subtitle.trim().is_empty()).then(|| {
            wrap(
                ui.painter(),
                self.subtitle,
                13. * scale,
                max_width,
                colors.muted,
                1,
            )
        });
        let h = title.size().y + sub.as_ref().map_or(0., |g| g.size().y + 2.);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), (h + 14.).max(58.)));
        let p = ui.painter_at(rect);
        let left = rect.left() + padding;
        let y = rect.center().y - h * 0.5;
        let sub_top = y + title.size().y + 2.;
        p.galley(pos2(left, y), title, colors.fg);
        if let Some(sub) = sub {
            p.galley(pos2(left, sub_top), sub, colors.muted);
        }
        if !self.back {
            return false;
        }
        let center = pos2(rect.left() + 28., rect.center().y);
        let button = Rect::from_center_size(center, vec2(48., 48.));
        let response = ui.interact(button, ui.make_persistent_id("back"), Sense::click());
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, response.enabled(), "Back to threads")
        });
        highlight(ui, &response, false, colors);
        p.add(Shape::line(
            vec![
                center + vec2(3., -7.),
                center + vec2(-4., 0.),
                center + vec2(3., 7.),
            ],
            Stroke::new(1.8_f32, colors.fg),
        ));
        response.clicked()
    }
}

// A host theme may make faint_bg_color indistinguishable from the panel.
fn surface(ui: &Ui, colors: Colors) -> Color32 {
    let depth = if ui.visuals().dark_mode { 0.09 } else { 0.065 };
    ui.visuals().panel_fill.lerp_to_gamma(colors.fg, depth)
}

fn history(ui: &mut Ui, control: Control, scale: f32, colors: Colors) -> bool {
    let mut clicked = false;
    if let Some(button) = control.button {
        let ready = button == Button::Ready;
        let name = "Load earlier activity";
        let text = if ready {
            name
        } else {
            "Loading earlier activity…"
        };
        let fg = if ready { colors.fg } else { colors.muted };
        let label = centered(
            ui.painter(),
            text,
            14. * scale,
            ui.available_width() - 66.,
            fg,
        );
        let (_, space) =
            ui.allocate_space(vec2(ui.available_width(), (label.size().y + 16.).max(44.)));
        let r = Rect::from_center_size(space.center(), vec2(label.size().x + 32., space.height()));
        ui.painter().rect_filled(r, 22, surface(ui, colors));
        let sense = if ready {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(r, ui.make_persistent_id(("earlier", ready)), sense);
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, ready && response.enabled(), name)
        });
        if ready {
            highlight(ui, &response, false, colors);
            clicked = response.clicked();
        }
        ui.painter().galley(
            pos2(r.center().x, r.center().y - label.size().y / 2.),
            label,
            fg,
        );
        ui.add_space(10.);
    }
    if let Some(error) = control.notice {
        let label = match error {
            Notice::ReadFailed => "Couldn't load earlier activity.",
            Notice::DidNotAdvance => "Earlier activity did not advance.",
            Notice::InvalidPage => "Invalid earlier activity.",
        };
        note(ui, label, scale, colors.danger);
    }
    clicked
}

fn note(ui: &mut Ui, label: &str, scale: f32, color: Color32) {
    let galley = centered(
        ui.painter(),
        label,
        13. * scale,
        ui.available_width() - 40.,
        color,
    );
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), galley.size().y + 12.));
    if ui.is_rect_visible(rect) {
        ui.painter()
            .galley(pos2(rect.center().x, rect.top() + 4.), galley, color);
    }
}

fn transcript(ui: &mut Ui, feed: Feed<'_>, scale: f32, colors: Colors) {
    if feed.read_only {
        note(ui, "Read only", scale, colors.muted);
    }
    if feed.lines.is_empty() && feed.notices == Default::default() {
        note(ui, "No messages yet", scale, colors.muted);
    }
    for line in feed.lines {
        match line {
            Line::Bubble(bubble) => message::bubble(ui, bubble, scale, colors),
            Line::Compaction => note(ui, "Context compaction", scale, colors.muted),
            Line::WorkspacePreparation { retryable } => {
                if retryable && !feed.read_only {
                    note(
                        ui,
                        "Workspace preparation · Retry available",
                        scale,
                        colors.warning,
                    );
                } else {
                    note(ui, "Workspace preparation", scale, colors.muted);
                }
            }
            Line::PendingTurn { phase, fold } => pending(ui, phase, fold, scale, colors),
            Line::GuestPending { name, words } => message::guest(ui, name, words, scale, colors),
        }
    }
    match feed.notices.pending_approvals {
        0 => {}
        1 => note(ui, "Approval needed", scale, colors.warning),
        n => note(ui, &format!("{n} approvals needed"), scale, colors.warning),
    }
    if feed.notices.pending_input {
        note(ui, "Input needed", scale, colors.warning);
    }
}

// The fold and the live activity are separate rows. Neither is an action.
fn pending(ui: &mut Ui, phase: Phase, fold: bool, scale: f32, colors: Colors) {
    let width = ui.available_width();
    if fold {
        let label = wrap(
            ui.painter(),
            "Pending",
            14. * scale,
            width - 48.,
            colors.muted,
            1,
        );
        let (_, rect) = ui.allocate_space(vec2(width, (label.size().y + 12.).max(44.)));
        if ui.is_rect_visible(rect) {
            ui.painter().galley(
                pos2(rect.left() + 24., rect.center().y - label.size().y / 2.),
                label,
                colors.muted,
            );
            ui.painter().hline(
                (rect.left() + 16.)..=(rect.right() - 16.),
                rect.bottom() - 1.,
                Stroke::new(
                    1_f32,
                    ui.visuals().panel_fill.lerp_to_gamma(colors.fg, 0.14),
                ),
            );
        }
        ui.add_space(4.);
    }
    let text = match phase {
        Phase::Sending => "Sending…",
        Phase::Starting => "Starting…",
    };
    let label = wrap(
        ui.painter(),
        text,
        14. * scale,
        width - 56.,
        colors.muted,
        1,
    );
    let (_, rect) = ui.allocate_space(vec2(width, (label.size().y + 8.).max(32.)));
    if ui.is_rect_visible(rect) {
        let y = rect.center().y;
        for x in [19., 24., 29.] {
            ui.painter()
                .circle_filled(pos2(rect.left() + x, y), 1.4, colors.muted);
        }
        ui.painter().galley(
            pos2(rect.left() + 38., y - label.size().y / 2.),
            label,
            colors.muted,
        );
    }
}
