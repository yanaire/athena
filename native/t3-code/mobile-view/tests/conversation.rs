use egui::{
    CentralPanel, Context, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect,
    Shape, Vec2, WidgetType, output::OutputEvent, pos2, vec2,
};
use std::time::Duration;
use t3_mobile_state::{
    history::{Button, Head},
    timeline::*,
    *,
};
use t3_mobile_view::conversation::{Conversation, Intent};

fn live(key: &ThreadKey) -> Frame<'_> {
    Frame {
        key,
        environment: None,
        read: Readiness {
            loading_connections: false,
            registered: true,
            cache_read: true,
            connection: Connection::Connected,
            shell: Shell::Live,
            shell_error: false,
            detail: Detail::Live,
            detail_error: None,
        },
        selected: Some(Selection {
            key,
            archived_or_deleted: false,
        }),
        listed: true,
        removed_by_shell: false,
        focused: true,
        has_inspector: false,
    }
}
fn at<T>(key: &ThreadKey, value: T) -> Scoped<'_, T> {
    Scoped { key, value }
}
fn empty(key: &ThreadKey) -> Snapshot<'_> {
    Snapshot {
        key,
        entries: &[],
        runs: &[],
        notices: None,
        suggestions: &[],
    }
}
fn user<'a>(id: &'a str, text: &'a str) -> Message<'a> {
    Message {
        id,
        content: Body::Text(text),
        sender: Sender::User {
            creator: Creator::Human,
            steer: false,
        },
        attachments: false,
    }
}
fn reply<'a>(id: &'a str, text: &'a str) -> Message<'a> {
    Message {
        sender: Sender::Assistant {
            streaming: false,
            cancelled: false,
        },
        ..user(id, text)
    }
}

struct Screen {
    ctx: Context,
    app: MobileState,
    visit: Visit<ThreadKey>,
    reader: Visit<Reader>,
    scope: u64,
    size: Vec2,
    scale: f32,
    back: bool,
    history: bool,
}
impl Screen {
    fn new(reader: Reader) -> Self {
        let mut app = MobileState::default();
        assert!(app.try_hide_splash(Duration::ZERO, true, Some(&[])));
        let visit = app.open_thread(
            ThreadKey::new("private-env", "private-thread").unwrap(),
            Origin::Explicit,
        );
        assert!(app.observe(&visit, Duration::ZERO, &live(visit.key())));
        let reader = app.bind_timeline(&visit, reader).unwrap();
        Self {
            ctx: Context::default(),
            app,
            visit,
            reader,
            scope: 1,
            size: vec2(390., 844.),
            scale: 1.,
            back: true,
            history: true,
        }
    }

    fn run(
        &mut self,
        snapshot: &Snapshot<'_>,
        local: Option<&LocalRead<'_>>,
        events: Vec<Event>,
    ) -> (Result<Option<Intent>, FeedError>, FullOutput) {
        let mut action = Ok(None);
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        let output = self.ctx.run(raw, |ctx| {
            CentralPanel::default()
                .frame(egui::Frame::NONE.fill(ctx.style().visuals.panel_fill))
                .show(ctx, |ui| {
                    action = Conversation {
                        scope: self.scope,
                        reader: &self.reader,
                        title: "Demo title",
                        subtitle: "Office",
                        text_scale: self.scale,
                        back: self.back,
                        history: self.history,
                    }
                    .show(
                        ui,
                        &mut self.app,
                        Snapshot { ..*snapshot },
                        local.map(|r| LocalRead { ..*r }),
                    );
                });
        });
        assert!(output.platform_output.commands.is_empty());
        (action, output)
    }
    fn render(&mut self, snapshot: &Snapshot<'_>, local: Option<&LocalRead<'_>>) -> FullOutput {
        let mut out = None;
        for _ in 0..3 {
            let (action, output) = self.run(snapshot, local, vec![]);
            assert_eq!(action, Ok(None));
            out = Some(output);
        }
        out.unwrap()
    }
    fn click(
        &mut self,
        snapshot: &Snapshot<'_>,
        pos: Pos2,
    ) -> (Result<Option<Intent>, FeedError>, FullOutput) {
        let events = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        assert_eq!(self.run(snapshot, None, events(true)).0, Ok(None));
        self.run(snapshot, None, events(false))
    }
    fn key(
        &mut self,
        snapshot: &Snapshot<'_>,
        key: Key,
    ) -> (Result<Option<Intent>, FeedError>, FullOutput) {
        self.run(
            snapshot,
            None,
            [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key,
                    pressed,
                    physical_key: None,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .collect(),
        )
    }
}
fn labels(out: &FullOutput) -> impl Iterator<Item = (&str, Rect)> {
    out.shapes.iter().filter_map(|shape| match &shape.shape {
        Shape::Text(node) if !node.galley.text().is_empty() => Some((
            node.galley.text(),
            node.galley.rect.translate(node.pos.to_vec2()),
        )),
        _ => None,
    })
}
fn location(out: &FullOutput, label: &str) -> Rect {
    labels(out)
        .find(|(s, _)| *s == label)
        .unwrap_or_else(|| panic!("Missing {label}: {:?}", labels(out).collect::<Vec<_>>()))
        .1
}
fn count(out: &FullOutput, label: &str) -> usize {
    labels(out).filter(|(s, _)| *s == label).count()
}

#[test]
fn real_message_bubbles_keep_user_grouping_left_replies_and_no_prompt_envelope() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let steer = Sender::User {
        creator: Creator::Human,
        steer: true,
    };
    let msgs=[
        Message{sender:steer,..user("a","First")},
        Message{sender:steer,..user("b","Follow-up")},
        reply("c","Two lines\nin this answer."),
        Message{sender:Sender::User{creator:Creator::Guest{name:"Guest A",words:"My own words"},steer:false},..user("d","private envelope")},
        Message{content:Body::Structured,..user("e","private context")},
        Message{attachments:true,..user("f","[User attached one or more files without additional text. Respond using the conversation context and the attached files.]")},
        user("g","t3-context: literal example"),
        Message{sender:Sender::Assistant{streaming:false,cancelled:true},..reply("h","")},
        Message{sender:Sender::Assistant{streaming:true,cancelled:false},..reply("i","")},
    ].map(|m|at(&key,Entry::Message(m)));
    let input = Snapshot {
        entries: &msgs,
        ..empty(&key)
    };
    let out = screen.render(&input, None);
    assert_eq!(count(&out, "Steer"), 1);
    assert_eq!(count(&out, "Attachment"), 1);
    assert_eq!(count(&out, "Guest · Guest A"), 1);
    assert_eq!(count(&out, "My own words"), 1);
    assert_eq!(count(&out, "Context attached"), 1);
    assert_eq!(count(&out, "t3-context: literal example"), 1);
    assert_eq!(count(&out, "Responding…"), 1);
    assert!(labels(&out).all(|(s, _)| !s.contains("private") && !s.contains("User attached")));
    let first = location(&out, "First");
    let second = location(&out, "Follow-up");
    let answer = location(&out, "Two lines\nin this answer.");
    assert!((first.right() - second.right()).abs() < 1.1);
    assert!(first.left() > 250. && answer.left() < 21.);
    assert!(first.bottom() < second.top() && second.bottom() < answer.top());
    assert_eq!(screen.click(&input, second.center()).0, Ok(None));
}

#[test]
fn stale_visitor_guest_offscreen_and_foreign_snapshot_do_not_paint_even_the_header() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let msgs = [at(&key, Entry::Message(user("a", "Private transcript")))];
    let input = Snapshot {
        entries: &msgs,
        ..empty(&key)
    };
    assert_eq!(count(&screen.render(&input, None), "Private transcript"), 1);
    let foreign = ThreadKey::new("foreign", "private-thread").unwrap();
    let other = [at(
        &foreign,
        Entry::Message(user("a", "Foreign transcript")),
    )];
    let (action, out) = screen.run(
        &Snapshot {
            entries: &other,
            ..empty(&key)
        },
        None,
        vec![],
    );
    assert_eq!(action, Err(FeedError::WrongThread));
    assert_eq!(labels(&out).count(), 0);
    let original = screen.reader.clone();
    assert!(
        screen
            .app
            .bind_timeline(&screen.visit, Reader::Guest)
            .is_none()
    );
    let assert_hidden = |screen: &mut Screen| {
        let (action, out) = screen.run(&input, None, vec![]);
        assert_eq!(action, Err(FeedError::StaleVisit));
        assert_eq!(labels(&out).count(), 0);
    };
    assert_hidden(&mut screen);
    let binding = screen
        .app
        .bind_timeline(&screen.visit, Reader::Operator)
        .unwrap();
    screen.reader = original;
    assert_hidden(&mut screen);
    screen.reader = binding;
    assert!(screen.app.observe(
        &screen.visit,
        Duration::ZERO,
        &Frame {
            focused: false,
            ..live(&key)
        }
    ));
    assert_hidden(&mut screen);
    screen.app.open_thread(foreign, Origin::Explicit);
    assert_hidden(&mut screen);
    screen.app.home();
    assert_hidden(&mut screen);
}

#[test]
fn operator_pending_fold_and_receipt_never_duplicate_or_offer_implicit_actions() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let local = LocalMessage {
        id: "q",
        content: Body::Text("Waiting"),
        attachments: false,
    };
    let queued = [at(&key, local)];
    let mut state = LocalRead {
        queued: &queued,
        ..LocalRead::empty(&key)
    };
    let out = screen.render(&empty(&key), Some(&state));
    assert_eq!(count(&out, "Waiting"), 1);
    assert_eq!(count(&out, "Pending"), 1);
    assert_eq!(count(&out, "Sending…"), 1);
    state.zen = true;
    let out = screen.render(&empty(&key), Some(&state));
    assert_eq!(count(&out, "Pending"), 1);
    assert_eq!(count(&out, "Sending…"), 1);
    let acknowledged = [at(
        &key,
        Receipt {
            message: local,
            sequence: Some(2),
        },
    )];
    let receipt = LocalRead {
        acknowledged: &acknowledged,
        sequence: 1,
        ..LocalRead::empty(&key)
    };
    let out = screen.render(&empty(&key), Some(&receipt));
    assert_eq!(count(&out, "Starting…"), 1);
    assert_eq!(count(&out, "Sending…"), 0);
    let live = [at(&key, Entry::Message(user("q", "Waiting")))];
    let out = screen.render(
        &Snapshot {
            entries: &live,
            ..empty(&key)
        },
        Some(&receipt),
    );
    assert_eq!(count(&out, "Waiting"), 1);
    assert_eq!(count(&out, "Starting…"), 0);
    assert_eq!(count(&out, "Pending"), 0);
}

#[test]
fn simultaneous_notices_eligible_setup_and_private_guest_words_have_distinct_boundaries() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let messages = [
        Entry::Message(user("q", "workspace_preparation_failed")),
        Entry::Preparation {
            run_id: Some("run"),
            evidence: Evidence::FailedError {
                code: "workspace_preparation_failed",
            },
        },
        Entry::Message(user("c", "/compact")),
    ]
    .map(|m| at(&key, m));
    let runs = [at(
        &key,
        Run {
            id: "run",
            state: RunState::Failed,
            started: false,
            preparation: Preparation::Worktree,
        },
    )];
    let suggestions = [at(
        &key,
        Suggestion {
            pending: true,
            guest_name: Some("Visitor"),
            words: "Private question",
        },
    )];
    let mut input = Snapshot {
        entries: &messages,
        runs: &runs,
        notices: Some(at(
            &key,
            Notices {
                pending_approvals: 2,
                pending_input: true,
            },
        )),
        suggestions: &suggestions,
        ..empty(&key)
    };
    let out = screen.render(&input, None);
    for label in [
        "2 approvals needed",
        "Input needed",
        "Workspace preparation · Retry available",
        "Private question",
        "Guest · Visitor",
        "Pending approval",
        "Context compaction",
    ] {
        assert_eq!(count(&out, label), 1, "{label}");
        assert_eq!(
            screen.click(&input, location(&out, label).center()).0,
            Ok(None)
        );
    }
    assert_eq!(count(&out, "/compact"), 0);
    screen.reader = screen
        .app
        .bind_timeline(&screen.visit, Reader::Observer)
        .unwrap();
    let (result, out) = screen.run(&input, None, vec![]);
    assert_eq!(result, Err(FeedError::PrivateSuggestions));
    assert_eq!(labels(&out).count(), 0);
    input.suggestions = &[];
    let (result, out) = screen.run(&input, Some(&LocalRead::empty(&key)), vec![]);
    assert_eq!(result, Err(FeedError::PrivatePending));
    assert_eq!(labels(&out).count(), 0);
    let out = screen.render(&input, None);
    assert_eq!(count(&out, "Read only"), 1);
    assert_eq!(count(&out, "Workspace preparation"), 1);
    assert!(labels(&out).all(|(s, _)| !s.contains("Retry") && !s.contains("Visitor")));
}

#[test]
fn earlier_is_pressed_explicitly_loading_does_not_repeat_and_failure_requires_a_new_press() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let input = empty(&key);
    screen
        .app
        .history(&screen.reader)
        .unwrap()
        .replace(Head {
            key: &key,
            more: true,
            cursor: Some("opaque private cursor"),
            failed: false,
        })
        .unwrap();
    let out = screen.render(&input, None);
    let location = location(&out, "Load earlier activity").center();
    assert!(labels(&out).all(|(s, _)| !s.contains("opaque")));
    let (action, clicked) = screen.click(&input, location);
    assert_eq!(action, Ok(Some(Intent::LoadEarlier)));
    assert!(clicked.platform_output.events.iter().any(|e|matches!(e,OutputEvent::Clicked(info) if info.typ==WidgetType::Button && info.label.as_deref()==Some("Load earlier activity"))));
    let mut history = screen.app.history(&screen.reader).unwrap();
    assert_eq!(history.control().button, Some(Button::Ready));
    let request = history.begin().unwrap();
    let out = screen.render(&input, None);
    assert_eq!(count(&out, "Loading earlier activity…"), 1);
    assert_eq!(screen.click(&input, location).0, Ok(None));
    screen
        .app
        .history(&screen.reader)
        .unwrap()
        .failed(&request)
        .unwrap();
    let out = screen.render(&input, None);
    assert_eq!(count(&out, "Couldn't load earlier activity."), 1);
    assert_eq!(count(&out, "Load earlier activity"), 1);
    assert_eq!(
        screen.click(&input, location).0,
        Ok(Some(Intent::LoadEarlier))
    );
    screen.history = false;
    let out = screen.render(&input, None);
    assert_eq!(count(&out, "Load earlier activity"), 0);
    assert_eq!(screen.click(&input, location).0, Ok(None));
}

#[test]
fn back_focus_enter_and_row_navigation_are_host_intents_only() {
    let mut screen = Screen::new(Reader::Observer);
    let key = screen.visit.key().clone();
    let input = empty(&key);
    screen.render(&input, None);
    let (action, focus) = screen.key(&input, Key::Tab);
    assert_eq!(action, Ok(None));
    assert!(focus.platform_output.events.iter().any(|e|matches!(e,OutputEvent::FocusGained(info) if info.label.as_deref()==Some("Back to threads"))));
    assert_eq!(screen.key(&input, Key::Enter).0, Ok(Some(Intent::Back)));
    assert!(matches!(screen.app.scene(),Scene::Thread(k,ThreadView::Chat) if k==&key));
    screen.back = false;
    screen.render(&input, None);
    assert_eq!(screen.key(&input, Key::Enter).0, Ok(None));
    assert_eq!(screen.click(&input, pos2(28., 29.)).0, Ok(None));
}

#[test]
fn long_prompt_stays_inside_eighty_five_percent_across_rotation_and_large_type() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let long = "한글LongWordWithoutASpace".repeat(4);
    let msgs = [at(&key, Entry::Message(user("a", &long)))];
    let input = Snapshot {
        entries: &msgs,
        ..empty(&key)
    };
    for (width, height, scale) in [(320., 568., 1.3), (390., 844., 2.), (844., 390., 1.)] {
        screen.size = vec2(width, height);
        screen.scale = scale;
        let out = screen.render(&input, None);
        let rect = location(&out, &long);
        assert!(rect.width() <= (width - 32.) * 0.85 - 24.5 + 1.);
        assert!((rect.right() - (width - 16. - 12.25)).abs() < 1.1);
        assert!(rect.left() > 16. && rect.bottom() < height);
    }
}

#[test]
fn scrolling_away_from_the_latest_reply_does_not_request_history_or_jump_on_append() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    screen.size = vec2(320., 568.);
    screen
        .app
        .history(&screen.reader)
        .unwrap()
        .replace(Head {
            key: &key,
            more: true,
            cursor: Some("older"),
            failed: false,
        })
        .unwrap();
    let words = (0..40).map(|i| format!("Reply {i}")).collect::<Vec<_>>();
    let rows = words
        .iter()
        .map(|s| at(&key, Entry::Message(reply(s, s))))
        .collect::<Vec<_>>();
    let mut input = Snapshot {
        entries: &rows[..39],
        ..empty(&key)
    };
    let out = screen.render(&input, None);
    assert_eq!(count(&out, "Reply 38"), 1);
    assert_eq!(count(&out, "Reply 0"), 0);
    assert_eq!(
        screen
            .run(
                &input,
                None,
                vec![
                    Event::PointerMoved(pos2(180., 180.)),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0., 3400.),
                        modifiers: Modifiers::NONE
                    }
                ]
            )
            .0,
        Ok(None)
    );
    for _ in 0..40 {
        assert_eq!(screen.run(&input, None, vec![]).0, Ok(None));
    }
    let out = screen.render(&input, None);
    let first = location(&out, "Reply 0");
    assert_eq!(count(&out, "Load earlier activity"), 1);
    assert_eq!(count(&out, "Reply 38"), 0);
    input.entries = &rows;
    let appended = screen.render(&input, None);
    assert_eq!(location(&appended, "Reply 0"), first);
    assert_eq!(count(&appended, "Reply 39"), 0);
    assert_eq!(
        screen.app.history(&screen.reader).unwrap().control().button,
        Some(Button::Ready)
    );
}

#[test]
fn system_attributions_and_body_line_boxes_survive_both_themes() {
    let mut screen = Screen::new(Reader::Operator);
    let key = screen.visit.key().clone();
    let rows = [
        ("a", Creator::ServerAgent),
        ("b", Creator::Agent),
        ("c", Creator::Scheduled),
    ]
    .map(|(id, creator)| {
        at(
            &key,
            Entry::Message(Message {
                sender: Sender::User {
                    creator,
                    steer: false,
                },
                ..user(id, "First line\nSecond line")
            }),
        )
    });
    let input = Snapshot {
        entries: &rows,
        ..empty(&key)
    };
    for theme in [egui::Visuals::light(), egui::Visuals::dark()] {
        let panel = theme.panel_fill;
        screen.ctx.set_visuals(theme);
        let out = screen.render(&input, None);
        assert_eq!(count(&out, "Sent by T3 Code"), 1);
        assert_eq!(count(&out, "Agent"), 1);
        assert_eq!(count(&out, "Automation"), 1);
        let body = location(&out, "First line\nSecond line");
        assert!((body.height() - 46.).abs() <= 1.);
        assert!(out.shapes.iter().any(|item|matches!(&item.shape,Shape::Rect(r) if r.rect.contains_rect(body)&&r.fill!=panel && r.rect.width()<320.)));
    }
}
