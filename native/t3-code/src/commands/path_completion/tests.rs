use super::*;
use crate::{
    commands::{Commands, composer_id, take_send},
    settings::SendShortcut,
};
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

fn click(pos: Pos2, pressed: bool) -> Vec<Event> {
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

struct Field {
    ctx: Context,
    commands: Commands,
    text: String,
    time: f64,
    owner: Option<Id>,
    queries: Vec<String>,
}
impl Field {
    fn new() -> Self {
        let mut me = Self {
            ctx: Context::default(),
            commands: Commands::default(),
            text: String::new(),
            time: 0.,
            owner: Some(Id::new("scope A")),
            queries: Vec::new(),
        };
        me.frame(vec![]);
        me
    }
    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.04;
        let id = composer_id("demo");
        let _ = self.ctx.clone().run(
            RawInput {
                events,
                time: Some(self.time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(410., 540.))),
                ..Default::default()
            },
            |ctx| {
                self.commands.begin_keyboard_frame(ctx, "demo");
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add_space(300.);
                    let paths = &mut self.commands.paths;
                    paths.before(ctx, id, &self.text);
                    assert!(
                        !take_send(ctx, id, SendShortcut::Enter, &self.text),
                        "unexpected send: {}",
                        self.text
                    );
                    let output = egui::TextEdit::multiline(&mut self.text).id(id).show(ui);
                    if self.commands.ime_owner.is_some() {
                        *paths = Completion::default();
                    } else if let Some(query) =
                        paths.after(&output, &mut self.text, self.owner, false)
                    {
                        self.queries.push(query);
                        paths.submitted(self.queries.len() as u64);
                    }
                    if ctx.cumulative_frame_nr() == 0 {
                        output.response.request_focus();
                    }
                });
            },
        );
    }
    fn settle(&mut self) {
        for _ in 0..6 {
            self.frame(vec![]);
        }
    }
    fn press(&mut self, k: Key) {
        self.frame(vec![key(k)]);
        if let Event::Key {
            key,
            physical_key,
            repeat,
            modifiers,
            ..
        } = key(k)
        {
            self.frame(vec![Event::Key {
                key,
                physical_key,
                repeat,
                modifiers,
                pressed: false,
            }]);
        }
    }
    fn ready() -> Self {
        let mut s = Self::new();
        s.frame(vec![Event::Text("검토 😀 @src".into())]);
        s.frame(vec![]);
        assert!(s.queries.is_empty());
        s.settle();
        assert_eq!(s.queries, ["src"]);
        s.commands.paths.receive(
            1,
            s.owner,
            Some(&json!({"entries":[
                {"path":"src/한 글.rs","kind":"file"},
                {"path":"src/old","kind":"directory"}
            ]})),
        );
        s.settle();
        assert_eq!(s.menu().visible.len(), 2);
        s
    }
    fn menu(&self) -> &Menu {
        self.commands.paths.menu.as_ref().expect("menu")
    }
}

#[test]
fn no_default_file_enter_tab_only_pick_after_navigation() {
    let mut s = Field::ready();
    s.press(Key::Enter);
    s.press(Key::Tab);
    assert_eq!(s.text, "검토 😀 @src");
    s.press(Key::ArrowDown);
    s.press(Key::Tab);
    s.settle();
    assert_eq!(s.text, "검토 😀 [한 글.rs](src/%ED%95%9C%20%EA%B8%80.rs) ");
    assert_eq!(s.queries.len(), 1);
    assert!(s.commands.paths.menu.is_none());
    s.frame(vec![Event::Text("실행 안 함".into())]);
    assert!(s.text.ends_with(") 실행 안 함"));

    let mut s = Field::ready();
    s.press(Key::ArrowUp);
    s.press(Key::Enter);
    assert_eq!(s.text, "검토 😀 [old](src/old) ");
}

#[test]
fn exact_click_and_owner_changes_during_press() {
    for next in [Some(Id::new("scope A")), None, Some(Id::new("scope B"))] {
        let mut s = Field::ready();
        let pos = s.menu().visible[1].1.center();
        s.frame(click(pos, true));
        s.owner = next;
        s.frame(click(pos, false));
        s.owner = Some(Id::new("scope A"));
        s.settle();
        if next == s.owner {
            assert_eq!(s.text, "검토 😀 [old](src/old) ");
        } else {
            s.press(Key::Enter);
            assert_eq!(s.text, "검토 😀 @src");
        }
        assert_eq!(s.queries.len(), 1);
    }
}

#[test]
fn stale_query_changed_edit_and_error_cannot_confirm() {
    let mut s = Field::ready();
    s.press(Key::ArrowDown);
    s.frame(vec![Event::Text("2".into()), key(Key::Enter)]);
    s.settle();
    assert_eq!(s.queries, ["src", "src2"]);
    s.commands.paths.receive(
        1,
        s.owner,
        Some(&json!({"entries":[{"path":"src/old","kind":"file"}]})),
    );
    assert!(matches!(s.menu().phase, Phase::Waiting(2)));
    s.commands.paths.receive(2, s.owner, None);
    s.settle();
    s.press(Key::ArrowDown);
    s.press(Key::Tab);
    assert_eq!(s.text, "검토 😀 @src2");
    assert!(matches!(s.menu().phase, Phase::Blocked));
    s.press(Key::Escape);
    s.settle();
    assert!(s.commands.paths.menu.is_none());
    assert_eq!(s.queries.len(), 2);
}

#[test]
fn ignores_email_restoration_and_composition() {
    let mut s = Field::new();
    s.text = "restore @src".into();
    s.settle();
    assert!(s.queries.is_empty());
    let mut s = Field::new();
    s.frame(vec![Event::Text("foo@local".into())]);
    s.settle();
    assert!(s.queries.is_empty());
    s.frame(vec![Event::Paste(" @".into()), key(Key::Enter)]);
    s.settle();
    assert_eq!(s.queries, [""]);
    s.frame(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("ㅎ".into())),
    ]);
    s.frame(vec![key(Key::Enter)]);
    s.settle();
    assert_eq!(s.queries.len(), 1);
    s.frame(vec![
        Event::Ime(ImeEvent::Commit("한".into())),
        key(Key::Enter),
        Event::Ime(ImeEvent::Disabled),
    ]);
    s.settle();
    assert_eq!(s.text, "foo@local @한");
}

#[test]
fn unicode_caret_bounds_and_single_trailing_space() {
    let mut text = String::from("🙂 말 @한글  뒤");
    let t = markdown::detect(&text, 7).unwrap();
    assert_eq!(t.query, "한글");
    let (r, v, c) = t.replacement(&text, "pkg/[id]__*&(a)#?.md");
    text.replace_range(r, &v);
    assert_eq!(
        text,
        r"🙂 말 [&#91;id&#93;\_\_\*\&(a)#?.md](./pkg/%5Bid%5D__*%26%28a%29%23%3F.md)  뒤"
    );
    assert_eq!(text.chars().skip(c).collect::<String>(), " 뒤");
    let long = format!("@{}😀last", "a".repeat(255));
    assert_eq!(
        markdown::detect(&long, long.chars().count())
            .unwrap()
            .bounded(),
        "a".repeat(255)
    );
}

#[test]
fn rejects_ambiguous_external_or_oversized_paths() {
    for p in [
        "",
        "/root",
        "..",
        "./x",
        "../x",
        "a/../b",
        "a/.../x",
        "foo//bar",
        "C:/temp",
        "https:/a",
        "~/.a",
        r"dir\file",
        "a\u{202e}.rs",
        "a\0b",
        "a\nb",
        "bad:10",
    ] {
        assert!(!markdown::safe(p), "{p}");
    }
    let v = json!({"entries":[{"path":"x","kind":"file"},{"path":"x","kind":"directory"},
        {"path":"other","kind":"unknown"},{"path":"dir/y.rs","kind":"file"}]});
    let valid = entries(&v).unwrap();
    assert_eq!(valid.len(), 1);
    assert_eq!(valid[0].path, "dir/y.rs");
    assert!(entries(&json!({"entries":vec![Value::Null;81]})).is_none());
}

fn caret(s: &Field, n: usize) {
    let id = composer_id("demo");
    let mut state = egui::TextEdit::load_state(&s.ctx, id).unwrap();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(n),
        )));
    egui::TextEdit::store_state(&s.ctx, id, state);
}

#[test]
fn paste_and_enter_at_midline_cannot_send_or_replace_the_suffix() {
    let mut s = Field::new();
    s.frame(vec![Event::Text("😀 확인  뒤쪽".into())]);
    caret(&s, 5);
    s.frame(vec![Event::Paste("@src".into()), key(Key::Enter)]);
    s.settle();
    assert_eq!(s.queries, ["src"]);
    assert_eq!(s.text, "😀 확인 @src 뒤쪽");
    s.commands.paths.receive(
        1,
        s.owner,
        Some(&json!({"entries":[
        {"path":"src/a.rs","kind":"file"}]})),
    );
    s.settle();
    s.press(Key::ArrowDown);
    s.press(Key::Tab);
    assert_eq!(s.text, "😀 확인 [a.rs](src/a.rs) 뒤쪽");
    s.frame(vec![Event::Text("앞 ".into())]);
    assert_eq!(s.text, "😀 확인 [a.rs](src/a.rs) 앞 뒤쪽");
}

#[test]
fn long_list_reveals_before_enter_and_never_resolves_a_second_reply() {
    let mut s = Field::new();
    s.frame(vec![Event::Text("@".into())]);
    s.settle();
    let rows = (0..80)
        .map(|i| json!({"path":format!("src/{i}.rs"),"kind":"file"}))
        .collect::<Vec<_>>();
    s.commands
        .paths
        .receive(1, s.owner, Some(&json!({"entries":rows})));
    s.settle();
    assert!(!s.menu().visible.iter().any(|v| v.0 == 79));
    s.press(Key::ArrowUp);
    s.press(Key::Enter);
    assert_eq!(s.text, "@");
    s.commands.paths.receive(
        1,
        s.owner,
        Some(&json!({"entries":[{"path":"wrong","kind":"file"}]})),
    );
    s.settle();
    assert!(s.menu().visible.iter().any(|v| v.0 == 79));
    s.press(Key::Enter);
    assert_eq!(s.text, "[79.rs](src/79.rs) ");
}

#[test]
fn stale_highlight_cannot_follow_a_cursor_move_or_ime() {
    let mut s = Field::ready();
    s.press(Key::ArrowDown);
    caret(&s, 7);
    s.press(Key::Enter);
    assert_eq!(s.text, "검토 😀 @src");
    let mut s = Field::ready();
    s.press(Key::ArrowDown);
    s.frame(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("ㅎ".into())),
        key(Key::Enter),
    ]);
    s.frame(vec![
        key(Key::Enter),
        Event::Ime(ImeEvent::Commit("한".into())),
        Event::Ime(ImeEvent::Disabled),
    ]);
    s.settle();
    assert_eq!(s.text, "검토 😀 @src한");
    assert_eq!(s.queries, ["src", "src한"]);
}

#[test]
fn loading_popup_grows_to_fit_three_hits_and_shrinks_for_one() {
    let mut heights = Vec::new();
    for n in [1, 3] {
        let mut field = Field::new();
        field.frame(vec![Event::Text("@rs".into())]);
        field.settle();
        assert_eq!(field.queries, ["rs"]);
        let entries = (0..n)
            .map(|i| json!({"kind":"file","path":format!("entry{i}.rs")}))
            .collect::<Vec<_>>();
        field
            .commands
            .paths
            .receive(1, field.owner, Some(&json!({"entries":entries})));
        field.settle();
        let menu = field.menu();
        assert_eq!(menu.visible.len(), n);
        heights.push(menu.bounds.height());
        let (index, rect) = menu.visible[n - 1];
        assert_eq!(index, n - 1);
        field.frame(click(rect.center(), true));
        field.frame(click(rect.center(), false));
        field.settle();
        assert_eq!(field.text, format!("[entry{index}.rs](entry{index}.rs) "));
        assert_eq!(field.queries, ["rs"]);
    }
    assert!(heights[1] > heights[0]);
}

#[test]
fn folders_and_matching_basenames_keep_the_original_result() {
    for pick in 0..3 {
        let mut s = Field::new();
        s.frame(vec![Event::Text("검토 🔍 @lib".into())]);
        s.settle();
        s.commands.paths.receive(
            1,
            s.owner,
            Some(&json!({"entries":[
                {"path":"src/lib.rs","kind":"file"},
                {"path":"tests/lib.rs","kind":"file"},
                {"path":"src/lib","kind":"directory"}
            ]})),
        );
        s.settle();
        assert_eq!(s.menu().visible.len(), 3);
        let top = s.menu().visible[0].1.top();
        for (index, rect) in &s.menu().visible {
            assert!((rect.top() - top - *index as f32 * 28.).abs() < 1.0);
        }
        let pos = s.menu().visible[pick].1.right_center() - egui::vec2(8., 0.);
        s.frame(click(pos, true));
        s.frame(click(pos, false));
        s.settle();
        let path = [
            "[lib.rs](src/lib.rs)",
            "[lib.rs](tests/lib.rs)",
            "[lib](src/lib)",
        ][pick];
        assert_eq!(s.text, format!("검토 🔍 {path} "));
        assert_eq!(s.queries, ["lib"]);
        assert!(s.commands.paths.menu.is_none());
    }
}

#[test]
fn very_long_parent_does_not_push_the_pick_target_out_of_the_menu() {
    let path = format!("src/{}main.rs", "module/".repeat(280));
    let mut s = Field::new();
    s.frame(vec![Event::Text("@main".into())]);
    s.settle();
    s.commands.paths.receive(
        1,
        s.owner,
        Some(&json!({"entries":[
            {"kind":"file","path":path},
            {"kind":"file","path":"test/main.rs"}
        ]})),
    );
    s.settle();
    assert_eq!(s.menu().visible.len(), 2);
    let root = s.menu().visible[0].1;
    assert!(root.height() <= 29.);
    // No implicit selection just because the result is now visible.
    s.press(Key::Enter);
    assert_eq!(s.text, "@main");
    s.press(Key::ArrowDown);
    s.settle();
    s.press(Key::Tab);
    s.settle();
    assert_eq!(s.text, format!("[main.rs]({path}) "));
    assert_eq!(s.queries, ["main"]);
    assert!(s.commands.paths.menu.is_none());
}

#[test]
fn explicit_file_mention_is_one_edit_and_never_replaces_an_existing_draft() {
    let mut field = Field::new();
    field.settle();
    let id = composer_id("demo");
    let link = App::file_mention("docs/한 [1].rs").unwrap();
    let desired = format!("{link} ");
    assert!(!fill_empty(
        &field.ctx,
        id.with("hidden"),
        &mut field.text,
        link.clone()
    ));
    assert!(fill_empty(&field.ctx, id, &mut field.text, link.clone()));
    field.frame(vec![]);
    assert_eq!(field.text, desired);
    let state = egui::TextEdit::load_state(&field.ctx, id).unwrap();
    let cursor = state.cursor.char_range().unwrap();
    assert!(cursor.is_empty());
    assert_eq!(cursor.primary.index, desired.chars().count());
    assert!(!fill_empty(&field.ctx, id, &mut field.text, link));
    assert_eq!(field.text, desired);
    undo_path(&mut field, false);
    assert!(field.text.is_empty());
    undo_path(&mut field, true);
    assert_eq!(field.text, desired);
    assert!(field.queries.is_empty());
}

fn undo_path(field: &mut Field, redo: bool) {
    let mut event = key(Key::Z);
    if let Event::Key { modifiers, .. } = &mut event {
        *modifiers = Modifiers {
            command: true,
            ctrl: true,
            shift: redo,
            ..Default::default()
        };
    }
    field.frame(vec![event.clone()]);
    if let Event::Key { pressed, .. } = &mut event {
        *pressed = false;
    }
    field.frame(vec![event]);
}

#[test]
fn path_acceptance_is_one_undo_step_even_between_rapid_edits() {
    for pointer in [false, true] {
        let mut field = Field::ready();
        let original = field.text.clone();
        let caret_before = original.chars().count();
        if pointer {
            let at = field.menu().visible[0].1.center();
            field.frame(click(at, true));
            field.frame(click(at, false));
        } else {
            field.press(Key::ArrowDown);
            field.press(Key::Tab);
        }
        let picked = field.text.clone();
        assert_ne!(picked, original);
        field.frame(vec![Event::Text("계속".into())]);
        assert_eq!(field.text, format!("{picked}계속"));
        undo_path(&mut field, false);
        assert_eq!(field.text, picked);
        undo_path(&mut field, false);
        assert_eq!(field.text, original);
        let id = composer_id("demo");
        let range = egui::TextEdit::load_state(&field.ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        assert!(range.is_empty());
        assert_eq!(range.primary.index, caret_before);
        field.settle();
        assert!(field.commands.paths.menu.is_none());
        assert_eq!(field.queries, ["src"]);
        undo_path(&mut field, true);
        assert_eq!(field.text, picked);
        undo_path(&mut field, true);
        assert_eq!(field.text, format!("{picked}계속"));
        field.settle();
        assert_eq!(field.queries, ["src"]);
    }
}

#[test]
fn undo_of_a_middle_path_preserves_prefix_suffix_and_previous_edit_position() {
    let mut field = Field::new();
    field.frame(vec![Event::Text("🙂 한글  뒤".into())]);
    let pos = "🙂 한글 ".chars().count();
    caret(&field, pos);
    field.frame(vec![Event::Text("@src".into())]);
    let before = field.text.clone();
    field.settle();
    field.commands.paths.receive(
        1,
        field.owner,
        Some(&json!({"entries":[{"path":"src/tool.rs","kind":"file"}]})),
    );
    field.settle();
    field.press(Key::ArrowDown);
    field.press(Key::Enter);
    assert_eq!(field.text, "🙂 한글 [tool.rs](src/tool.rs) 뒤");
    undo_path(&mut field, false);
    assert_eq!(field.text, before);
    let state = egui::TextEdit::load_state(&field.ctx, composer_id("demo")).unwrap();
    assert_eq!(state.cursor.char_range().unwrap().primary.index, pos + 4);
    field.frame(vec![Event::Text("x".into())]);
    assert_eq!(field.text, "🙂 한글 @srcx 뒤");
    undo_path(&mut field, true);
    assert_eq!(field.text, "🙂 한글 @srcx 뒤");
}
