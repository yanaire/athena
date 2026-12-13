use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Frame, Modifiers, Pos2, RawInput, Shape};

#[derive(Default)]
struct Timeline {
    ctx: Context,
    visit: u64,
    time: f64,
    blocked: bool,
    reveal_reply: Option<usize>,
    turns: usize,
    width: f32,
}

struct Seen {
    gap: f32,
    offset: f32,
    button: Option<Rect>,
}

fn wheel(y: f32) -> Vec<Event> {
    // 4pt trackpad samples avoid inertial mouse-wheel interpolation here.
    let mut events = vec![Event::PointerMoved(egui::pos2(24., 50.))];
    events.extend((0..(y.abs() / 4.) as usize).map(|_| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0., y.signum() * 4.),
        modifiers: Modifiers::NONE,
    }));
    events
}
fn point(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        },
    ]
}

impl Timeline {
    fn new(width: f32) -> Self {
        Self {
            turns: 16,
            width,
            ..Self::default()
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Seen {
        self.time += 0.1;
        let mut offset = 0.;
        let mut gap = 0.;
        let output = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 212.))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        let scroll =
                            messages("thread", self.reveal_reply.is_some()).show(ui, |ui| {
                                ui.add_space(24.);
                                for index in 0..self.turns {
                                    ui.label("Question");
                                    let answer = ui.label("Answer");
                                    if self.reveal_reply == Some(index) {
                                        answer.scroll_to_me(Some(egui::Align::Center));
                                    }
                                }
                                ui.add_space(8.);
                            });
                        show(
                            ui,
                            &scroll,
                            Id::new(self.visit),
                            Id::new("editor"),
                            self.blocked,
                        );
                        offset = State::load(ctx, scroll.id).unwrap().offset.y;
                        gap = scroll.content_size.y - scroll.inner_rect.height() - offset;
                    });
            },
        );
        assert!(output.platform_output.commands.is_empty());
        let button = output.shapes.iter().find_map(|s| {
            if let Shape::Text(t) = &s.shape
                && t.galley.text() == tr("Scroll to end", "맨 아래로")
            {
                Some(t.galley.rect.translate(t.pos.to_vec2()))
            } else {
                None
            }
        });
        Seen {
            gap,
            offset,
            button,
        }
    }

    fn away(&mut self) -> Pos2 {
        let end = self.frame(vec![]);
        assert!(end.gap <= 0.5 && end.button.is_none());
        let first = self.frame(wheel(128.));
        assert!(first.gap > 40. && first.button.is_none());
        assert!(self.frame(vec![]).button.is_none());
        self.frame(vec![]).button.unwrap().center()
    }
}

#[test]
fn away_readers_keep_their_position_until_they_request_the_live_end() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        for width in [152., 408., 736.] {
            let mut timeline = Timeline::new(width);
            let hit = timeline.away();
            assert!(hit.x > 0. && hit.x < width && hit.y < 212.);
            let resting = timeline.frame(vec![]);
            timeline.turns += 4;
            let reading = timeline.frame(vec![]);
            assert_eq!(reading.offset, resting.offset);
            assert!(reading.gap > resting.gap);
            assert!(timeline.frame(point(hit, true)).gap > 40.);
            assert!(timeline.frame(point(hit, false)).gap <= 0.5);
            timeline.turns += 1;
            let following = timeline.frame(vec![]);
            assert!(following.button.is_none() && following.gap <= 0.5);
        }
    }
}

#[test]
fn old_or_interrupted_gestures_never_scroll_a_new_visit() {
    let mut short = Timeline::new(408.);
    short.turns = 1;
    for _ in 0..4 {
        assert!(short.frame(vec![]).button.is_none());
    }
    for action in 0..9 {
        let mut timeline = Timeline::new(408.);
        let hit = timeline.away();
        timeline.frame(point(hit, true));
        let mut release = point(hit, false);
        match action {
            0 => timeline.visit += 2,
            1 => timeline.blocked = true,
            2 => release.extend(wheel(40.)),
            3 => {
                timeline.visit += 1;
                timeline.frame(vec![]);
                timeline.visit += 1;
            }
            4 => {
                timeline.blocked = true;
                timeline.frame(vec![]);
                timeline.blocked = false;
            }
            5 => {
                let mut scroll = wheel(8.);
                scroll[0] = Event::PointerMoved(hit);
                timeline.frame(scroll);
                timeline.frame(vec![]);
                timeline.frame(vec![]);
                timeline.frame(vec![]);
            }
            6 => release.push(Event::Copy),
            7 => release.push(Event::Ime(egui::ImeEvent::Enabled)),
            _ => release = point(hit - vec2(0., 45.), false),
        }
        assert!(timeline.frame(release).gap > 40., "action {action}");
        timeline.blocked = false;
        assert!(timeline.frame(vec![]).gap > 40.);
    }
}

#[test]
fn threshold_and_keyboard_rejoin_follow_without_touching_the_composer() {
    let mut view = Timeline::new(270.);
    view.frame(vec![]);
    view.frame(wheel(40.));
    view.frame(vec![]);
    assert!(view.frame(vec![]).button.is_none());
    view.frame(wheel(4.));
    view.frame(vec![]);
    assert!(view.frame(vec![]).button.is_some());
    let key = |key| {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    };
    // The scroll surface itself is a focusable drag target.
    let mut focused = false;
    for _ in 0..4 {
        let tab = view.frame(key(Key::Tab));
        assert!(tab.gap > 40.);
        let id = view.ctx.memory(|m| m.focused());
        let r = id.and_then(|id| view.ctx.read_response(id));

        if r.is_some_and(|r| {
            r.rect.contains(tab.button.unwrap().center()) && r.sense.senses_click()
        }) {
            focused = true;
            break;
        }
        let mut release = key(Key::Tab);
        if let Event::Key { pressed, .. } = &mut release[0] {
            *pressed = false;
        }
        view.frame(release);
    }
    assert!(focused);
    assert!(view.frame(key(Key::Enter)).gap <= 0.5);
    assert!(view.frame(vec![]).button.is_none());
}

#[test]
fn find_moves_off_the_live_end_for_a_reply_and_survives_new_turns() {
    let mut timeline = Timeline::new(408.);
    timeline.blocked = true;
    timeline.frame(vec![]);
    let end = timeline.frame(vec![]);
    assert!(end.offset > 212. && end.gap.abs() < 1.);
    timeline.reveal_reply = Some(0);
    let found = timeline.frame(vec![]);
    assert!(found.offset < 1. && found.gap > 212.);
    timeline.reveal_reply = None;
    timeline.turns += 8;
    let reading = timeline.frame(vec![]);
    assert!(reading.offset < 1. && reading.gap > found.gap);
    timeline.blocked = false;
    for _ in 0..4 {
        assert!(timeline.frame(vec![]).offset < 1.);
    }
}
