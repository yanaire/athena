use super::*;
use crate::commands::{Commands, composer_id, take_send};
use crate::settings::SendShortcut;
use egui::{ImeEvent, Pos2, RawInput};

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}
fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}
struct Editor {
    ctx: Context,
    commands: Commands,
    text: String,
    owner: Option<Id>,
    labels: Vec<String>,
    requests: usize,
    sends: usize,
}
impl Editor {
    fn init() -> Self {
        let mut e = Self {
            ctx: Context::default(),
            commands: Commands::default(),
            text: String::new(),
            owner: Some(Id::new("a")),
            labels: Vec::new(),
            requests: 0,
            sends: 0,
        };
        e.frame(vec![]);
        e
    }
    fn frame(&mut self, events: Vec<Event>) {
        let ctx = self.ctx.clone();
        let id = composer_id("demo");
        let drawn = ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(840., 560.))),
                ..Default::default()
            },
            |ctx| {
                self.commands.begin_keyboard_frame(ctx, "demo");
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add_space(320.);
                    let c = &mut self.commands.picker.completion;
                    c.before(ctx, id, &self.text);
                    self.sends += usize::from(take_send(ctx, id, SendShortcut::Enter, &self.text));
                    let output = egui::TextEdit::multiline(&mut self.text)
                        .id(id)
                        .desired_width(f32::INFINITY)
                        .show(ui);
                    self.commands.recall.observe(&output);
                    let owner = self.owner.filter(|_| self.commands.ime_owner.is_none());
                    if let Some(start) = c.after(&output, &self.text, owner) {
                        self.requests += 1;
                        self.text.truncate(start);
                    }
                    if ctx.cumulative_frame_nr() == 0 {
                        output.response.request_focus();
                    }
                });
            },
        );
        self.labels = drawn
            .shapes
            .into_iter()
            .filter_map(|clip| {
                let egui::Shape::Text(t) = clip.shape else {
                    return None;
                };
                let label = &t.galley.job.text;
                (label.starts_with("/model   ") && !t.galley.elided).then(|| label.clone())
            })
            .collect();
    }
    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(vec![]);
        }
    }
    fn type_model() -> Self {
        let mut e = Self::init();
        e.frame(vec![Event::Text("한글 🙂\n질문 /model".into())]);
        e.settle();
        assert!(e.commands.picker.completion.offer.as_ref().unwrap().visible);
        e
    }
}

#[test]
fn exact_command_opens_once_preserving_multiline_text_and_never_sends() {
    for action in ["enter", "tab", "click"] {
        let mut e = Editor::type_model();
        match action {
            "enter" => e.frame(vec![key(Key::Enter)]),
            "tab" => e.frame(vec![key(Key::Tab)]),
            _ => {
                let pos = e
                    .commands
                    .picker
                    .completion
                    .offer
                    .as_ref()
                    .unwrap()
                    .rect
                    .center();
                e.frame(pointer(pos, true));
                e.frame(pointer(pos, false));
            }
        }
        e.settle();
        assert_eq!((e.requests, e.sends), (1, 0), "{action}");
        assert_eq!(e.text, "한글 🙂\n질문 ");
    }
}

#[test]
fn ime_confirmation_escape_and_simultaneous_paste_never_execute() {
    let mut e = Editor::type_model();
    e.frame(vec![
        Event::Ime(ImeEvent::Preedit("ㅎ".into())),
        key(Key::Enter),
    ]);
    e.frame(vec![
        key(Key::Enter),
        Event::Ime(ImeEvent::Commit("한".into())),
    ]);
    e.settle();
    assert_eq!((e.requests, e.sends), (0, 0));
    let mut e = Editor::type_model();
    e.frame(vec![key(Key::Escape)]);
    e.settle();
    assert_eq!((e.requests, e.sends), (0, 0));
    assert!(e.commands.picker.completion.offer.is_none());
    assert_eq!(e.text, "한글 🙂\n질문 /model");
    let mut e = Editor::init();
    e.frame(vec![Event::Paste("기존 /model".into()), key(Key::Enter)]);
    e.settle();
    assert_eq!((e.requests, e.sends), (0, 0));
    assert_eq!(e.text, "기존 /model");
}

#[test]
fn pointer_or_key_cannot_apply_across_an_owner_change() {
    for owner in [None, Some(Id::new("b"))] {
        for click in [false, true] {
            let mut e = Editor::type_model();
            let pos = e
                .commands
                .picker
                .completion
                .offer
                .as_ref()
                .unwrap()
                .rect
                .center();
            if click {
                e.frame(pointer(pos, true));
            }
            e.owner = owner;
            e.frame(if click {
                pointer(pos, false)
            } else {
                vec![key(Key::Enter)]
            });
            e.settle();
            assert_eq!((e.requests, e.sends), (0, 0));
            assert_eq!(e.text, "한글 🙂\n질문 /model");
        }
    }
}

#[test]
fn plain_text_paths_partial_tokens_or_recalled_drafts_do_not_make_commands() {
    for text in [
        "ask /",
        "/etc/hosts",
        "C:/",
        "//",
        "@/model",
        "https://example.org/model",
        "/mode",
        "/model.",
        "/model/",
        "/model ",
    ] {
        let mut e = Editor::init();
        e.frame(vec![Event::Text(text.into())]);
        e.settle();
        assert!(e.commands.picker.completion.offer.is_none(), "{text}");
        e.frame(vec![key(Key::Enter)]);
        assert_eq!((e.requests, e.sends), (0, 1), "{text}");
    }
    let mut e = Editor::init();
    for text in ["/", "/model"] {
        e.text = text.into();
        e.settle();
        assert!(e.commands.picker.completion.offer.is_none());
    }
}
#[test]
fn changed_owner_stays_disabled_even_if_the_old_account_returns_before_enter() {
    let mut e = Editor::type_model();
    e.owner = Some(Id::new("b"));
    e.settle();
    e.owner = Some(Id::new("a"));
    e.settle();
    assert!(
        e.commands
            .picker
            .completion
            .offer
            .as_ref()
            .unwrap()
            .owner
            .is_none()
    );
    e.frame(vec![key(Key::Enter)]);
    e.settle();
    assert_eq!((e.requests, e.sends), (0, 0));
    assert_eq!(e.text, "한글 🙂\n질문 /model");
}
#[test]
fn plain_newline_and_intervening_text_do_not_activate_a_command() {
    let mut e = Editor::type_model();
    let mut enter = key(Key::Enter);
    if let Event::Key { modifiers, .. } = &mut enter {
        *modifiers = Modifiers::SHIFT;
    }
    e.frame(vec![enter]);
    e.settle();
    assert_eq!(e.text, "한글 🙂\n질문 /model\n");
    assert_eq!((e.requests, e.sends), (0, 0));
    let mut e = Editor::type_model();
    e.frame(vec![Event::Text(" 올바른 글".into()), key(Key::Enter)]);
    e.settle();
    assert_eq!(e.text, "한글 🙂\n질문 /model 올바른 글");
    assert_eq!((e.requests, e.sends), (0, 0));
}
#[test]
fn split_paste_and_repeated_enter_cannot_open_or_dispatch_without_a_visible_choice() {
    let mut e = Editor::init();
    e.frame(vec![Event::Text("📖 질문 ".into())]);
    e.frame(vec![
        Event::Text("/mo".into()),
        Event::Paste("del".into()),
        key(Key::Enter),
    ]);
    e.settle();
    assert_eq!(e.text, "📖 질문 /model");
    assert!(e.commands.picker.completion.offer.as_ref().unwrap().visible);
    e.frame(vec![key(Key::Enter)]);
    assert_eq!((e.requests, e.sends), (0, 0));
    let mut e = Editor::init();
    e.frame(vec![Event::Text("📖 질문 ".into())]);
    e.frame(vec![Event::Paste("notes/model".into()), key(Key::Enter)]);
    assert_eq!((e.requests, e.sends), (0, 1));
}

#[test]
fn typed_slash_offers_only_the_model_picker_without_submitting() {
    for action in ["enter", "tab", "click", "escape"] {
        let mut e = Editor::init();
        e.frame(vec![Event::Text("/".into())]);
        e.settle();
        let offer = e.commands.picker.completion.offer.as_ref().unwrap();
        assert!(offer.visible && offer.owner.is_some());
        match action {
            "enter" => e.frame(vec![key(Key::Enter)]),
            "tab" => e.frame(vec![key(Key::Tab)]),
            "escape" => e.frame(vec![key(Key::Escape)]),
            _ => {
                let pos = offer.rect.center();
                e.frame(pointer(pos, true));
                e.frame(pointer(pos, false));
            }
        }
        e.settle();
        assert_eq!((e.requests, e.sends), (usize::from(action != "escape"), 0));
        assert_eq!(e.text, if action == "escape" { "/" } else { "" });
        assert!(e.commands.picker.completion.offer.is_none());
    }
}

#[test]
fn pasted_or_composed_slash_does_not_select_or_send() {
    for edit in [
        Event::Paste("/".into()),
        Event::Ime(ImeEvent::Commit("/".into())),
    ] {
        for input in [
            vec![edit.clone()],
            vec![edit.clone(), key(Key::Enter)],
            vec![key(Key::Enter), edit.clone()],
        ] {
            let mut e = Editor::init();
            e.frame(input);
            e.settle();
            assert_eq!((e.requests, e.sends), (0, 0));
            assert!(e.commands.picker.completion.offer.is_none());
            if matches!(edit, Event::Paste(_)) {
                assert_eq!(e.text, "/");
            }
        }
    }
}

#[test]
fn slash_cannot_accept_before_paint_on_repeat_or_from_a_displaced_pointer() {
    let mut e = Editor::init();
    e.frame(vec![Event::Text("/".into()), key(Key::Enter)]);
    e.settle();
    let mut repeat = key(Key::Enter);
    if let Event::Key { repeat, .. } = &mut repeat {
        *repeat = true;
    }
    e.frame(vec![repeat]);
    let pos = e
        .commands
        .picker
        .completion
        .offer
        .as_ref()
        .unwrap()
        .rect
        .center();
    e.frame(pointer(pos, true));
    e.owner = Some(Id::new("other"));
    e.frame(pointer(pos, false));
    e.owner = Some(Id::new("a"));
    e.frame(vec![key(Key::Enter)]);
    e.settle();
    assert_eq!((e.requests, e.sends), (0, 0));
    assert_eq!(e.text, "/");
}

#[test]
fn only_one_model_choice_is_visible_for_either_trigger_in_each_language() {
    use crate::locale::{Language, activate};
    for token in ["/", "/model"] {
        let mut e = Editor::init();
        e.frame(vec![Event::Text(token.into())]);
        for (lang, expected) in [
            (
                Language::English,
                "/model   Switch response model for this thread",
            ),
            (Language::Korean, "/model   이 스레드의 응답 모델 전환"),
        ] {
            activate(lang);
            e.settle();
            assert_eq!(e.labels, [expected]);
            assert!(e.commands.picker.completion.offer.as_ref().unwrap().visible);
        }
        activate(Language::English);
        e.frame(vec![key(Key::Escape)]);
        e.settle();
        assert!(e.labels.is_empty());
        assert_eq!((e.requests, e.sends), (0, 0));
        assert_eq!(e.text, token);
    }
}
