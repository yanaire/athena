use super::*;
use egui::{Context, ImeEvent, Modifiers, Pos2, RawInput};

fn event(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn key(key: Key, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    }
}
struct Scene {
    ctx: Context,
    files: Vec<Value>,
    visit: Option<Id>,
    picked: Vec<String>,
}
impl Scene {
    fn new() -> Self {
        let mut s = Self {
            ctx: Context::default(),
            visit: Some(Id::new("a")),
            files: vec![
                json!({"id":"1","name":"분석.pdf","sizeBytes":123}),
                json!({"id":"2","name":"분석.pdf","sizeBytes":321}),
            ],
            picked: Vec::new(),
        };
        s.frame(vec![]);
        s.frame(vec![]);
        s
    }
    fn frame(&mut self, events: Vec<Event>) {
        let _ = self.ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(195.);
                    let owner = self.visit.map(|v| stamp(v, &self.files));
                    if let Some(i) = strip(ui, owner, &self.files) {
                        self.picked.push(s(&self.files[i], "id").to_owned());
                    }
                });
            },
        );
    }
    fn close(&self, i: usize) -> Response {
        let slot = Id::new(("draft-attachment-visit", self.ctx.viewport_id()));
        let key = slot.with((
            self.visit.map(|v| stamp(v, &self.files)),
            i,
            s(&self.files[i], "id"),
        ));
        self.ctx.read_response(key).unwrap()
    }
}

#[test]
fn separate_name_and_close_for_equal_filenames() {
    let mut s = Scene::new();
    let r = s.close(1);
    let name = r.rect.center() - vec2(100., 0.);
    s.frame(vec![event(name, true)]);
    s.frame(vec![event(name, false)]);
    assert!(s.picked.is_empty());
    let point = r.rect.center();
    s.frame(vec![event(point, true)]);
    s.frame(vec![event(point, false)]);
    assert_eq!(s.picked, ["2"]);
}

#[test]
fn attachment_press_expires_on_changes_and_gaps() {
    for change in 0..6 {
        let mut s = Scene::new();
        let point = s.close(0).rect.center();
        s.frame(vec![event(point, true)]);
        let before = s.files.clone();
        let visit = s.visit;
        match change {
            0 => s.files.swap(0, 1),
            1 => s.files[0]["id"] = json!("new"),
            2 => s.files[0]["sizeBytes"] = json!(5),
            3 => s.files[1]["id"] = json!("1"),
            4 => s.visit = Some(Id::new("b")),
            _ => s.visit = None,
        }
        s.frame(vec![]);
        s.files = before;
        s.visit = visit;
        s.frame(vec![event(point, false)]);
        assert!(s.picked.is_empty(), "{change}");
    }
}

#[test]
fn focused_remove_needs_one_plain_non_ime_activation() {
    for (events, count) in [
        (vec![key(Key::Enter, false)], 1),
        (vec![key(Key::Space, false), Event::Text(" ".into())], 1),
        (vec![key(Key::Enter, true)], 0),
        (vec![key(Key::Enter, false), key(Key::Space, false)], 0),
        (
            vec![
                Event::Ime(ImeEvent::Commit("글".into())),
                key(Key::Enter, false),
            ],
            0,
        ),
    ] {
        let mut s = Scene::new();
        if matches!(events.first(), Some(Event::Key { repeat: true, .. })) {
            s.frame(vec![key(Key::Enter, false)]);
        }
        s.close(0).request_focus();
        s.frame(vec![]);
        s.frame(events);
        assert_eq!(s.picked.len(), count);
    }
}

#[test]
fn file_size_rounds_before_switching_units() {
    assert_eq!(size(1), "1 KB");
    assert_eq!(size(1025), "2 KB");
    assert_eq!(size(1023 * 1024), "1023 KB");
    assert_eq!(size(1023 * 1024 + 1), "1.0 MB");
    assert_eq!(size(1280 * 1024), "1.3 MB");
    assert_eq!(size(50 * 1024 * 1024), "50.0 MB");
}
#[test]
fn scroll_rail_never_covers_visible_remove() {
    let mut s = Scene::new();
    s.files = (0..15)
        .map(|i| json!({"id":i.to_string(),"name":"sample.txt","sizeBytes":200}))
        .collect();
    s.frame(vec![]);
    s.frame(vec![]);
    let visible = s.close(2);
    let hidden = s.close(14);
    assert!(!hidden.interact_rect.is_positive());
    let point = hidden.rect.center();
    s.frame(vec![Event::PointerMoved(point), event(point, true)]);
    s.frame(vec![event(point, false)]);
    assert!(s.picked.is_empty());
    let point = visible.rect.center();
    s.frame(vec![Event::PointerMoved(point), event(point, true)]);
    s.frame(vec![event(point, false)]);
    assert_eq!(s.picked, ["2"]);
}
