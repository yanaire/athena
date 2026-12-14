use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Frame, Id, RawInput};

const KINDS: [(Kind, &str, &str, &str); 5] = [
    (Kind::Note, "NOTE", "Note", "참고"),
    (Kind::Tip, "TIP", "Tip", "팁"),
    (Kind::Important, "IMPORTANT", "Important", "중요"),
    (Kind::Warning, "WARNING", "Warning", "경고"),
    (Kind::Caution, "CAUTION", "Caution", "주의"),
];

fn draw(source: &str, owner: Option<(Id, bool)>, width: f32) -> (Id, Vec<(String, Rect)>) {
    let ctx = Context::default();
    let mut next = None;
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 650.))),
        ..Default::default()
    };
    let out = ctx.run(raw, |ctx| {
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                assert!(
                    super::super::render_with_prose(ui, source, None, owner, Default::default())
                        .is_none()
                );
                next = Some(ui.next_auto_id());
            });
    });
    assert!(out.platform_output.commands.is_empty());
    let labels = out
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.galley.rect.translate(t.pos.to_vec2()),
            )),
            _ => None,
        })
        .collect();
    (next.unwrap(), labels)
}

#[test]
fn only_finished_replies_get_one_localized_heading_without_changing_ids() {
    let owner = Id::new("alert");
    for (kind, marker_name, en, ko) in KINDS {
        let source = format!("> [!{marker_name}]\n> **Medium Risk** Changes.\n>\n> Next.");
        assert!(marker(kind, &source));
        for (lang, title, width) in [(Language::English, en, 320.), (Language::Korean, ko, 116.)] {
            activate(lang);
            let (id, mut shown) = draw(&source, Some((owner, true)), width);
            let (old_id, old) = draw(&source, Some((owner, false)), width);
            assert_eq!(id, old_id);
            assert_eq!(shown.len(), old.len() + 1);
            let (label, area) = shown.remove(0);
            assert_eq!(label, title);
            assert!(area.left() >= 0. && area.right() <= width);
            assert!(area.bottom() < shown[0].1.top());
            assert!(shown.iter().map(|s| &s.0).eq(old.iter().map(|s| &s.0)));
            assert_eq!(shown[0].0, "Medium Risk Changes.");
            assert_eq!(draw(&source, None, width), (old_id, old));
        }
    }
    activate(Language::English);
}

#[test]
fn marker_on_its_own_line_only_and_never_nested_or_inside_code() {
    activate(Language::English);
    let id = Id::new("alert");
    let ok = "> [!WARNING]\r\n>\r\n> ### A heading\r\n>\r\n> And a paragraph.";
    let (_, labels) = draw(ok, Some((id, true)), 320.);
    assert_eq!(
        labels.into_iter().map(|p| p.0).collect::<Vec<_>>(),
        ["Warning", "A heading", "And a paragraph."]
    );
    assert!(marker(Kind::Warning, "> [!warning]\n> Body"));
    assert!(!marker(Kind::Note, ok));
    for raw in [
        "> [!NOTE] **same line**",
        "> [!NOTE]x",
        "> [!NOTE] ",
        "> [!NOTE][label]",
        "> > [!NOTE]",
        "[!NOTE]",
    ] {
        assert!(!marker(Kind::Note, raw));
    }
    for raw in [
        "> Quote",
        "> [!NOTE]**same line**",
        "> [!UNKNOWN]\n> Text",
        "> > [!NOTE]\n> > Text",
        "- item\n  > [!NOTE]\n  > Nested",
        "<blockquote>[!NOTE]</blockquote>",
        "~~~\n> [!NOTE]\n~~~",
    ] {
        assert_eq!(
            draw(raw, Some((id, true)), 320.),
            draw(raw, Some((id, false)), 320.),
            "{raw}"
        );
    }
}
