use super::*;
use crate::commands::Commands;
use egui::{ImeEvent, Modifiers, PointerButton, Pos2, RawInput, Rect};

struct Fixture {
    env: &'static str,
    project: &'static str,
    thread: &'static str,
    generation: u64,
    shell: Value,
    detail: Value,
}

impl Default for Fixture {
    fn default() -> Self {
        let thread = json!({"id":"t","projectId":"p","title":"New thread","updatedAt":"1"});
        Self {
            env: "local",
            project: "p",
            thread: "t",
            generation: 1,
            shell: json!({"projects":[{"id":"p","workspaceRoot":"/demo"}],"threads":[thread]}),
            detail: json!({"thread":thread}),
        }
    }
}

impl Fixture {
    fn target(&self) -> ThreadTarget<'_> {
        ThreadTarget {
            env: self.env,
            project: self.project,
            thread: self.thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row: &self.shell["threads"][0],
        }
    }

    fn concurrent_update(&mut self) {
        self.detail["thread"]["title"] = json!("Fix login redirect");
        self.detail["thread"]["updatedAt"] = json!("2");
        self.shell["threads"][0] = self.detail["thread"].clone();
    }
}

#[derive(Default)]
struct Driver {
    ctx: Context,
    keys: Commands,
    fixture: Fixture,
    dialog: Option<Rename>,
    sent: Vec<Value>,
    more: Pos2,
    item: Option<Pos2>,
}

fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

impl Driver {
    fn frame(&mut self, events: Vec<Event>) {
        let _ = self.ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(840., 560.))),
                ..Default::default()
            },
            |ctx| {
                self.keys.begin_keyboard_frame(ctx, self.fixture.thread);
                self.item = None;
                egui::CentralPanel::default().show(ctx, |ui| {
                    let more = button(ui, Icon::More, "", false);
                    self.more = more.interact_rect.center();
                    egui::Popup::menu(&more).show(|ui| {
                        let target = self.fixture.target();
                        let (entry, request) =
                            Rename::menu_item(ui, self.dialog.is_none().then_some(&target));
                        self.item = Some(entry.interact_rect.center());
                        if let Some(dialog) = request {
                            self.dialog = Some(dialog);
                        }
                    });
                });
                if let Some(mut dialog) = self.dialog.take() {
                    match dialog.show(ctx, Some(&self.fixture.target())) {
                        Action::Keep => self.dialog = Some(dialog),
                        Action::Close => {}
                        Action::Commit(fields) => self.sent.push(fields),
                    }
                }
            },
        );
    }

    fn menu() -> Self {
        let mut d = Self::default();
        d.frame(vec![]);
        d.frame(vec![]);
        d.click(d.more);
        d.frame(vec![]);
        d.frame(vec![]);
        assert!(d.dialog.is_none() && d.sent.is_empty());
        d
    }

    fn open() -> Self {
        let mut d = Self::menu();
        d.click(d.item.expect("title menu item"));
        for _ in 0..4 {
            d.frame(vec![]);
        }
        assert!(d.dialog.is_some());
        assert!(
            d.ctx.memory(|m| m.focused().is_some()),
            "rename input should be focused"
        );
        d
    }

    fn press(&mut self, k: Key) {
        for down in [true, false] {
            self.frame(vec![key(k, down, Modifiers::NONE)]);
        }
    }

    fn edit(&mut self, value: &str) {
        for down in [true, false] {
            self.frame(vec![key(Key::A, down, Modifiers::COMMAND)]);
        }
        self.frame(vec![Event::Text(value.into())]);
        assert_eq!(self.dialog.as_ref().unwrap().draft, value);
    }

    fn mouse(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }

    fn click(&mut self, pos: Pos2) {
        self.mouse(pos, true);
        self.mouse(pos, false);
    }

    fn confirm(&mut self, enter: bool) {
        if enter {
            self.press(Key::Enter);
        } else {
            self.click(self.dialog.as_ref().unwrap().points[2]);
        }
        self.frame(vec![]);
    }
}

#[test]
fn unchanged_or_reverted_title_preserves_concurrent_update_on_enter_and_save() {
    for enter in [false, true] {
        for undo in [false, true] {
            let mut d = Driver::open();
            if undo {
                d.edit("바꿀까?");
                d.edit(" New thread ");
            }
            d.fixture.concurrent_update();
            d.frame(vec![]);
            d.confirm(enter);
            assert!(d.dialog.is_none());
            assert!(d.sent.is_empty());
            assert_eq!(d.fixture.detail["thread"]["title"], "Fix login redirect");
        }
    }
}

#[test]
fn intentional_edit_after_a_remote_title_change_dispatches_once() {
    for enter in [false, true] {
        let mut d = Driver::open();
        d.edit(" 제목 수정 ");
        d.fixture.concurrent_update();
        d.frame(vec![]);
        d.confirm(enter);
        assert!(d.dialog.is_none());
        assert_eq!(
            d.sent,
            [json!({"type":"thread.metadata.update","title":"제목 수정"})]
        );
    }
}

#[test]
fn blur_cancel_escape_and_blank_are_not_writes() {
    for cancel in [false, true] {
        let mut d = Driver::open();
        d.edit("unsaved");
        if cancel {
            d.click(d.dialog.as_ref().unwrap().points[1]);
        } else {
            d.press(Key::Escape);
        }
        assert!(d.dialog.is_none() && d.sent.is_empty());
    }
    let mut d = Driver::open();
    d.fixture.concurrent_update();
    d.click(Pos2::new(4., 4.));
    assert!(d.sent.is_empty());
    // The native editor remains a window: blur alone never commits.
    assert!(d.dialog.is_some());
    d.click(d.dialog.as_ref().unwrap().points[0]);
    d.confirm(true);
    assert!(d.dialog.is_none() && d.sent.is_empty());
    for enter in [false, true] {
        let mut d = Driver::open();
        d.edit("  ");
        d.confirm(enter);
        assert!(d.dialog.is_some() && d.sent.is_empty());
    }
}

#[test]
fn held_save_does_not_target_another_environment_project_thread_or_visit() {
    for which in 0..5 {
        let mut d = Driver::open();
        d.edit("draft");
        let save = d.dialog.as_ref().unwrap().points[2];
        d.mouse(save, true);
        let f = &mut d.fixture;
        match which {
            0 => f.env = "other",
            1 => {
                f.project = "other";
                f.shell["projects"][0]["id"] = json!("other");
                f.detail["thread"]["projectId"] = json!("other");
                f.shell["threads"][0] = f.detail["thread"].clone();
            }
            2 => {
                f.thread = "other";
                f.detail["thread"]["id"] = json!("other");
                f.shell["threads"][0] = f.detail["thread"].clone();
            }
            3 => f.generation += 1,
            _ => f.shell["threads"] = json!([]),
        }
        d.mouse(save, false);
        d.fixture = Fixture::default();
        d.frame(vec![]);
        assert!(d.dialog.is_none() && d.sent.is_empty());
    }
}

#[test]
fn archived_missing_deleted_foreign_and_moved_rows_reject_open_and_commit() {
    for source in 0..3 {
        for (field, value) in [
            ("archivedAt", json!("now")),
            ("deletedAt", json!("now")),
            ("id", json!("other")),
            ("environmentId", json!("other")),
            ("handoff", json!({"state":"departed"})),
        ] {
            if field == "handoff" && source == 2 {
                continue;
            }
            let mut d = Driver::open();
            d.edit("local");
            let row = match source {
                0 => &mut d.fixture.detail["thread"],
                1 => &mut d.fixture.shell["threads"][0],
                _ => &mut d.fixture.shell["projects"][0],
            };
            row[field] = value;
            assert!(Rename::start(&d.fixture.target()).is_none());
            d.press(Key::Enter);
            assert!(d.sent.is_empty() && d.dialog.is_none());
        }
    }
}

#[test]
fn korean_candidate_confirmation_is_not_a_rename_even_when_enter_arrives_first() {
    for before in [false, true] {
        let mut d = Driver::open();
        d.edit("입력");
        d.press(Key::End);
        d.frame(vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("ㅎ".into())),
        ]);
        let mut events = vec![
            Event::Ime(ImeEvent::Commit("한".into())),
            Event::Ime(ImeEvent::Disabled),
        ];
        events.insert(
            if before { 0 } else { 2 },
            key(Key::Enter, true, Modifiers::NONE),
        );
        d.frame(events);
        d.frame(vec![key(Key::Enter, false, Modifiers::NONE)]);
        assert!(d.sent.is_empty());
        assert_eq!(d.dialog.as_ref().unwrap().draft, "입력한");
        d.press(Key::Enter);
        assert_eq!(
            d.sent,
            [json!({"type":"thread.metadata.update","title":"입력한"})]
        );
    }
}

#[test]
fn a_press_in_an_earlier_menu_visit_cannot_open_the_reused_row() {
    let mut d = Driver::menu();
    let pos = d.item.expect("menu target");
    d.mouse(pos, true);
    d.fixture.generation += 1;
    d.mouse(pos, false);
    assert!(d.dialog.is_none() && d.sent.is_empty());
}

#[test]
fn ime_escape_cancels_the_candidate_before_the_dialog() {
    let mut d = Driver::open();
    d.edit("글");
    d.frame(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("ㅈ".into())),
    ]);
    d.frame(vec![
        key(Key::Escape, true, Modifiers::NONE),
        Event::Ime(ImeEvent::Preedit(String::new())),
        Event::Ime(ImeEvent::Disabled),
    ]);
    d.frame(vec![key(Key::Escape, false, Modifiers::NONE)]);
    assert_eq!(d.dialog.as_ref().unwrap().draft, "글");
    d.press(Key::Escape);
    assert!(d.dialog.is_none() && d.sent.is_empty());
}
