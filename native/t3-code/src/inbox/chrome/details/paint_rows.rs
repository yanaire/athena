use super::*;
use egui::{Pos2, Shape, StrokeKind};

fn icon_at(ui: &Ui, at: Pos2, action: Action, portable: bool, color: Color32) {
    let p = ui.painter();
    let pen = Stroke::new(1.15_f32, color);
    let line = |coords: &[(f32, f32)]| {
        p.add(Shape::line(
            coords.iter().map(|&(x, y)| at + vec2(x, y)).collect(),
            pen,
        ));
    };
    match action {
        Action::Files => paint::machine(p, at, portable),
        Action::Editor => {
            line(&[(-1., -6.), (-6., -6.), (-6., 6.), (6., 6.), (6., 1.)]);
            line(&[(-1., 1.), (6., -6.)]);
            line(&[(1., -6.), (6., -6.), (6., -1.)]);
        }
        Action::Scripts => {
            line(&[(-4., 0.), (4., 0.)]);
            line(&[(0., -4.), (0., 4.)]);
        }
        Action::Branch => {
            for (x, y) in [(-4., 4.), (4., -4.)] {
                p.circle_stroke(at + vec2(x, y), 1.8, pen);
            }
            line(&[(-4., -6.), (-4., 2.)]);
            line(&[(-4., 2.), (-2., -2.), (2., -4.)]);
        }
        Action::Commit => {
            p.circle_stroke(at, 2., pen);
            line(&[(-6., 0.), (-2., 0.)]);
            line(&[(2., 0.), (6., 0.)]);
        }
        Action::Changes => {
            line(&[
                (-5., -6.),
                (1., -6.),
                (5., -2.),
                (5., 6.),
                (-5., 6.),
                (-5., -6.),
            ]);
            line(&[(1., -6.), (1., -2.), (5., -2.)]);
            line(&[(-2., 1.), (2., 1.)]);
            line(&[(0., -1.), (0., 3.)]);
        }
    }
}

impl Card<'_> {
    pub(super) fn draw(&self, ui: &Ui, canvas: Rect) -> Option<Action> {
        let available = canvas.height() - GAP * 2.;
        // Full / compact / essential. Keep the controls reachable in short windows.
        let git = self.git.is_some();
        let full = if git { 231. } else { 116. };
        let show_environment = available >= full;
        let show_editor = available >= full - 32.;
        let natural = full
            - if show_environment {
                0.
            } else if show_editor {
                32.
            } else {
                64.
            };
        let height = natural.min(available);
        let rect = Rect::from_min_size(
            pos2(canvas.right() - WIDTH - GAP, canvas.top() + GAP),
            vec2(WIDTH, height),
        );
        let p = ui.painter();
        p.rect(
            rect,
            16,
            surface(),
            Stroke::new(1_f32, border()),
            StrokeKind::Inside,
        );
        let mut clicked = None;
        let mut y = rect.top() + 9.;
        let mut row = |y: &mut f32, action: Action, label: &str, enabled: bool, suffix: &str| {
            let r = Rect::from_min_size(pos2(rect.left() + 9., *y), vec2(WIDTH - 18., 32.));
            if self.row(ui, r, action, label, enabled, suffix) {
                clicked = Some(action);
            }
            *y += 32.;
        };
        if show_environment {
            row(
                &mut y,
                Action::Files,
                if self.environment.is_empty() {
                    tr("Workspace", "작업 공간")
                } else {
                    self.environment
                },
                true,
                "",
            );
        }
        if show_editor {
            row(
                &mut y,
                Action::Editor,
                tr("Open in editor", "편집기에서 열기"),
                self.editor,
                "",
            );
        }
        row(
            &mut y,
            Action::Scripts,
            if self.scripts {
                tr("Project scripts", "프로젝트 스크립트")
            } else {
                tr("Add project script", "프로젝트 스크립트 추가")
            },
            true,
            "",
        );
        if let Some(git) = &self.git {
            let gap = 19. - (natural - height);
            let separator = (y + gap / 2.).round() + 0.5;
            p.line_segment(
                [
                    pos2(rect.left() + 1., separator),
                    pos2(rect.right() - 1., separator),
                ],
                Stroke::new(1_f32, border().gamma_multiply(0.7)),
            );
            y += gap;
            row(&mut y, Action::Branch, git.branch, true, "");
            row(
                &mut y,
                Action::Commit,
                tr("Commit", "커밋"),
                git.can_commit,
                "",
            );
            row(
                &mut y,
                Action::Changes,
                tr("Changes", "변경 사항"),
                true,
                &git.changes,
            );
        }
        clicked
    }

    fn row(
        &self,
        ui: &Ui,
        rect: Rect,
        action: Action,
        label: &str,
        available: bool,
        suffix: &str,
    ) -> bool {
        let enabled = self.enabled && available && ui.is_enabled();
        let r = ui.interact(
            rect,
            self.visit.with(action),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        crate::commands::areas::details(&r);
        let hint = match action {
            Action::Files => format!("{label} · {}", tr("Open files", "파일 열기")),
            Action::Editor if !self.editor => tr(
                "Choose an installed editor in Settings",
                "설정에서 설치한 편집기를 선택하세요.",
            )
            .to_owned(),
            Action::Scripts => tr(
                "Manage scripts in Project settings",
                "프로젝트 설정에서 스크립트 관리",
            )
            .to_owned(),
            Action::Commit if !available => {
                tr("No files to commit", "커밋할 파일이 없습니다.").to_owned()
            }
            Action::Branch => format!("{} · {label}", tr("Choose branch", "브랜치 선택")),
            Action::Changes if !suffix.is_empty() => format!("{label} {suffix}"),
            _ => label.to_owned(),
        };
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, &hint));
        let p = ui.painter();
        if enabled && r.hovered() {
            p.rect_filled(rect, 7, hover_fill());
        }
        if enabled && r.has_focus() {
            p.rect_stroke(rect, 7, Stroke::new(1_f32, accent()), StrokeKind::Inside);
        }
        let icon_color = if enabled {
            muted()
        } else {
            muted().gamma_multiply(0.64)
        };
        let center = rect.left_center();
        icon_at(
            ui,
            center + vec2(19., 0.),
            action,
            self.portable,
            icon_color,
        );
        let end = rect.right_center();
        let mut trailing = 32.;
        match action {
            Action::Files => glyph(ui, end - vec2(19., 0.), Glyph::Folder, icon_color),
            Action::Editor | Action::Commit | Action::Branch => {
                let c = end - vec2(16., 0.);
                p.add(Shape::line(
                    vec![c - vec2(4., 2.), c + vec2(0., 2.), c + vec2(4., -2.)],
                    Stroke::new(1.2_f32, icon_color),
                ));
            }
            Action::Changes if !suffix.is_empty() => {
                let mut job = egui::text::LayoutJob::simple_singleline(
                    suffix.to_owned(),
                    FontId::monospace(12.5),
                    muted(),
                );
                job.wrap.max_width = 112.;
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                let galley = p.layout_job(job);
                trailing = galley.size().x + 20.;
                p.galley(
                    end - vec2(11., 0.) - vec2(galley.size().x, galley.size().y / 2.),
                    galley,
                    muted(),
                );
            }
            _ => trailing = 10.,
        }
        workspace::text(
            ui,
            Rect::from_min_max(rect.min + vec2(37., 0.), rect.max - vec2(trailing, 0.)),
            label,
            if enabled {
                text_color()
            } else {
                muted().gamma_multiply(0.8)
            },
            13.5,
        );
        let r = if enabled {
            r.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            r
        };
        let r = r.on_hover_text(hint);
        enabled && r.clicked() && row_release_is_valid(&r)
    }
}
