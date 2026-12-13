//! With one native side panel, keep the terminal and right-panel toggles
//! directly accessible. Additional views retain their original entry points.
use super::*;
use crate::panels::Panel;

mod outputs;

pub(crate) const WORKSPACE_MARGIN: egui::Margin = egui::Margin {
    left: 20,
    right: 13,
    top: 0,
    bottom: 0,
};
const TOOLS: f32 = 3. * ICON + 2. * GAP;

pub(crate) struct Workspace<'a> {
    pub project: &'a Value,
    pub thread: &'a Value,
    pub config: &'a Value,
    pub generation: u64,
    pub hidden: bool,
    pub panel: Panel,
    pub previous: Panel,
    pub inline: Option<details::Toggle>,
    #[cfg(feature = "athena-preview")]
    pub outputs: Option<egui::Id>,
}

pub(crate) struct Bar {
    pub title: Response,
    pub reveal: bool,
    pub panel: Option<Panel>,
    #[cfg(feature = "athena-preview")]
    pub expand_outputs: bool,
    #[cfg(test)]
    outputs: Response,
}

fn label(config: &Value, command: &str, name: &str) -> String {
    rows(config, "keybindings")
        .iter()
        .rev()
        .find(|r| r["command"] == command)
        .filter(|r| !s(&r["shortcut"], "key").is_empty())
        .map_or_else(
            || name.into(),
            |r| format!("{name}   {}", crate::commands::label(r)),
        )
}

pub(super) fn text(ui: &Ui, rect: Rect, title: &str, color: Color32, size: f32) {
    if rect.width() < 4. {
        return;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(title.into(), FontId::proportional(size), color);
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let p = ui.painter().with_clip_rect(rect);
    let g = p.layout_job(job);
    p.galley(
        rect.left_center() - vec2(0., g.size().y / 2. + 0.5),
        g,
        color,
    );
}

fn panel_choice(active: Panel, previous: Panel) -> Panel {
    match active {
        Panel::Terminal | Panel::None => match previous {
            Panel::Device | Panel::Browser | Panel::Diff | Panel::Files | Panel::ToolDiff => {
                previous
            }
            _ => Panel::Files,
        },
        other => other,
    }
}

impl Workspace<'_> {
    pub(crate) fn draw(&self, ui: &mut Ui) -> Bar {
        let scope = ui.make_persistent_id((
            "workspace-bar",
            s(&self.config["environment"], "environmentId"),
            s(self.project, "id"),
            s(self.thread, "id"),
            self.generation,
        ));
        ui.spacing_mut().item_spacing.x = GAP;
        let reveal = if self.hidden {
            let r = action(
                ui,
                Glyph::Show,
                "show-sidebar",
                tr("Show sidebar", "사이드바 열기"),
            );
            r.on_hover_text(label(
                self.config,
                "sidebar.toggle",
                tr("Show sidebar", "사이드바 열기"),
            ))
            .clicked()
        } else {
            false
        };
        // Keep hit targets stable across font installation, language fallback
        // and held clicks. Only the paint pass uses the named UI faces.
        let measure = |label: &str, size: f32| {
            ui.painter()
                .layout_no_wrap(label.into(), FontId::proportional(size), ink())
                .size()
                .x
                .ceil()
        };
        let project = paint::project_name(self.project);
        let slot = outputs::Slot::measure(ui, self.panel);
        #[cfg(feature = "athena-preview")]
        let expand_outputs = outputs::panel_badge(ui, scope, &slot);
        let available = (ui.available_width() - slot.trailing - 12.).max(0.);
        // ChatHeader lets the project shrink only after reserving min-w-10
        // for the current thread. The split view has no spare right gutter.
        const SEPARATOR: f32 = 22.;
        let split = slot.tools > TOOLS;
        let limit = if split {
            available - (SEPARATOR + 2. * GAP) - 40.
        } else {
            (available * 0.42).min(available - 78.)
        };
        let project_width = (measure(project, 15.) + 20.).min(limit);
        let name = title_of(self.thread);
        let width = measure(name, 14.5) + 19.;
        if self.project.is_object() && project_width >= 24. {
            let (r, response) = ui.allocate_exact_size(vec2(project_width, ICON), Sense::hover());
            paint::monogram(ui.painter(), r.left_center() + vec2(7., 0.), project, 14.);
            labels::line(
                ui.painter(),
                // One point of the existing gutter absorbs fractional advances.
                Rect::from_min_max(r.min + vec2(20., 1.), r.max + vec2(1., 1.)),
                project,
                labels::Face::Title(true),
                muted(),
                false,
            );
            response.on_hover_text(project);
            let (sep, _) = ui.allocate_exact_size(vec2(SEPARATOR, ICON), Sense::hover());
            let slash =
                ui.painter()
                    .layout_job(labels::Face::Title(false).job(ui.painter(), "/", muted()));
            ui.painter().galley(
                sep.center() + vec2(0.5, 1.) - slash.size() / 2.,
                slash,
                muted(),
            );
        }
        let gap = if split { 12. } else { 8. };
        let width = width.min((ui.available_width() - slot.trailing - gap).max(ICON));
        let (_, rect) = ui.allocate_space(vec2(width, ICON));
        // egui resolves clicks against the previous pass. A panel resize can
        // put Outputs under the old title before App opens the title menu.
        let title_id = scope.with("title");
        let moved_away = ui.input(|i| i.pointer.primary_released())
            && ui.ctx().read_response(title_id).is_some_and(|previous| {
                previous.rect != rect
                    && previous.clicked_by(egui::PointerButton::Primary)
                    && previous
                        .interact_pointer_pos()
                        .is_none_or(|p| !rect.contains(p))
            });
        let sense = if moved_away {
            ui.ctx().request_repaint();
            Sense::focusable_noninteractive()
        } else {
            Sense::click()
        };
        let title = ui.interact(rect, title_id, sense);
        title.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                format!("{}: {name}", tr("Thread settings", "대화 설정")),
            )
        });
        if title.has_focus() {
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(1_f32, accent()),
                egui::StrokeKind::Inside,
            );
        }
        let end = rect.right_center() - vec2(8., 0.);
        let spinning = self.thread["titleRegeneration"].is_object();
        // In the minimum thread slot, keep room for one glyph and an ellipsis.
        // The larger regeneration indicator still needs the full inset.
        let inset = if split && !spinning { 14. } else { 16. };
        labels::line(
            ui.painter(),
            Rect::from_min_max(rect.min, rect.max - vec2(inset, 0.)),
            name,
            labels::Face::Title(true),
            ink(),
            false,
        );
        if spinning {
            egui::Spinner::new().paint_at(ui, Rect::from_center_size(end, vec2(14., 14.)));
        } else if title.hovered() || title.has_focus() || name.is_empty() {
            ui.painter().add(egui::Shape::line(
                vec![end - vec2(4., 2.), end + vec2(0., 2.), end + vec2(4., -2.)],
                Stroke::new(1.3_f32, muted()),
            ));
        }
        let title = title
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{name}\n{}", tr("Thread settings", "대화 설정")));
        ui.add_space((ui.available_width() - slot.trailing).max(0.));
        let outputs = self.outputs_button(ui, scope, slot.width);
        ui.add_space((ui.available_width() - slot.tools).max(0.));
        let panel = ui
            .push_id(scope.with("panels"), |ui| self.actions(ui, split))
            .inner
            .or_else(|| outputs::request(&outputs));
        Bar {
            #[cfg(feature = "athena-preview")]
            expand_outputs,
            #[cfg(test)]
            outputs,
            title,
            reveal,
            panel,
        }
    }

    fn actions(&self, ui: &mut Ui, split: bool) -> Option<Panel> {
        let mut next = None;
        let active = self.panel;
        let open = !matches!(active, Panel::None | Panel::Terminal);
        let entries = [
            (Panel::Files, tr("Files", "파일"), ""),
            (Panel::Diff, tr("Changes", "변경 사항"), "diff.toggle"),
            (Panel::Device, tr("Device", "기기"), "device.toggle"),
            (Panel::Browser, tr("Browser", "브라우저"), "preview.toggle"),
        ];
        let details = control(
            ui,
            ICON,
            "thread-details",
            tr("Thread details and tools", "대화 세부정보 및 도구"),
        );
        details::shortcut::anchor(self, &details);
        let expanded =
            egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&details));
        if self.inline.is_some_and(|i| i.open) {
            ui.painter().rect_filled(details.rect, 6, hover_fill());
        }
        decorate(ui, &details, Glyph::Details, expanded, false);
        let details = details.on_hover_text(tr(
            "Thread details · Files · Changes · Device · Browser",
            "대화 세부정보 · 파일 · 변경 사항 · 기기 · 브라우저",
        ));
        egui::Popup::menu(&details).show(|ui| {
            ui.set_min_width(192.);
            ui.add(egui::Label::new(RichText::new(title_of(self.thread)).strong()).truncate());
            ui.add(
                egui::Label::new(RichText::new(paint::project_name(self.project)).color(muted()))
                    .truncate(),
            );
            ui.separator();
            if let Some(card) = self.inline {
                card.menu(ui);
                ui.separator();
            }
            for (p, name, command) in entries {
                // The optional details toggle can appear while a menu is open.
                // A held press must not transfer to the row that takes its place.
                let choice = ui
                    .push_id(("panel-choice", std::mem::discriminant(&p)), |ui| {
                        ui.selectable_label(p == active, label(self.config, command, name))
                    })
                    .inner;
                if choice.clicked() && row_release_is_valid(&choice) {
                    next = Some(p);
                    ui.close();
                }
            }
        });
        ui.add_space((ui.available_width() - (2. * ICON + GAP)).max(0.));
        let terminal = control(ui, ICON, "terminal", tr("Terminal", "터미널"));
        decorate(
            ui,
            &terminal,
            Glyph::Bottom,
            active == Panel::Terminal,
            false,
        );
        if terminal
            .on_hover_text(label(
                self.config,
                "terminal.toggle",
                tr("Terminal", "터미널"),
            ))
            .clicked()
        {
            next = Some(Panel::Terminal);
        }
        let choice = panel_choice(active, self.previous);
        let name = match choice {
            Panel::ToolDiff => tr("Tool call", "도구 호출"),
            #[cfg(feature = "athena-preview")]
            Panel::AthenaPreview => outputs::caption(),
            _ => entries
                .iter()
                .find(|(p, _, _)| *p == choice)
                .map_or(tr("Side chat", "사이드 채팅"), |(_, name, _)| *name),
        };
        let text = if is_ko() {
            format!(
                "오른쪽 패널 · {name} {}",
                if open { "닫기" } else { "열기" }
            )
        } else {
            format!(
                "{} right panel · {name}",
                if open { "Close" } else { "Open" }
            )
        };
        let right = control(
            ui,
            ICON,
            ("right", open, std::mem::discriminant(&choice)),
            &text,
        );
        if split {
            ui.painter().rect_filled(right.rect, 8, outputs::tab_fill());
        }
        decorate(ui, &right, Glyph::Right, open && !split, false);
        if right
            .on_hover_text(label(self.config, "rightPanel.toggle", &text))
            .clicked()
        {
            next = Some(choice);
        }
        next
    }
}

#[cfg(test)]
mod tests;
