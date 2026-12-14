//! The existing manual fresh-context choice applies to the next send. A
//! restart/queue label can mask it, so show the intent independently. This
//! view does not arm, dismiss, or dispatch anything, or infer capabilities.
use super::*;
use egui::{FontId, Rect, Sense, WidgetInfo, WidgetType, pos2};

const HEIGHT: f32 = 26.;
const GAP: f32 = 6.;

pub(super) fn show(app: &App, ui: &mut Ui, space: &mut Rect) {
    if !app.queue.fresh
        || app.sending.is_some()
        || app.archived
        || app.composer_covered()
        || app.permission_pending()
        || app.awaiting_composer_reply()
        || app.stash_open
    {
        return;
    }
    let Some(target) = app.command_target() else {
        return;
    };
    if app.settings.ready_checkout(&target).is_none()
        || [target.row, &target.detail["thread"]]
            .iter()
            .any(|t| !t["guestShare"].is_null())
    {
        return;
    }
    paint(ui, space);
}

fn paint(ui: &Ui, space: &mut Rect) {
    // Leave the composer, the draft stash control and all tab stops in
    // place. Very short panes keep the existing option in the send menu.
    if space.height() < HEIGHT + GAP + 88. || space.width() < 136. {
        return;
    }
    let mut rect = *space;
    rect.set_top(rect.bottom() - HEIGHT);
    if !ui.clip_rect().contains_rect(rect) {
        return;
    }
    let title = crate::locale::tr(
        "Your next message starts a fresh session",
        "다음 메시지부터 새 세션이 시작됩니다",
    );
    let short = crate::locale::tr("New session", "새 세션");
    let description = crate::locale::tr(
        "Earlier messages stay visible.",
        "이전 대화는 그대로 표시됩니다.",
    );
    let hint = crate::locale::tr(
        "To keep the current session, turn off “Send with fresh context” in the send menu.",
        "현재 세션을 유지하려면 전송 메뉴에서 ‘이전 대화 없이 새 컨텍스트로 전송’을 끄세요.",
    );
    let painter = ui.painter().with_clip_rect(rect);
    let layout =
        |s: &str, color| painter.layout_no_wrap(s.to_owned(), FontId::proportional(12.), color);
    let width = rect.width() - 37.;
    let mut main = layout(title, ink());
    if main.size().x > width {
        main = layout(short, ink());
    }
    if main.size().x > width || main.size().y > HEIGHT - 2. {
        return;
    }
    let size = main.size();
    let x = rect.left() + 27.;
    let y = rect.center().y;
    painter.rect_filled(rect, 6., pale());
    // Small tilted eraser to distinguish this informational notice from
    // the destructive stop/restart controls.
    let origin = pos2(rect.left() + 14., y);
    let edge = Stroke::new(1.3_f32, accent());
    let pts = [
        vec2(-6., 2.),
        vec2(1., -5.),
        vec2(6., 0.),
        vec2(1., 5.),
        vec2(-3., 5.),
    ]
    .map(|offset| origin + offset);
    painter.add(egui::Shape::closed_line(pts.to_vec(), edge));
    painter.line_segment([origin + vec2(-3., -1.), origin + vec2(2., 4.)], edge);
    painter.galley(pos2(x, y - size.y * 0.5), main, ink());
    if rect.width() > 400. {
        let detail = layout(description, muted());
        if size.x + 10. + detail.size().x <= width && detail.size().y <= HEIGHT - 2. {
            painter.galley(
                pos2(x + size.x + 10., y - detail.size().y * 0.5),
                detail,
                muted(),
            );
        }
    }
    let note = ui.interact(rect, ui.id().with("fresh-session-info"), Sense::hover());
    note.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Label, true, format!("{title}. {description}"))
    });
    note.on_hover_text(format!("{title}\n{description}\n{hint}"));
    space.set_bottom(rect.top() - GAP);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notice_reserves_only_scroll_space_and_does_not_take_focus_or_auto_ids() {
        for language in [
            crate::locale::Language::English,
            crate::locale::Language::Korean,
        ] {
            crate::locale::activate(language);
            for (w, h, visible) in [
                (135., 300., false),
                (400., 119., false),
                (136., 120., true),
                (300., 200., true),
                (650., 200., true),
            ] {
                let ctx = egui::Context::default();
                let out = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let editor = crate::commands::composer_id("a");
                        ctx.memory_mut(|m| m.request_focus(editor));
                        let id = ui.next_auto_id();
                        let old = Rect::from_min_size(pos2(20., 20.), vec2(w, h));
                        let mut rect = old;
                        paint(ui, &mut rect);
                        assert_eq!(ui.next_auto_id(), id);
                        assert!(ctx.memory(|m| m.has_focus(editor)));
                        assert_eq!(rect.min, old.min);
                        assert_eq!(rect.right(), old.right());
                        assert_eq!(
                            rect.bottom(),
                            old.bottom() - if visible { HEIGHT + GAP } else { 0. }
                        );
                    });
                });
                assert!(out.platform_output.commands.is_empty());
            }
        }
    }
}
