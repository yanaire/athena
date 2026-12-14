use super::*;
use egui::{Context, Event, Key, Modifiers, RawInput};

fn frame(ctx: &Context, pane: &mut Tools, focus: bool, events: Vec<Event>) -> egui::Id {
    let mut seen = None;
    let _ = ctx.run(
        RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                pane.edit_file(ui, pane.text.split('\n').count());
                let slot = ui.make_persistent_id("project-file-editor");
                let id = ui.data(|d| d.get_temp::<egui::Id>(slot)).unwrap();
                if focus {
                    ui.memory_mut(|m| m.request_focus(id));
                }
                seen = Some(id);
            });
        },
    );
    seen.unwrap()
}

fn pending() -> FileRead {
    FileRead {
        scope: FileScope {
            generation: 3,
            access_at_read: 0,
            environment: "test".into(),
            project: "p".into(),
            cwd: "a".into(),
        },
        path: "other.rs".into(),
        line: None,
    }
}

#[test]
fn replacing_the_document_discards_previous_undo_even_at_the_same_path() {
    for next in ["alpha.rs", "beta.rs"] {
        let ctx = Context::default();
        let mut pane = Tools {
            file: "alpha.rs".into(),
            text: "Original".into(),
            saved: "Original".into(),
            reset_file_editor: true,
            ..Default::default()
        };
        let first = frame(&ctx, &mut pane, true, vec![]);
        let focus = ctx.memory(|m| m.focused());
        assert_eq!(focus, Some(first));
        frame(&ctx, &mut pane, false, vec![Event::Text("-edited".into())]);
        assert!(pane.dirty());
        pane.saved = pane.text.clone();
        pane.file = next.into();
        pane.text = "Read again".into();
        pane.saved = pane.text.clone();
        pane.reset_file_editor = true;
        let second = frame(&ctx, &mut pane, true, vec![]);
        assert_ne!(first, second);
        assert!(egui::TextEdit::load_state(&ctx, first).is_none());
        let key = |pressed| Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        frame(&ctx, &mut pane, false, vec![key(true), key(false)]);
        assert_eq!(pane.text, "Read again");
        assert!(!pane.dirty());
    }
}

#[test]
fn editing_revokes_the_outstanding_read_without_changing_the_current_file() {
    let ctx = Context::default();
    let mut pane = Tools {
        file: "a".into(),
        text: "One".into(),
        saved: "One".into(),
        reset_file_editor: true,
        ..Default::default()
    };
    let id = frame(&ctx, &mut pane, true, vec![]);
    pane.opening = Some(pending());
    assert_eq!(id, frame(&ctx, &mut pane, false, vec![]));
    assert!(pane.opening.is_some());
    assert_eq!(
        id,
        frame(&ctx, &mut pane, false, vec![Event::Text("Two".into())])
    );
    assert!(pane.dirty());
    assert!(pane.opening.is_none());
    assert_eq!(pane.file, "a");
    assert_eq!(pane.saved, "One");
    pane.opening = Some(pending());
    pane.leave_file();
    assert!(pane.opening.is_none());
}

#[test]
fn logical_file_lines_map_to_first_visible_row_after_soft_wraps() {
    let ctx = Context::default();
    let text = format!("{}\n\n{}\r\nlast", "abcdef ".repeat(45), "word ".repeat(26));
    let _ = ctx.run(RawInput::default(), |ctx| {
        let layout = ctx.fonts_mut(|fonts| {
            fonts.layout(
                text.clone(),
                egui::FontId::monospace(13.),
                egui::Color32::WHITE,
                155.,
            )
        });
        let breaks = layout
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.ends_with_newline.then_some(i + 1))
            .collect::<Vec<_>>();
        assert_eq!(breaks.len(), 3);
        assert!(breaks[0] > 5);
        assert_eq!(Tools::line_origin(&layout, 1), Some(layout.rows[0].pos));
        for (i, row) in breaks.iter().enumerate() {
            assert_eq!(
                Tools::line_origin(&layout, i as u64 + 2),
                Some(layout.rows[*row].pos)
            );
        }
        assert_eq!(Tools::line_origin(&layout, 0), None);
        assert_eq!(Tools::line_origin(&layout, 5), None);
    });
}

#[test]
fn wrap_uses_the_same_editor_and_does_not_change_content_or_create_a_write() {
    for preview in [false, true] {
        let ctx = Context::default();
        let text = "let count = 101;\n".repeat(51);
        let mut pane = Tools {
            file: "a.rs".into(),
            text: text.clone(),
            saved: text.clone(),
            preview,
            reset_file_editor: true,
            ..Default::default()
        };
        let id = frame(&ctx, &mut pane, false, vec![]);
        for desired in [true, false] {
            pane.toggle_wrap = true;
            for _ in 0..3 {
                assert_eq!(frame(&ctx, &mut pane, false, vec![]), id);
                assert_eq!(pane.text, text);
                assert!(!pane.dirty());
                assert!(pane.saving.is_none() && pane.opening.is_none());
            }
            assert_eq!(pane.no_wrap, desired);
        }
    }
}
