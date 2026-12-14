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
    painted: Vec<(String, Rect, Rect)>,
}
impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        let mut page = Page::new(Id::new("scope"), &ctx, 1);
        page.content = Some(Search::default());
        Self {
            ctx,
            page,
            now: 0.,
            painted: vec![],
        }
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
        self.painted = out
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    let text = Rect::from_min_size(t.pos, t.galley.size());
                    if t.galley.job.text == "\t 한😀끝  " {
                        assert!(
                            s.clip_rect.y_range().contains(text.center().y),
                            "noninteractive row fragment under header"
                        );
                    }
                    if s.clip_rect.contains(text.center()) {
                        return Some((t.galley.job.text.clone(), text, s.clip_rect));
                    }
                }
                None
            })
            .collect();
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

impl Harness {
    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            assert!(matches!(self.frame(vec![]), Action::None));
        }
    }

    fn title(&self, file: &str) -> Rect {
        let mut labels = self
            .painted
            .iter()
            .filter(|(text, ..)| text.starts_with(file));
        let rect = labels.next().expect("file name visible").1;
        assert!(labels.next().is_none(), "one heading per file");
        rect
    }

    fn ready(&mut self, rows: Value) {
        self.idle(4);
        self.page.query = "line".to_string();
        self.page.results = Results::Loading(12);
        self.page.receive(12, Ok(rows));
        self.idle(10);
    }
}

#[test]
fn long_group_title_stays_visible_at_last_line_and_is_not_an_action() {
    for scale in [1., 1.45, 1.8] {
        let mut h = Harness::new();
        h.ctx.set_pixels_per_point(scale);
        h.ready(data(150));
        let initial = h.title("샘플.txt");
        let count = h.painted.iter().find(|(label, rect, _)| {
            label == "150" && (rect.center().y - initial.center().y).abs() < 2.
        });
        assert!(count.is_some(), "total includes unpainted rows");
        assert!(matches!(h.key(Key::ArrowUp, true), Action::None));
        h.key(Key::ArrowUp, false);
        h.idle(16);
        assert_eq!(h.page.cursor, 149);
        let sticky = h.title("샘플.txt");
        assert!(
            (initial.center().y - sticky.center().y).abs() < 1.,
            "initial {initial:?} sticky {sticky:?} at {scale}"
        );
        assert!(
            h.painted
                .iter()
                .any(|(s, r, _)| s == "150" && r.top() > sticky.bottom())
        );
        assert!(matches!(h.key(Key::Enter, true), Action::Open(149)));
        h.key(Key::Enter, false);
        let pos = sticky.center();
        h.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            assert!(matches!(h.frame(vec![button]), Action::None));
        }
        assert_eq!(h.page.cursor, 149);
    }
}

#[test]
fn next_file_pushes_out_old_title_and_keyboard_wrap_reveals_first_result() {
    let mut grouped = data(150);
    for row in grouped["matches"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .skip(111)
    {
        row["path"] = json!("alternate/next.rs");
    }
    let mut h = Harness::new();
    h.ready(grouped);
    let initial = h.title("샘플.txt");
    h.key(Key::ArrowUp, true);
    h.key(Key::ArrowUp, false);
    h.idle(16);
    let next = h.title("next.rs");
    assert!(
        (initial.center().y - next.center().y).abs() < 1.,
        "initial {initial:?} next {next:?}"
    );
    assert!(!h.painted.iter().any(|(s, ..)| s.starts_with("샘플.txt")));
    h.key(Key::ArrowDown, true);
    h.key(Key::ArrowDown, false);
    h.idle(16);
    let first = h.title("샘플.txt");
    assert!(
        (initial.center().y - first.center().y).abs() < 1.,
        "initial {initial:?} and after wrap {first:?}"
    );
    assert!(
        h.painted
            .iter()
            .any(|(s, r, _)| s == "1" && r.top() > first.bottom())
    );
    assert!(matches!(h.key(Key::Enter, true), Action::Open(0)));
}
