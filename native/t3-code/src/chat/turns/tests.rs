use super::*;
use crate::{
    chat::timeline_end,
    locale::{Language, activate},
};
use egui::{Context, Frame, Modifiers, Pos2, RawInput, UiBuilder, pos2, scroll_area::State};
use serde_json::json;

fn visit(generation: u64) -> Visit<'static> {
    Visit {
        environment: "env",
        project: "p",
        thread: "a",
        generation,
        clock: (0, 0),
        archived: false,
    }
}

fn question(id: usize) -> Value {
    json!({"type":"user_message","id":id.to_string(),"createdBy":"user","inputIntent":"turn_start","text":"Question"})
}

fn detail(n: usize) -> Value {
    json!({"thread":{"id":"a","projectId":"p"},"turnItems":(0..n).map(question).collect::<Vec<_>>()})
}

#[test]
fn only_unique_rendered_questions_from_this_visit_are_landmarks() {
    let mut data = detail(10);
    let items = data["turnItems"].as_array_mut().unwrap();
    items[0]["id"] = json!("");
    items[1]["threadId"] = json!("other");
    items[2]["projectId"] = json!("other");
    items[3]["environmentId"] = json!("other");
    items[4]["type"] = json!("assistant_message");
    items[4]["id"] = json!("5");
    items[6]["createdBy"] = json!("agent");
    items[7]["inputIntent"] = json!("queued_turn");
    items[7]["runId"] = json!("waiting");
    items[8]["attachments"] = json!([{"name":"sample"}]);
    items[8]["text"] = json!("");
    data["runs"] = json!([{"id":"waiting"}]);
    assert_eq!(
        visit(1).slots(&data),
        vec![(8, Id::new("8")), (9, Id::new("9"))]
    );
    data["thread"]["projectId"] = json!("other");
    assert!(visit(1).slots(&data).is_empty());
}

#[test]
fn first_visible_question_or_the_answer_being_read_without_wrapping() {
    let row = |y| Rect::from_min_size(pos2(0., y), vec2(42., 40.));
    let view = Rect::from_min_size(Pos2::ZERO, vec2(430., 240.));
    assert_eq!(current(&[row(-14.), row(80.)], view), Some(0));
    assert_eq!(current(&[row(-15.), row(80.), row(137.)], view), Some(1));
    assert_eq!(current(&[row(-15.), row(240.)], view), Some(0));
    assert_eq!(current(&[row(270.)], view), None);
    let inset = |x| Rect::from_min_max(pos2(x, 0.), view.max);
    for n in 0..2 {
        assert!(buttons(view, inset(48.), n).is_none());
    }
    assert!(buttons(view, inset(12.), 6).is_none());
    assert!(
        buttons(
            view,
            Rect::from_min_size(pos2(48., 0.), vec2(320., 62.)),
            20
        )
        .is_none()
    );
    for (left, right) in [(256., 1024.), (208., 840.)] {
        let canvas = Rect::from_min_max(pos2(left, 52.), pos2(right, 400.));
        let lane = canvas.shrink2(vec2(48., 0.));
        for n in [2, 16, 500] {
            for r in buttons(canvas, lane, n).unwrap() {
                assert_eq!(r.left() - canvas.left(), 26.);
                assert_eq!(lane.left() - r.right(), 2.);
                assert!(canvas.contains_rect(r));
            }
        }
    }
}

#[derive(Default)]
struct Reader {
    ctx: Context,
    generation: u64,
    blocked: bool,
    data: Value,
    reveal: Option<usize>,
    bottom: f32,
    compact: bool,
}

#[derive(Default)]
struct Seen {
    offset: f32,
    tops: Vec<f32>,
    arrows: Option<[Rect; 2]>,
    consumed: bool,
    planned: Option<usize>,
    last: Option<Last>,
    end: f32,
}

impl Reader {
    fn new() -> Self {
        let r = Self {
            data: detail(10),
            ..Default::default()
        };
        r.frame(vec![]);
        r.frame(vec![]);
        r
    }

    fn frame(&self, events: Vec<Event>) -> Seen {
        let mut seen = Seen::default();
        let result = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 320.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |canvas| {
                        let lane = canvas.max_rect().shrink2(vec2(48., 0.));
                        let mut area =
                            canvas.new_child(UiBuilder::new().id_salt("messages").max_rect(lane));
                        area.set_clip_rect(lane);
                        let blocked = self.blocked || self.reveal.is_some();
                        let mut turns = Turns::begin(
                            canvas,
                            &area,
                            &self.data,
                            visit(self.generation),
                            blocked,
                        );
                        seen.arrows = turns.as_ref().map(|t| t.buttons);
                        seen.consumed = turns.as_ref().is_some_and(Turns::jumping);
                        let scroll =
                            timeline_end::messages("a", seen.consumed || self.reveal.is_some())
                                .show(&mut area, |ui| {
                                    ui.add_space(24.);
                                    for (i, row) in rows(&self.data, "turnItems").iter().enumerate()
                                    {
                                        let response = ui
                                            .push_id(s(row, "id"), |ui| ui.label("Question"))
                                            .response;
                                        seen.tops.push(response.rect.top());
                                        if let Some(nav) = turns.as_mut() {
                                            nav.row(ui, i, response.rect);
                                        }
                                        if self.reveal == Some(i) {
                                            response.scroll_to_me(Some(Align::Center));
                                        }
                                        ui.add_space(if self.compact { 68. } else { 172. });
                                    }
                                    ui.add_space(self.bottom + 8.);
                                });
                        timeline_end::show(
                            &mut area,
                            &scroll,
                            Id::new(self.generation),
                            Id::new("composer"),
                            blocked,
                        );
                        if let Some(nav) = turns {
                            let slot = nav.slot;
                            nav.show(canvas, &scroll, Id::new("composer"));
                            seen.last = ctx.data(|d| d.get_temp::<Last>(slot));
                            seen.planned = seen.last.and_then(|l| l.jump);
                        }
                        seen.offset = State::load(ctx, scroll.id).unwrap().offset.y;
                        seen.end = scroll.content_size.y - scroll.inner_rect.height();
                    });
            },
        );
        assert!(result.platform_output.commands.is_empty());
        seen
    }
    fn press(&self) -> Pos2 {
        let hit = self.frame(vec![]).arrows.unwrap()[0].center();
        self.frame(point(hit, true));
        hit
    }
}

fn point(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            button: PointerButton::Primary,
            pressed,
            pos,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn pointer_moves_once_and_keeps_the_reader_away_from_the_live_end() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        let mut r = Reader::new();
        let hit = r.press();
        let before = r.frame(point(hit, false));
        let dest = before.planned.unwrap();
        assert_eq!(before.offset, before.end);
        assert_eq!(dest + 1, before.last.unwrap().current);
        let moved = r.frame(vec![]);
        assert!(moved.consumed && moved.offset < before.offset);
        let after = r.frame(vec![]);
        assert!(!after.consumed);
        assert!((after.tops[dest] - INSET).abs() <= 1.);
        r.bottom += 390.;
        assert_eq!(r.frame(vec![]).offset, after.offset);
        let next = after.arrows.unwrap()[1].center();
        r.frame(point(next, true));
        assert_eq!(r.frame(point(next, false)).planned, Some(dest + 1));
        assert!(r.frame(vec![]).consumed);
        assert!((r.frame(vec![]).tops[dest + 1] - INSET).abs() <= 1.);
    }
}

#[test]
fn competing_input_and_stale_targets_cannot_scroll() {
    for mode in 0..9 {
        let mut r = Reader::new();
        let hit = r.press();
        let mut release = point(hit, false);
        match mode {
            0 => {
                r.generation = 1;
                r.frame(vec![]);
                r.generation = 0;
            }
            1 => {
                r.blocked = true;
                r.frame(vec![]);
                r.blocked = false;
            }
            2 => release.push(Event::Copy),
            3 => release.push(Event::Ime(egui::ImeEvent::Enabled)),
            4 => release.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., 4.),
                modifiers: Modifiers::NONE,
            }),
            5 => release = point(hit + vec2(0., 48.), false),
            _ => {}
        }
        let clicked = r.frame(release);
        assert_eq!(clicked.planned.is_some(), mode >= 6, "{mode}");
        match mode {
            6 => r.data["turnItems"][clicked.planned.unwrap()]["id"] = json!("replaced"),
            7 => r.reveal = Some(1),
            8 => r.blocked = true,
            _ => {}
        }
        let checked = r.frame(vec![]);
        assert!(!checked.consumed);
        if mode == 7 {
            assert!(checked.offset < clicked.offset);
        } else {
            assert_eq!(checked.offset, clicked.offset);
        }
        r.reveal = None;
        r.blocked = false;
        assert!(!r.frame(vec![]).consumed);
    }
}

fn key(key: Key, pressed: bool) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

#[test]
fn no_global_key_and_one_explicit_tab_activation() {
    for k in [Key::Enter, Key::Space] {
        let r = Reader::new();
        assert!(r.frame(key(k, true)).planned.is_none());
        r.frame(key(k, false));
        let mut found = false;
        for _ in 0..5 {
            let frame = r.frame(key(Key::Tab, true));
            assert!(frame.planned.is_none());
            r.frame(key(Key::Tab, false));
            let id = r.ctx.memory(|m| m.focused());
            if id
                .and_then(|id| r.ctx.read_response(id))
                .is_some_and(|response| response.rect == frame.arrows.unwrap()[0])
            {
                found = true;
                break;
            }
        }
        assert!(found);
        let mut events = key(k, true);
        if k == Key::Space {
            events.push(Event::Text(" ".into()));
        }
        let sent = r.frame(events);
        assert!(sent.planned.is_some());
        assert!(r.frame(key(k, false)).consumed);
        assert!(!r.frame(vec![]).consumed);
    }
}

#[test]
fn next_is_inactive_at_the_exact_end_not_the_follow_threshold() {
    for delta in [0., 1., 2., 40.] {
        let r = Reader {
            data: detail(12),
            compact: true,
            ..Default::default()
        };
        r.frame(vec![]);
        r.frame(vec![]);
        let mut events = vec![Event::PointerMoved(pos2(230., 130.))];
        let mut left = delta;
        while left > 0. {
            events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., f32::min(4., left)),
                modifiers: Modifiers::NONE,
            });
            left -= 4.;
        }
        r.frame(events);
        let before = r.frame(vec![]);
        assert!((before.end - before.offset - delta).abs() < 0.25);
        let next = before.arrows.unwrap()[1].center();
        assert!(before.last.unwrap().current < 11);
        r.frame(point(next, true));
        assert_eq!(
            r.frame(point(next, false)).planned.is_some(),
            delta > 1.,
            "{delta}"
        );
    }
}
