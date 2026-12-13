use super::*;
use egui::{Event, FullOutput, Id, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

#[test]
fn explicit_zero_beats_stale_delivery_and_only_absent_or_null_counts_fall_back() {
    let mut t = json!({"pendingBackgroundTasks":[
        {"kind":"subagent"}, {"kind":"command"}, {"kind":"subagent"},
        {"kind":"background_task","awaited":true}, {"kind":"monitor"}
    ]});
    assert_eq!(running_subagents(&t), 2);
    t["runningSubagentCount"] = Value::Null;
    assert_eq!(running_subagents(&t), 2);
    for count in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!("private-id"),
        json!(true),
        json!({}),
    ] {
        t["runningSubagentCount"] = count;
        assert_eq!(running_subagents(&t), 0);
    }
    t["pendingBackgroundTasks"] = json!([]);
    t["runningSubagentCount"] = json!(4);
    assert_eq!(running_subagents(&t), 4);
    assert_eq!(running_subagents(&Value::Null), 0);
}

#[test]
fn archive_titles_never_cross_the_live_list_or_inherit_its_filters() {
    let mut inbox = Inbox {
        view: View::Requests,
        filter: "tag".into(),
        archive_query: "  ExAMPle 검색  ".into(),
        ..Default::default()
    };
    let live = json!({"id":"live","title":"Example 검색"});
    let old = json!({"id":"a","title":"EXAMPLE 검색","archivedAt":"2026-01-01T00:00:00Z","pinnedAt":"now"});
    let new = json!({"id":"b","title":"example 검색","archivedAt":"2026-02-01T00:00:00Z"});
    let key = inbox.sidebar_query(true, "ignored").to_lowercase();
    assert!(inbox.visible(&old, true, &key, 0));
    assert!(!inbox.visible(&old, true, "payload", 0));
    assert!(!inbox.visible(&old, false, &key, 0));
    assert!(!inbox.visible(&live, true, "", 0));
    assert!(inbox.visible(&live, false, "matches message", 0));
    let mut rows = [&old, &new];
    Inbox::sort_archive(&mut rows);
    assert_eq!(rows, [&new, &old]);
    inbox.clear_archive_search(&Context::default());
    assert_eq!(inbox.sidebar_query(true, "ignored"), "");
    assert_eq!(inbox.sidebar_query(false, "live"), "live");
    assert!(!inbox.visible(&live, false, "", 0));
}

const TITLE: &str =
    "긴 제목이 잘려도 대화의 선택과 승인 상태는 유지되어야 합니다 / Long conversation title";

#[derive(Default)]
struct Driver {
    ctx: Context,
    inbox: Inbox,
    shell: Value,
    active: String,
    width: f32,
    cards: bool,
    now: i64,
    search: bool,
    regions: HashMap<String, (Id, Rect)>,
    visits: Vec<(String, String)>,
    menu: Option<String>,
}

impl Driver {
    fn new() -> Self {
        crate::locale::activate(crate::locale::Language::Korean);
        let mut d = Self {
            width: 174.,
            active: "private-a".into(),
            shell: json!({"threads":[
                {"id":"private-a","projectId":"private-p","title":TITLE,"runningSubagentCount":1},
                {"id":"private-b","projectId":"private-q","title":TITLE,"runningSubagentCount":12,
                 "pendingRuntimeRequest":{"kind":"approval","id":"private-req"},"tags":["검토"],
                 "pendingBackgroundTasks":[{"kind":"subagent","taskId":"private-task"}]}
            ]}),
            ..Default::default()
        };
        d.frame(vec![]);
        d
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.inbox.observe(&self.shell, false);
        self.ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 300.))),
                ..Default::default()
            },
            |ctx| {
                self.regions.clear();
                self.menu = None;
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let mut group = rows(&self.shell, "threads")
                            .iter()
                            .filter(|t| self.inbox.visible(t, false, "", clock()))
                            .collect::<Vec<_>>();
                        self.inbox.sort(&mut group, clock());
                        for t in group {
                            let tid = s(t, "id");
                            let r = if self.cards {
                                let layout =
                                    card::Layout::new(&self.shell, t, self.now, self.search);
                                self.inbox
                                    .render_row(ui, t, tid == self.active, Some(layout))
                            } else {
                                self.inbox.row(ui, t, tid == self.active)
                            };
                            self.regions.insert(tid.into(), (r.id, r.rect));
                            if !row_release_is_valid(&r) {
                                continue;
                            }
                            r.context_menu(|ui| {
                                self.menu = Some(tid.to_owned());
                                ui.label("대화 고정");
                            });
                            if r.clicked() {
                                self.visits.push((s(t, "projectId").into(), tid.into()));
                                self.active = tid.into();
                                self.inbox.switched();
                            }
                        }
                    });
            },
        )
    }

    fn key(&mut self, key: Key) -> FullOutput {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let out = self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
        out
    }

    fn mouse(&mut self, pos: Pos2, button: PointerButton, pressed: bool) -> FullOutput {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ])
    }
}

fn texts(out: &FullOutput) -> impl Iterator<Item = &egui::epaint::TextShape> {
    out.shapes.iter().filter_map(|s| match &s.shape {
        Shape::Text(t) => Some(t),
        _ => None,
    })
}

#[test]
fn counts_fit_between_the_elided_title_and_the_dot_in_both_themes() {
    let mut d = Driver::new();
    for dark in [true, false] {
        apply(&d.ctx, dark, [61, 91, 203]);
        for width in [144., 174., 214., 330.] {
            d.width = width;
            for count in [0, 1, 17, 1234, u64::MAX] {
                d.shell["threads"][1]["runningSubagentCount"] = json!(count);
                let out = d.frame(vec![]);
                let row = d.regions["private-b"].1;
                assert_eq!(row.size(), vec2(width, 34.));
                let title = texts(&out)
                    .find(|t| row.contains(t.pos) && t.galley.text() == TITLE)
                    .unwrap();
                assert!(title.galley.elided);
                assert_eq!(title.galley.rows.len(), 1);
                let dot = out
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Circle(c) if row.contains(c.center) => Some(c),
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(dot.fill, Color32::from_rgb(217, 148, 45));
                let bot = out.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Rect(r) if row.contains(r.rect.center()) && r.rect.width() < 12. => {
                        Some(r.rect)
                    }
                    _ => None,
                });
                let number = texts(&out).find(|t| row.contains(t.pos) && t.galley.text() != TITLE);
                if count == 0 {
                    assert!(bot.is_none() && number.is_none());
                } else {
                    let (bot, number) = (bot.unwrap(), number.unwrap());
                    assert_eq!(number.galley.text(), count.to_string());
                    assert!(!number.galley.elided);
                    assert!(title.pos.x + title.galley.size().x < bot.left());
                    assert!(bot.right() < number.pos.x);
                    assert!(number.pos.x + number.galley.size().x < dot.center.x - dot.radius);
                }
                assert!(texts(&out).all(|t| !t.galley.text().contains("private-")));
            }
        }
    }
}

#[test]
fn worker_clicks_select_the_right_project_and_secondary_clicks_only_open_its_menu() {
    let mut d = Driver::new();
    let pos = d.regions["private-b"].1.right_center() - vec2(27., 0.);
    d.mouse(pos, PointerButton::Primary, true);
    let out = d.mouse(pos, PointerButton::Primary, false);
    assert_eq!(d.visits, [("private-q".into(), "private-b".into())]);
    let info = out
        .platform_output
        .events
        .iter()
        .map(|e| e.widget_info())
        .find(|i| i.typ == egui::WidgetType::SelectableLabel)
        .unwrap();
    assert_eq!(info.selected, Some(false));
    assert_eq!(
        info.label.as_deref(),
        Some(format!("{TITLE}\n승인 필요\n서브에이전트 12개 실행 중\n#검토").as_str())
    );
    let out = d.frame(vec![]);
    assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect == d.regions["private-b"].1 && r.fill == pale())));
    let bot = d.regions["private-a"].1.right_center() - vec2(24., 0.);
    d.mouse(bot, PointerButton::Secondary, true);
    d.mouse(bot, PointerButton::Secondary, false);
    d.frame(vec![]);
    assert_eq!(d.menu.as_deref(), Some("private-a"));
    assert_eq!(d.active, "private-b");
    assert_eq!(d.visits.len(), 1);
    d.key(Key::Escape);
    d.frame(vec![]);
    assert!(d.menu.is_none());
    d.mouse(bot, PointerButton::Primary, true);
    d.mouse(bot, PointerButton::Primary, false);
    assert_eq!(d.visits[1], ("private-p".into(), "private-a".into()));
    assert_eq!(d.visits.len(), 2);
}

#[test]
fn tab_focus_tracks_the_same_thread_across_counts_and_approval_reordering() {
    let mut d = Driver::new();
    d.key(Key::Tab);
    let (id, first) = d.regions["private-b"];
    for count in [4, 1, 0] {
        d.shell["threads"][1]["runningSubagentCount"] = json!(count);
        let out = d.frame(vec![]);
        assert_eq!(d.ctx.memory(|m| m.focused()), Some(id));
        assert_eq!(d.regions["private-b"], (id, first));
        assert!(d.inbox.pending(&d.shell["threads"][1]));
        assert!(!d.inbox.attention);
        assert_eq!(
            texts(&out).filter(|t| first.contains(t.pos)).count(),
            if count > 0 { 2 } else { 1 }
        );
    }
    d.shell["threads"][1]["pendingRuntimeRequest"] = Value::Null;
    d.shell["threads"][1]["latestRunCompletedAt"] = json!("2026-06-20T00:05:00Z");
    let out = d.frame(vec![]);
    let row = d.regions["private-b"].1;
    assert!(row.top() > first.top());
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(id));
    assert!(out.shapes.iter().any(
        |s| matches!(&s.shape, Shape::Circle(c) if row.contains(c.center) && c.fill == accent())
    ));
    let out = d.key(Key::Enter);
    assert_eq!(d.visits, [("private-q".into(), "private-b".into())]);
    assert!(
        out.platform_output
            .events
            .iter()
            .any(|e| e.widget_info().label.as_deref()
                == Some(format!("{TITLE}\n읽지 않음\n#검토").as_str()))
    );
}

#[test]
fn hovered_description_tracks_an_older_server_without_disclosing_task_or_run_ids() {
    let mut d = Driver::new();
    d.ctx.style_mut(|style| {
        style.interaction.tooltip_delay = 0.;
        style.interaction.show_tooltips_only_when_still = false;
        style.animation_time = 0.;
    });
    let pos = d.regions["private-b"].1.right_center() - vec2(27., 0.);
    d.shell["threads"][1]["latestRunId"] = json!("private-run");
    d.shell["threads"][1]
        .as_object_mut()
        .unwrap()
        .remove("runningSubagentCount");
    d.frame(vec![Event::PointerMoved(pos)]);
    d.frame(vec![]);
    let out = d.frame(vec![]);
    assert!(texts(&out).any(|t| t.galley.text().contains("서브에이전트 1개 실행 중")));
    assert!(texts(&out).all(|t| !t.galley.text().contains("private-")));
    d.shell["threads"][1]["runningSubagentCount"] = json!(0);
    let out = d.frame(vec![]);
    assert!(texts(&out).all(|t| !t.galley.text().contains("서브에이전트")));
    assert!(texts(&out).any(|t| t.galley.text().contains("승인 필요")));
}

mod cards;

#[test]
fn locale_provides_only_missing_titles_and_never_translates_saved_titles() {
    let ctx = Context::default();
    for (preferences, fallback) in [
        (json!({}), "New thread"),
        (json!({"locale":"ko"}), "새 대화"),
        (json!({"locale":"en"}), "New thread"),
    ] {
        crate::settings::Settings::new(&json!({"preferences":preferences})).apply(&ctx);
        for saved in [
            "New thread",
            "새 대화",
            "  New thread  ",
            "표본 프로젝트",
            "Sample Project",
        ] {
            assert_eq!(title_of(&json!({"title":saved})), saved);
        }
        assert_eq!(title_of(&json!({"id":"private","title":""})), fallback);
        assert_eq!(title_of(&json!({"id":"private"})), fallback);
        assert_eq!(title_of(&Value::Null), "");
    }
}

#[test]
fn window_title_is_local_to_the_profile_and_preserves_activity() {
    use crate::locale::Language::{English, Korean};
    let mut a = Inbox::default();
    let mut b = Inbox::default();
    assert_eq!(
        a.changed_caption(English),
        Some("Athena  |  Unofficial T3 Code fork")
    );
    assert_eq!(
        b.changed_caption(Korean),
        Some("Athena  |  비공식 T3 Code 포크")
    );
    assert_eq!(a.changed_caption(English), None);
    a.raised = true;
    assert_eq!(a.changed_caption(English), Some("● Athena · New activity"));
    assert_eq!(a.changed_caption(Korean), Some("● Athena · 새 활동"));
    assert_eq!(a.changed_caption(Korean), None);
    a.raised = false;
    assert_eq!(
        a.changed_caption(Korean),
        Some("Athena  |  비공식 T3 Code 포크")
    );
    assert_eq!(b.changed_caption(Korean), None);
}
