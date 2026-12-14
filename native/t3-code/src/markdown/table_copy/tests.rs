use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

fn row(strings: &[&str]) -> Row {
    strings
        .iter()
        .map(|&s| LayoutJob {
            text: s.to_owned(),
            ..Default::default()
        })
        .collect()
}

#[test]
fn visible_columns_escape_and_align_without_raw_destinations() {
    use Alignment::*;
    let table = [row(&["- col", "# col"]), row(&["- cell", "1. cell"])];
    assert_eq!(
        markdown(&table, &[Left, None]),
        "| - col | # col |\n| --- | --- |\n| - cell | 1. cell |"
    );
    let table = [
        row(&["Name", "수치", "A_B"]),
        row(&["강 | 색", "-1.25", "\"a, b\""]),
        row(&[" ", "1", "two    terms"]),
    ];
    assert_eq!(
        markdown(&table, &[None, Right, Center]),
        "| Name | 수치 | A_B |\n| --- | ---: | :---: |\n| 강 \\| 색 | -1.25 | \"a, b\" |\n|  | 1 | two    terms |"
    );
    assert_eq!(
        comma(&table),
        "Name,수치,A_B\n강 | 색,-1.25,\"\"\"a, b\"\"\"\n,1,two terms"
    );
    let t = [row(&["A", "B", "C"]), row(&["한", "42", "연구"])];
    assert_eq!(
        aligned(&t, &[None, Right, Center], &chat_widths(&t, 3).unwrap()),
        "```\nA    B   C\n--  --  ----\n한  42  연구\n```"
    );
    assert_eq!(width("한A"), Some(3));
    assert!(width("🌍").is_none());
}

#[test]
fn spreadsheet_formulas_never_go_to_csv_and_padding_is_bounded() {
    for text in ["=1", "  +note", " @data", "\t-X", "\u{feff}=3", "＝1"] {
        assert!(!spreadsheet_value(text));
    }
    for text in [" -90 ", "+1.5", "1+2", "12", "Name, Surname", "\"Text\""] {
        assert!(spreadsheet_value(text));
    }
    let mut table = vec![row(&[&"a".repeat(1_024)])];
    table.extend((0..256).map(|_| row(&[""])));
    assert!(chat_widths(&table, 1).is_none());
    assert_eq!(comma(&table).len(), 1280);
}

const SOURCE: &str = "Named reply\n\nName | Units\n:- | -:\n온도 | -2.5\n A, B | 12\n\nEnd.";
struct Seen {
    labels: Vec<(String, Pos2)>,
    copied: Vec<String>,
}
impl Seen {
    fn find(&self, text: &str) -> Option<Pos2> {
        self.labels
            .iter()
            .find_map(|(s, p)| (s == text).then_some(*p))
    }
    fn point(&self, text: &str) -> Pos2 {
        self.find(text)
            .unwrap_or_else(|| panic!("missing {text}: {:?}", self.labels))
    }
}
fn frame(ctx: &Context, source: &str, owner: Option<Id>, done: bool, events: Vec<Event>) -> Seen {
    let out = ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(418., 580.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let action = super::super::render_reply_marked(
                    ui,
                    source,
                    Default::default(),
                    Id::new("code"),
                    done,
                    owner,
                );
                assert_eq!(action, None);
            });
        },
    );
    let labels = out
        .shapes
        .into_iter()
        .filter_map(|s| {
            if let Shape::Text(t) = s.shape {
                Some((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()).center(),
                ))
            } else {
                None
            }
        })
        .collect();
    let copied = out
        .platform_output
        .commands
        .into_iter()
        .map(|cmd| match cmd {
            egui::OutputCommand::CopyText(text) => text,
            _ => panic!("not a text copy"),
        })
        .collect();
    Seen { labels, copied }
}
fn press(pos: Pos2, down: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            pressed: down,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn plain_completed_table_requires_current_owner_and_supports_one_explicit_choice() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        for which in 0..8 {
            let ctx = Context::default();
            crate::theme::apply(&ctx, which % 2 == 0, [61, 91, 203]);
            let owner = Some(Id::new("revision"));
            let tick = |events| frame(&ctx, SOURCE, owner, true, events);
            let trigger = tr("Copy table", "표 복사");
            assert!(
                frame(&ctx, SOURCE, None, true, vec![])
                    .find(trigger)
                    .is_none()
            );
            assert!(
                frame(&ctx, SOURCE, owner, false, vec![])
                    .find(trigger)
                    .is_none()
            );
            for _ in 0..3 {
                assert!(tick(vec![]).copied.is_empty());
            }
            let first = tick(vec![]);
            let at = first.point(trigger);
            assert!(at.y > first.point("12").y && at.y < first.point("End.").y);
            assert!(tick(press(at, true)).copied.is_empty());
            assert!(tick(press(at, false)).copied.is_empty());
            tick(vec![]);
            let menu = tick(vec![]);
            let which_label = match which {
                1 => tr("Copy as CSV", "CSV로 복사"),
                2 => tr("Copy for chat apps", "채팅 앱용으로 복사"),
                _ => tr("Copy as Markdown", "Markdown으로 복사"),
            };
            let point = menu.point(which_label);
            assert!(tick(press(point, true)).copied.is_empty());
            let mut up = press(point, false);
            if which == 4 {
                up.push(Event::Ime(egui::ImeEvent::Commit("다".into())));
            }
            let updated = match which {
                6 => SOURCE.replace("12", "34"),
                7 => SOURCE.replace(":- | -:", ":- | :-"),
                _ => SOURCE.to_owned(),
            };
            let after = frame(
                &ctx,
                &updated,
                if which == 3 {
                    Some(Id::new("replacement"))
                } else {
                    owner
                },
                which != 5,
                up,
            );
            match which {
                0 => assert_eq!(
                    after.copied,
                    ["| Name | Units |\n| --- | ---: |\n| 온도 | -2.5 |\n| A, B | 12 |"]
                ),
                1 => assert_eq!(after.copied, ["Name,Units\n온도,-2.5\n\"A, B\",12"]),
                2 => assert_eq!(
                    after.copied,
                    ["```\nName  Units\n----  -----\n온도   -2.5\nA, B     12\n```"]
                ),
                _ => assert!(after.copied.is_empty()),
            }
            assert!(tick(vec![]).copied.is_empty());
        }
    }
}

#[test]
fn rich_or_ambiguous_cells_keep_existing_table_without_guessing() {
    activate(Language::English);
    let ctx = Context::default();
    for unsupported in [
        "[File](demo.rs)",
        "[a](https://example.test/)",
        "**bold**",
        "`code`",
        "<b>html</b>",
        "![a](x)",
    ] {
        let source = SOURCE.replace("온도", unsupported);
        let f = frame(&ctx, &source, Some(Id::new("revision")), true, vec![]);
        assert!(f.find("Copy table").is_none());
        assert!(f.copied.is_empty());
    }
}
