//! The first edit can replace "Saved" with an extra row of controls.
//! egui follows the cursor in the *editing* pass; the header grows one pass later.
//! See egui 0.33.3 widgets/text_edit/builder.rs:761-767 and
//! containers/scroll_area.rs:1027-1099 for cursor tracking and scroll deltas.
use egui::{Event, Id, Key, Rect, Ui, Vec2, text_edit::TextEditOutput, vec2};

#[derive(Default)]
pub(super) struct Follow(Option<Sample>);

struct Sample {
    pass: u64,
    editor: Id,
    cursor: usize,
    height: f32,
    bottom: f32,
    visible: bool,
    pending: bool,
}

impl Follow {
    pub(super) fn observe(&mut self, ui: &Ui, edit: &TextEditOutput, viewport: Rect, allow: bool) {
        let last = self.0.take();
        let response = &edit.response;
        if !allow
            || !response.enabled()
            || !response.has_focus()
            || !ui.is_rect_visible(response.rect)
        {
            return;
        }
        let Some(cursor) = edit.cursor_range.and_then(|r| r.single()) else {
            return;
        };
        let pass = ui.ctx().cumulative_pass_nr();
        let last = last.filter(|p| p.editor == response.id && p.pass.checked_add(1) == Some(pass));
        let row = edit
            .galley
            .pos_from_cursor(cursor)
            .translate(edit.galley_pos.to_vec2());
        let bottom = response.rect.top() + viewport.bottom();
        let visible = row.top() >= bottom - viewport.height() - 1. && row.bottom() <= bottom + 1.;
        let changed = response.changed();
        let pending = changed && last.as_ref().is_some_and(|p| p.visible) && idle(ui, true);
        self.0 = Some(Sample {
            pass,
            editor: response.id,
            cursor: cursor.index,
            height: viewport.height(),
            bottom,
            visible,
            pending,
        });
        if pending {
            ui.ctx().request_repaint();
        } else if let Some(p) = last
            && p.pending
            && !changed
            && p.cursor == cursor.index
            && p.height > viewport.height() + 1.
            && (p.bottom - bottom).abs() <= 1.
            && row.bottom() > bottom
            && row.height() <= viewport.height()
            && idle(ui, false)
        {
            // Only the obscured bottom edge and the editor's existing two-point margin.
            ui.scroll_with_delta(vec2(0., -(row.bottom() - bottom + 2.)));
        }
    }
}

// Respect selection, wheel/inertia, IME and every explicit navigation gesture.
fn idle(ui: &Ui, editing: bool) -> bool {
    ui.input(|i| {
        i.focused
            && !i.pointer.any_down()
            && i.smooth_scroll_delta == Vec2::ZERO
            && i.raw.events.iter().all(|e| match e {
                Event::Key { pressed: false, .. } => true,
                Event::Text(_) | Event::Paste(_) => editing,
                Event::Key { key, modifiers, .. } => {
                    editing
                        && !modifiers.command
                        && !modifiers.alt
                        && !modifiers.ctrl
                        && !matches!(
                            key,
                            Key::Escape
                                | Key::Tab
                                | Key::ArrowLeft
                                | Key::ArrowRight
                                | Key::ArrowUp
                                | Key::ArrowDown
                                | Key::Home
                                | Key::End
                                | Key::PageUp
                                | Key::PageDown
                        )
                }
                _ => false,
            })
    })
}

#[cfg(test)]
mod tests {
    use super::Follow;
    use egui::{
        CentralPanel, Context, Event, Id, Pos2, RawInput, Rect, ScrollArea, TextEdit, vec2,
    };

    #[test]
    fn first_edit_retains_visible_last_line_when_controls_take_a_second_row() {
        let ctx = Context::default();
        let mut follow = Follow::default();
        let editor = Id::new("file-caret-test");
        let mut text = "x\n".repeat(98) + "last";
        let mut saved = 0.;
        let mut offset = 0.;
        for tick in 0..40 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 250.))),
                time: Some(f64::from(tick) / 60.),
                events: if tick == 5 {
                    vec![Event::Text("b".into())]
                } else {
                    Vec::new()
                },
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    // The controls update one pass after the first edit.
                    if text.ends_with('b') {
                        ui.add_space(32.);
                    }
                    let mut area = ScrollArea::vertical().auto_shrink([false, false]);
                    if tick == 0 {
                        area = area.vertical_scroll_offset(5000.);
                    }
                    let output = area.show_viewport(ui, |ui, viewport| {
                        let edit = TextEdit::multiline(&mut text)
                            .id(editor)
                            .code_editor()
                            .show(ui);
                        if tick == 0 {
                            edit.response.request_focus();
                        }
                        follow.observe(ui, &edit, viewport, true);
                    });
                    offset = output.state.offset.y;
                });
            });
            if tick == 4 {
                saved = offset;
            }
        }
        assert!(saved > 0. && offset >= saved + 28.);
        assert!(ctx.memory(|m| m.has_focus(editor)));
        assert!(text.ends_with("lastb"));
    }
}
