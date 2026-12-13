use super::*;
use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};

struct Fixture {
    local: Local,
    settings: Settings,
    ctx: Context,
    keyboard: crate::commands::Commands,
    busy: bool,
    writes: Vec<Value>,
}

impl Fixture {
    fn new() -> Self {
        let local = Local::sample();
        let settings = local.open();
        let mut f = Self {
            local,
            settings,
            ctx: Context::default(),
            keyboard: Default::default(),
            busy: false,
            writes: vec![],
        };
        f.frame(vec![]);
        f
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720., 320.))),
            events,
            ..Default::default()
        };
        let target = self.local.target();
        let _ = self.ctx.run(input, |ctx| {
            self.keyboard.begin_keyboard_frame(ctx,target.thread);
            egui::CentralPanel::default().show(ctx,|ui| {
                if let Some(visit) = self.settings.visit(&target).map(|v|v.widget) {
                    ui.push_id(visit, |ui|ui.horizontal_wrapped(|ui| {
                        if let Some(title) = self.settings.project_title(ui,&target,self.busy) {
                            let cmd=json!({"type":"project.update","projectId":target.project,"title":title});
                            if self.settings.allowed(&target,Job::UpdateProject,&cmd) {self.writes.push(cmd);}
                        }
                        let _ = ui.button("다른 항목");
                    }));
                }
            });
        });
    }

    fn point(&self, index: usize) -> Pos2 {
        self.settings.editor.active.as_ref().unwrap().title_points[index]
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

    fn click(&mut self, index: usize) {
        let pos = self.point(index);
        self.mouse(pos, true);
        self.mouse(pos, false);
        self.frame(vec![]);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
    }

    fn edit(&mut self, value: &str) {
        self.click(0);
        self.key(Key::A, Modifiers::COMMAND);
        self.frame(vec![Event::Text(value.into())]);
        assert_eq!(self.settings.workspace["title"], value);
    }
}

#[test]
fn unchanged_reverted_empty_or_already_live_titles_never_commit() {
    let mut f = Fixture::new();
    f.click(1);
    f.local.shell["projects"][0]["title"] = json!("Other window");
    f.frame(vec![]);
    f.click(1);
    for title in ["  Twin  ", "   ", "Other window"] {
        f.edit("temporarily different");
        f.edit(title);
        f.click(1);
        let stale = json!({"type":"project.update","projectId":"a","title":title.trim()});
        assert!(
            !f.settings
                .allowed(&f.local.target(), Job::UpdateProject, &stale)
        );
    }
    assert!(f.writes.is_empty());
}

#[test]
fn only_explicit_save_commits_one_trimmed_change_not_blur_enter_or_pending_clicks() {
    let mut f = Fixture::new();
    f.edit("  나의 새 제목  ");
    f.key(Key::Enter, Modifiers::NONE);
    f.click(0);
    f.key(Key::Tab, Modifiers::NONE);
    f.local.shell["projects"][0]["title"] = json!("Other window");
    f.frame(vec![]);
    assert!(f.writes.is_empty());
    f.click(1);
    f.busy = true;
    f.frame(vec![]);
    f.click(1);
    f.busy = false;
    let mut updated = f.local.shell["projects"][0].clone();
    updated["title"] = json!("나의 새 제목");
    f.settings.updated_workspace(updated);
    f.frame(vec![]);
    f.click(1);
    assert_eq!(
        f.writes,
        vec![json!({"type":"project.update","projectId":"a","title":"나의 새 제목"})]
    );
}

#[test]
fn held_save_does_not_cross_a_new_environment_root_or_visit() {
    for case in 0..4 {
        let mut f = Fixture::new();
        f.edit("not transferable");
        let pos = f.point(1);
        f.mouse(pos, true);
        match case {
            0 => f.local.env = "other",
            1 => f.local.shell["projects"][0]["workspaceRoot"] = json!("/changed"),
            2 => f.local.generation += 2,
            _ => f.settings.visible = false,
        }
        f.mouse(pos, false);
        assert!(f.writes.is_empty());
        assert!(!f.settings.allowed(
            &f.local.target(),
            Job::UpdateProject,
            &json!({"type":"project.update","projectId":"a","title":"not transferable"})
        ));
    }
}

#[test]
fn restored_draft_survives_but_is_not_an_edit_in_the_new_visit() {
    let mut f = Fixture::new();
    f.edit("unsaved");
    f.settings.park_project();
    f.local.generation += 1;
    f.settings.bind_project(&f.local.target(), 22);
    f.frame(vec![]);
    assert_eq!(f.settings.workspace["title"], "unsaved");
    f.click(1);
    f.edit("other");
    f.edit("unsaved");
    f.click(1);
    assert!(f.writes.is_empty());
    f.edit("deliberate");
    f.click(1);
    assert_eq!(f.writes.len(), 1);
}

#[test]
fn ime_confirmation_changes_only_the_field_until_manual_save() {
    use egui::ImeEvent;
    for enter_first in [false, true] {
        let mut f = Fixture::new();
        f.click(0);
        f.key(Key::A, Modifiers::COMMAND);
        f.frame(vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("ㅎ".into())),
        ]);
        f.frame(vec![Event::Ime(ImeEvent::Preedit("한".into()))]);
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut events = vec![
            Event::Ime(ImeEvent::Commit("한".into())),
            Event::Ime(ImeEvent::Disabled),
        ];
        events.insert(if enter_first { 0 } else { 2 }, enter);
        f.frame(events);
        f.frame(vec![]);
        assert!(f.writes.is_empty());
        assert_eq!(f.settings.workspace["title"], "한");
        f.click(1);
        assert_eq!(f.writes.len(), 1);
        assert_eq!(f.writes[0]["title"], "한");
    }
}
