use super::*;
use crate::locale::{Language, activate};

fn canvas(language: Language) -> Context {
    activate(language);
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    ctx
}
fn lines(n: usize) -> String {
    "한글 emoji 📝 line\n".repeat(n - 1) + "HIDDEN END  "
}

#[test]
fn folds_by_measured_height_not_by_characters() {
    for language in [Language::English, Language::Korean] {
        let ctx = canvas(language);
        let short = lines(15);
        let full = lines(16);
        let near = frame(&ctx, 736., &short, true, vec![]);
        assert!(near.body.height() < 352. && near.toggle.is_none());
        assert_eq!(near.displayed, short);
        let folded = frame(&ctx, 736., &full, true, vec![]);
        assert!(folded.body.height() <= 176. && !folded.displayed.is_empty());
        assert!(full.starts_with(&folded.displayed) && !folded.displayed.contains("HIDDEN"));
        let button = folded.toggle.unwrap();
        assert!(folded.bubble.contains_rect(button) && button.top() > folded.body.bottom());
        let soft = "https://example.test/".to_owned() + &"abcdef12345678".repeat(22);
        assert!(frame(&ctx, 736., &soft, true, vec![]).toggle.is_none());
        let narrow = frame(&ctx, 152., &soft, true, vec![]);
        assert!(narrow.bubble.contains_rect(narrow.toggle.unwrap()));
        assert!(soft.starts_with(&narrow.displayed) && narrow.displayed.len() < soft.len());
    }
}

#[test]
fn collapsed_selection_stays_visible_but_copy_and_edit_retain_the_original() {
    let ctx = canvas(Language::English);
    let text = lines(26);
    let show = |events| frame(&ctx, 400., &text, true, events);
    let row = show(vec![]);
    let start = row.body.left_top() + vec2(1., 4.);
    let end = row.body.right_bottom() - vec2(0., 3.);
    show(button(start, true));
    show(vec![Event::PointerMoved(end)]);
    show(button(end, false));
    let selected = show(vec![Event::Copy]);
    assert_eq!(selected.copied.len(), 1);
    assert!(row.displayed.contains(&selected.copied[0]) && !selected.copied[0].contains("HIDDEN"));
    let copy = row.copy.unwrap().center();
    show(button(copy, true));
    let copied = show(button(copy, false));
    assert_eq!(copied.copied, [text.as_str()]);
    assert!(!copied.clicked);
    let edit = copied.edit.unwrap().center();
    show(button(edit, true));
    assert!(show(button(edit, false)).clicked);
    for expanded in [true, false] {
        let point = show(vec![]).toggle.unwrap().center();
        for down in [true, false] {
            let frame = show(button(point, down));
            assert!(!frame.clicked && frame.copied.is_empty());
        }
        let next = show(vec![]);
        assert_eq!(next.displayed == text, expanded);
        assert_eq!(next.displayed.contains("HIDDEN"), expanded);
    }
}

#[test]
fn find_reveals_before_scrolling_and_expansion_is_local_to_the_visit() {
    let ctx = canvas(Language::Korean);
    let text = lines(24);
    let item = prompt(&text);
    let visit = Visit {
        environment: "local",
        thread: "thread",
        generation: 1,
        reveal: false,
    };
    let show = |v, events| render(&ctx, 410., &item, true, v, events);
    let row = show(visit, vec![]);
    let point = row.toggle.unwrap().center();
    show(visit, button(point, true));
    let found = show(
        Visit {
            reveal: true,
            ..visit
        },
        button(point, false),
    );
    assert_eq!(found.displayed, text);
    assert!(!found.clicked && found.copied.is_empty());
    assert_eq!(show(visit, vec![]).displayed, text);
    let new = Visit {
        generation: 2,
        ..visit
    };
    assert_eq!(show(new, vec![]).displayed, row.displayed);
    show(new, button(point, true));
    let other = Visit {
        environment: "other",
        ..new
    };
    show(other, button(point, false));
    assert_eq!(show(other, vec![]).displayed, row.displayed);
    show(other, button(point, true));
    let changed = prompt(&lines(27));
    render(&ctx, 410., &changed, true, other, button(point, false));
    assert_eq!(
        render(&ctx, 410., &changed, true, other, vec![]).displayed,
        row.displayed
    );
    assert!(
        show(
            Visit {
                thread: "another",
                ..visit
            },
            vec![]
        )
        .toggle
        .is_none()
    );
}
