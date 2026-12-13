//! The gate lives between existing voice handling and App::shortcuts.
//! An unavailable sample, a sensitive editor or a higher-priority window
//! suspends the sheet without shrinking the chat or losing the tab.
use super::Shield;
use crate::{
    app::{App, rows},
    commands::composer_id,
    jobs::Job,
    locale::{is_ko, tr},
    panels::Panel,
    theme::{Icon, accent, border, button, canvas, surface},
};
use egui::{Align, Context, Layout, Response, RichText, Stroke, Ui, UiBuilder, vec2};

impl App {
    fn can_show_outputs_sheet(&self) -> bool {
        !self.forge.open()
            && !self.settings.visible
            && !self.tools.dirty()
            && !self.voice.busy()
            && !self.commands.ime_active()
            && !self.commands.palette
            && !self.commands.picker.open()
            && !self.commands.find
            && self.moving.is_none()
            && self.rewind.is_none()
            && self.rename.is_none()
            && !self.stash_open
            && ![
                Job::ProviderSignIn,
                Job::Access,
                Job::RelayLogin,
                Job::Focus,
                Job::GrantFolder,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
            && !rows(&self.detail, "runtimeRequests")
                .iter()
                .any(|r| r["status"] == "pending")
            && !rows(&self.detail, "turnItems")
                .iter()
                .any(|r| r["secretStatus"] == "pending" && r["completedAt"].is_null())
    }

    pub(crate) fn prepare_outputs_sheet(&mut self, ctx: &Context) -> Option<Shield> {
        let requested = self.outputs_sheet_layout(ctx);
        let mut state = std::mem::take(&mut self.tools.outputs_sheet);
        let relevant = requested || state.visible();
        let safe = relevant && self.can_show_outputs_sheet();
        let owner = if safe {
            self.sample_button_scope().map(|id| id.with(is_ko()))
        } else {
            None
        };
        let (guard, close) = state.show(
            ctx,
            owner,
            requested,
            safe,
            canvas().gamma_multiply(0.60),
            |ui| self.outputs_sheet_contents(ui),
        );
        if let Some(current) = &mut state.active {
            current
                .return_to
                .get_or_insert_with(|| composer_id(&self.thread));
        }
        self.tools.outputs_sheet = state;
        if close && self.tools.panel == Panel::AthenaPreview {
            self.commands.previous_panel = Panel::AthenaPreview;
            self.commands.maximized = false;
            self.tools.panel = Panel::None;
        }
        guard
    }

    fn outputs_sheet_contents(&mut self, ui: &mut Ui) -> Response {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0., surface());
        ui.painter()
            .vline(rect.left(), rect.y_range(), Stroke::new(1_f32, border()));
        let mut body = rect.shrink2(vec2(8., 8.));
        body.min.y = rect.top() + 60.;
        let mut header = body;
        header.min.y = rect.top();
        header.max.y = rect.top() + 52.;
        let close = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(header)
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    let close = tool(ui, Icon::Close, tr("Close Outputs", "결과물 닫기"));
                    // The fork keeps maximize in its inline title bar only.
                    if tool(ui, Icon::Refresh, tr("Refresh sample", "예시 새로고침")).clicked()
                    {
                        self.load_panel();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(super::super::athena_preview::title()).size(13.),
                            )
                            .truncate(),
                        );
                    });
                    close
                },
            )
            .inner;
        if body.is_positive() {
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                self.athena_preview(ui)
            });
        }
        close
    }
}

fn tool(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let r = button(ui, icon, "", false);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, r.enabled(), label));
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect,
            6,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    r.on_hover_text(label)
}
