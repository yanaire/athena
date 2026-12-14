use super::*;
use egui::{Context, Frame, Modifiers, PointerButton, Pos2, RawInput, UiBuilder, pos2};
use serde_json::json;

fn lane(thread: &'static str) -> Lane<'static> {
    Lane {
        environment: "env",
        project: "project",
        thread,
        archived: false,
    }
}
fn rows_for(thread: &str) -> Vec<Value> {
    (0..32)
        .map(|index| {
            json!({
                "id":index.to_string(),"messageId":format!("message-{index}"),"threadId":thread,
                "type":if index%2==0 {"user_message"} else {"assistant_message"},
                "createdBy":if index%2==0 {"user"} else {"agent"},"inputIntent":"turn_start",
                "streaming":false,"text":"A synthetic line of text in the conversation. ".repeat(3),
            })
        })
        .collect()
}
#[test]
fn only_own_unambiguous_rendered_messages() {
    let owner = lane("a");
    let mut items = rows_for("a");
    assert!(owner.row(&items, 0).is_some() && owner.row(&items, 1).is_some());
    assert_eq!(lane("other").row(&items, 1), None);
    for (i, k, v) in [
        (0, "id", json!(" ")),
        (0, "id", json!("2")),
        (0, "context", json!({"guest":{}})),
        (0, "inputIntent", json!("queued_turn")),
        (0, "sourceThreadId", json!("parent")),
        (0, "createdBy", json!("agent")),
        (0, "type", json!("command_execution")),
        (1, "projectId", json!("other")),
        (1, "environmentId", json!("other")),
        (1, "streaming", json!(true)),
        (1, "delivery", json!("async")),
    ] {
        let mut bad = items.clone();
        bad[i][k] = v;
        assert_eq!(owner.row(&bad, i), None, "{k}");
    }
    items.push(json!({"type":"secret_request","id":"1"}));
    assert!(owner.row(&items, 1).is_none());
}

#[test]
fn bounded_recent_threads_only() {
    let mut book = Book::default();
    for n in 0..101 {
        let id = Id::new(n);
        book.remember(
            id,
            Some(Place {
                row: id,
                within: 0.,
            }),
        );
    }
    assert_eq!(book.places.len(), 100);
    assert!(book.enter(Id::new(0), Id::new(1001)).is_none());
    assert!(book.enter(Id::new(1), Id::new(1002)).is_some());
    assert!(book.enter(Id::new(1), Id::new(1002)).is_none());
}

struct Reader {
    ctx: Context,
    scope: Lane<'static>,
    generation: u64,
    items: Vec<Value>,
    width: f32,
    extra: f32,
    font: f32,
    blocked: bool,
}
#[derive(Default)]
struct Seen {
    seek: Option<usize>,
    end_button: Option<Pos2>,
    tops: Vec<f32>,
    offset: f32,
    end: f32,
}
impl Reader {
    fn new() -> Self {
        Self {
            ctx: Context::default(),
            scope: lane("a"),
            generation: 1,
            items: rows_for("a"),
            width: 500.,
            extra: 0.,
            font: 14.,
            blocked: false,
        }
    }
    fn frame(&self, jump: Option<usize>, events: Vec<Event>) -> Seen {
        let mut seen = Seen::default();
        let result = self.ctx.run(
            RawInput {
                time: Some(self.ctx.cumulative_pass_nr() as f64 * 0.1),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 246.))),
                events,
                ..Default::default()
            },
            |ctx| {
                seen = Seen::default();
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        let lane = ui.max_rect().shrink2(vec2(12., 6.));
                        let mut area =
                            ui.new_child(UiBuilder::new().id_salt("messages").max_rect(lane));
                        area.set_clip_rect(lane);
                        let mut reading = Reading::open(
                            &area,
                            self.scope,
                            self.generation,
                            &self.items,
                            !self.blocked && jump.is_none(),
                        );
                        seen.seek = reading.seek.map(|(index, _)| index);
                        let scroll = reading.messages(self.scope.thread, jump.is_some()).show(
                            &mut area,
                            |ui| {
                                ui.add_space(24. + self.extra);
                                for (i, item) in self.items.iter().enumerate() {
                                    let rect = ui
                                        .push_id(s(item, "id"), |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(s(item, "text"))
                                                        .size(self.font),
                                                )
                                                .wrap()
                                                .selectable(true),
                                            );
                                            ui.add_space(12.);
                                        })
                                        .response
                                        .rect;
                                    seen.tops.push(rect.top() - lane.top());
                                    reading.row(ui, i, rect);
                                    if jump == Some(i) {
                                        ui.scroll_to_rect(
                                            rect.translate(vec2(
                                                0.,
                                                ui.spacing().item_spacing.y + 9.,
                                            )),
                                            Some(Align::Min),
                                        );
                                    }
                                }
                                ui.add_space(8.);
                            },
                        );
                        seen.offset = scroll.state.offset.y;
                        seen.end = scroll.content_size.y - scroll.inner_rect.height();
                        timeline_end::show(
                            &mut area,
                            &scroll,
                            Id::new(self.generation),
                            Id::new("editor"),
                            self.blocked || jump.is_some(),
                        );
                        reading.save(&area, self.scope, &self.items, &scroll);
                    });
            },
        );
        assert!(result.platform_output.commands.is_empty());
        seen.end_button = result.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t)
                if t.galley.text() == crate::locale::tr("Scroll to end", "맨 아래로") =>
            {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            _ => None,
        });
        seen
    }
    fn idle(&self) -> Seen {
        self.frame(None, vec![])
    }
    fn read(&self, index: usize) -> Seen {
        self.idle();
        self.frame(Some(index), vec![]);
        let seen = self.idle();
        assert!((seen.tops[index] + 9.).abs() < 1.1);
        seen
    }
    fn away(&mut self) {
        self.generation += 1;
        self.scope = lane("b");
        self.items = rows_for("b");
        let b = self.idle();
        assert_eq!(b.seek, None);
        assert_eq!(b.offset, b.end);
        self.generation += 1;
        self.scope = lane("a");
        self.items = rows_for("a");
    }
}
#[test]
fn revisit_compensates_for_rows_before_prompt_or_answer_once() {
    for index in [6, 7] {
        let mut r = Reader::new();
        let old = r.read(index);
        r.away();
        r.width = 280.;
        r.font = 18.;
        r.extra = 100.;
        r.items
            .insert(0, json!({"id":"earlier","text":"An earlier row"}));
        let arrival = r.idle();
        assert_eq!(arrival.seek, Some(index + 1));
        let restored = r.idle();
        assert!(restored.offset > old.offset + 100.);
        assert!((restored.tops[index + 1] - old.tops[index]).abs() <= 2.);
        assert!(restored.seek.is_none());
        r.items.push(json!({"id":"new","text":"New turn"}));
        assert_eq!(r.idle().offset, restored.offset);
        r.extra += 64.;
        assert_eq!(r.idle().offset, restored.offset);
    }
}
#[test]
fn lower_priority_than_current_input_and_explicit_navigation() {
    for mode in 0..10 {
        let mut r = Reader::new();
        let old = r.read(6);
        r.away();
        r.extra = 128.;
        let mut events = vec![];
        match mode {
            0 => r.blocked = true,
            1 => {
                r.items.remove(6);
            }
            2 => r.items[0]["id"] = json!("6"),
            3 => r.items[6]["messageId"] = json!("replaced"),
            4 => events.push(Event::PointerButton {
                pos: pos2(100., 42.),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }),
            5 => events.push(Event::Ime(egui::ImeEvent::Enabled)),
            6 => r.scope.environment = "other",
            7 => r.scope.project = "other",
            8 => events.extend([
                Event::PointerMoved(pos2(100., 42.)),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., 4.),
                    modifiers: Modifiers::NONE,
                },
            ]),
            _ => {}
        }
        let seen = r.frame((mode == 9).then_some(12), events);
        assert_eq!(seen.seek, None, "{mode}");
        r.blocked = false;
        let next = r.idle();
        assert_eq!(next.seek, None, "{mode}");
        match mode {
            0..=5 => assert_eq!(seen.offset, old.offset),
            6 | 7 => assert_eq!(seen.offset, seen.end),
            8 => assert!(seen.offset < old.offset),
            _ => assert!((next.tops[12] + 9.).abs() < 1.1),
        }
    }
}
#[test]
fn live_end_is_never_a_row_bookmark() {
    let mut r = Reader::new();
    r.idle();
    r.idle();
    r.away();
    for n in 0..3 {
        r.items.push(json!({"id":format!("new-{n}"),"text":"More"}));
        let view = r.idle();
        assert_eq!(view.seek, None);
        assert_eq!(view.offset, view.end);
    }
}
#[test]
fn following_resumes_even_if_we_leave_right_on_the_click() {
    let mut r = Reader::new();
    r.read(6);
    r.idle();
    r.idle();
    let pos = r.idle().end_button.unwrap();
    for pressed in [true, false] {
        r.frame(
            None,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    r.away();
    r.extra = 148.;
    let view = r.idle();
    assert_eq!(view.seek, None);
    assert_eq!(view.offset, view.end);
}
