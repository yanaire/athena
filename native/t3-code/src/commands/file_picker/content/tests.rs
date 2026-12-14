use super::super::{Action, Page};
use super::*;
use egui::{Context, Event, Id, Key, Modifiers, RawInput, Rect};

fn data(count: usize) -> Value {
    let rows: Vec<_> = (1..=count)
        .map(|n| {
            json!({"path":"demo/샘플.txt","lineNumber":n,
        "lineContent":"\t 한😀끝  ","matchRanges":[{"start":2,"end":3},{"start":3,"end":5}]})
        })
        .collect();
    json!({"matches":rows,"truncated":false})
}

#[test]
fn unit_offsets_keep_tabs_and_unicode_and_merge_adjacent_marks() {
    let mut search = Search::default();
    let mut model = data(2);
    model["matches"][1]["path"] = json!("notes.txt");
    let rows = search.rows(&model).unwrap();
    let line = rows[0].hit.as_ref().unwrap();
    assert_eq!(line.line, 1);
    assert_eq!(line.snippet, "\t 한😀끝  ");
    assert_eq!(line.marks.len(), 1);
    assert_eq!(&line.snippet[line.marks[0].clone()], "한😀");
    assert_eq!(line.heading, 1);
    assert_eq!(search.files, 2);
    model["matches"][0]["matchRanges"][1]["end"] = json!(4);
    assert!(search.rows(&model).is_none());
    model["matches"][0]["matchRanges"][1]["end"] = json!(100);
    assert!(search.rows(&model).is_none());
    model["matches"][0]["matchRanges"] = json!([]);
    assert!(search.rows(&model).is_none());
}

#[test]
fn groups_only_ordered_unique_relative_paths_and_real_positive_rows() {
    let mut search = Search::default();
    for (field, value) in [
        ("path", json!("../note.txt")),
        ("path", json!("demo/../note.txt")),
        ("path", json!("C:/file")),
        ("path", json!("a\\b")),
        ("lineNumber", json!(0)),
        ("lineNumber", json!(1)),
        ("lineNumber", json!(null)),
        ("lineNumber", json!(u64::MAX)),
        ("lineContent", json!("a\nb")),
        ("matchRanges", json!([{"start":3,"end":2}])),
    ] {
        let mut invalid = data(2);
        invalid["matches"][1][field] = value;
        assert!(search.rows(&invalid).is_none());
    }
    assert!(search.rows(&json!({"entries":[]})).is_none());
    assert!(search.rows(&data(501)).is_none());
    let mut model = data(500);
    model["truncated"] = json!(true);
    let rows = search.rows(&model).unwrap();
    assert!(search.truncated);
    assert_eq!(search.files, 1);
    assert_eq!(rows[0].hit.as_ref().unwrap().heading, 500);
    assert_eq!(rows[1].hit.as_ref().unwrap().heading, 0);
    assert_eq!(search.window(0, 500), 100);
    assert_eq!(search.window(499, 500), 500);
    model["matches"][1]["path"] = json!("a.txt");
    assert!(search.rows(&model).is_none());
}

#[test]
fn flags_and_literal_spaces_go_to_the_existing_contents_method() {
    for i in 0..8 {
        let mut search = Search {
            case: i & 1 != 0,
            whole: i & 2 != 0,
            regex: i & 4 != 0,
            ..Default::default()
        };
        assert_eq!(
            search.request("/offline", "  [α \t"),
            json!({"cwd":"/offline","query":"  [α \t","limit":500,
            "caseSensitive":i&1!=0,"wholeWord":i&2!=0,"useRegex":i&4!=0})
        );
        let mut data = data(2);
        data["regexFallbackError"] = json!("arbitrary provider detail");
        assert_eq!(search.rows(&data).is_some(), search.regex);
        assert_eq!(search.fallback, search.regex);
    }
}

struct Harness {
    ctx: Context,
    page: Page,
    now: f64,
}
impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        let mut page = Page::new(Id::new("scope"), &ctx, 1);
        page.content = Some(Search::default());
        Self { ctx, page, now: 0. }
    }
    fn frame(&mut self, events: Vec<Event>) -> Action {
        self.now += 0.05;
        let mut action = Action::None;
        let out = self.ctx.run(
            RawInput {
                time: Some(self.now),
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(360., 620.))),
                ..Default::default()
            },
            |ctx| {
                action = self.page.render(ctx, "Sample", false);
            },
        );
        assert!(out.platform_output.commands.is_empty());
        action
    }
    fn key(&mut self, key: Key, pressed: bool) -> Action {
        self.frame(vec![Event::Key {
            key,
            pressed,
            modifiers: Modifiers::NONE,
            repeat: false,
            physical_key: Some(key),
        }])
    }
}

#[test]
fn no_blank_request_and_pending_or_replaced_rows_cannot_open() {
    let mut h = Harness::new();
    assert_eq!(h.page.command(), "projectSearch.toggle");
    for _ in 0..3 {
        assert!(matches!(h.frame(vec![]), Action::None));
    }
    h.frame(vec![Event::Text("  ".to_owned())]);
    for _ in 0..5 {
        assert!(matches!(h.frame(vec![]), Action::None));
    }
    h.frame(vec![Event::Text("한 ".to_owned())]);
    assert_eq!(h.page.query, "  한 ");
    for _ in 0..2 {
        assert!(matches!(h.frame(vec![]), Action::None));
    }
    assert!(matches!(h.frame(vec![]), Action::Search));
    h.page.results = Results::Loading(10);
    h.page.receive(9, Ok(data(1)));
    assert!(matches!(h.page.results, Results::Loading(10)));
    h.key(Key::Enter, true);
    h.key(Key::Enter, false);
    h.page.receive(10, Ok(data(150)));
    assert!(matches!(h.key(Key::Enter, true), Action::None));
    h.key(Key::Enter, false);
    h.key(Key::ArrowUp, true);
    assert_eq!(h.page.cursor, 149);
    h.key(Key::ArrowUp, false);
    for _ in 0..12 {
        h.frame(vec![]);
    }
    assert!(matches!(h.key(Key::Enter, true), Action::Open(149)));
    h.key(Key::Enter, false);
    h.key(Key::ArrowDown, true);
    assert_eq!(h.page.cursor, 0);
    h.key(Key::ArrowDown, false);
    h.frame(vec![Event::Text("새".to_owned())]);
    assert_eq!(h.page.query, "  한 새");
    assert!(matches!(h.page.results, Results::New));
    assert!(matches!(h.key(Key::Enter, true), Action::None));
}

#[test]
fn too_long_queries_count_utf16_and_spaces_but_do_not_search() {
    let mut h = Harness::new();
    h.frame(vec![]);
    h.frame(vec![]);
    h.frame(vec![Event::Paste("😀".repeat(128))]);
    assert!(matches!(h.page.results, Results::New));
    h.frame(vec![Event::Text(" ".to_string())]);
    for _ in 0..6 {
        assert!(matches!(h.frame(vec![]), Action::None));
    }
    assert!(matches!(h.page.results, Results::TooLong));
}
