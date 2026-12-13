use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Restore,
    Delete,
}

/// Avoid making the window wider than the screen just to fit the preview.
/// Keep a row's buttons together when stacking the label above them.
pub(super) fn show(ui: &mut Ui, index: usize, draft: &Draft, ready: bool) -> Option<Action> {
    let compact = ui.available_width() < 568.;
    let preview = |ui: &mut Ui| {
        let label = if draft.text.trim().is_empty() {
            tr("Attachments", "첨부 파일")
        } else {
            draft.text.as_str()
        };
        let width = if compact {
            ui.available_width().max(1.)
        } else {
            300.
        };
        ui.add_sized([width, 27.], egui::Label::new(label).truncate())
            .on_hover_text(&draft.text);
    };
    let actions = |ui: &mut Ui| {
        caption(
            ui,
            &message!("Attachments: {}", "첨부 {}", draft.attachments.len()),
        );
        let restore = ui.add_enabled(ready, egui::Button::new(tr("Restore", "복원")));
        let delete = ui.add_enabled(ready, egui::Button::new(tr("Delete", "삭제")));
        if !ui.input(crate::markdown::code_gesture) {
            return None;
        }
        match (restore.clicked(), delete.clicked()) {
            (true, false) if ready => Some(Action::Restore),
            (false, true) if ready => Some(Action::Delete),
            _ => None,
        }
    };
    ui.push_id((index, compact), |ui| {
        if compact {
            preview(ui);
            ui.horizontal_wrapped(actions).inner
        } else {
            ui.horizontal_wrapped(|ui| {
                preview(ui);
                actions(ui)
            })
            .inner
        }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::{Language, activate};
    use egui::{Context, Event, PointerButton, Pos2, RawInput, Rect, Shape};

    fn frame(
        ctx: &Context,
        width: f32,
        ready: bool,
        click: Option<(Pos2, bool)>,
    ) -> ([Pos2; 2], Option<Action>) {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 240.));
        let events = click
            .map(|(pos, pressed)| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Default::default(),
                    },
                ]
            })
            .unwrap_or_default();
        let draft = Draft {
            text: "지우지 마세요 ".repeat(200),
            attachments: vec![Value::Null; 32],
        };
        let mut action = None;
        let out = ctx.run(
            RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    action = show(ui, 0, &draft, ready);
                });
            },
        );
        let points = [tr("Restore", "복원"), tr("Delete", "삭제")].map(|label| {
            out.shapes
                .iter()
                .find_map(|s| {
                    let Shape::Text(t) = &s.shape else {
                        return None;
                    };
                    let rect = Rect::from_min_size(t.pos, t.galley.size());
                    (t.galley.text() == label
                        && screen.contains_rect(rect)
                        && s.clip_rect.expand(0.5).contains_rect(rect))
                    .then_some(rect.center())
                })
                .unwrap_or_else(|| panic!("missing or clipped {label} at {width}"))
        });
        (points, action)
    }

    #[test]
    fn stash_buttons_remain_reachable_and_require_an_enabled_click() {
        for lang in [Language::English, Language::Korean] {
            activate(lang);
            for width in [260., 404., 600.] {
                for (idx, expect) in [Action::Restore, Action::Delete].into_iter().enumerate() {
                    for ready in [false, true] {
                        let ctx = Context::default();
                        let (buttons, action) = frame(&ctx, width, ready, None);
                        assert_eq!(action, None);
                        let pos = buttons[idx];
                        assert_eq!(frame(&ctx, width, ready, Some((pos, true))).1, None);
                        assert_eq!(
                            frame(&ctx, width, ready, Some((pos, false))).1,
                            ready.then_some(expect)
                        );
                    }
                }
            }
        }
        activate(Language::default());
    }

    #[test]
    fn local_stash_warnings_preserve_limits_and_non_ui_messages() {
        activate(Language::English);
        assert!(stash_error(prompt_stash::FULL).contains("100"));
        let err = prompt_stash::plan("demo", 33, 0).unwrap_err();
        assert!(stash_error(err).contains("32"));
        assert_eq!(stash_error("사용자 원문"), "사용자 원문");
        activate(Language::Korean);
        assert_eq!(stash_error(err), err);
        activate(Language::default());
    }
}
