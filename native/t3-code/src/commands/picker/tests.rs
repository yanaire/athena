use super::*;
use egui::{Event, ImeEvent, PointerButton, Pos2, RawInput, Rect, vec2};

// Real egui input. Capture only the arguments that may reach change_model;
// no workspace, host, configuration writes or provider invocation.
struct Driver {
    ctx: Context,
    commands: Commands,
    config: Value,
    shell: Value,
    detail: Value,
    settings: Settings,
    thread: &'static str,
    generation: u64,
    clock: (i64, u64),
    sent: Vec<(String, String)>,
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

impl Driver {
    fn new(palette: bool) -> Self {
        let provider = |id, slug| {
            json!({"instanceId":id,"driver":"codex","displayName":"Same provider",
            "enabled":true,"installed":true,"status":"ready","models":[{"slug":slug,"name":"Same model"}]})
        };
        let thread = json!({"id":"thread-a","projectId":"p"});
        let mut d = Self {
            ctx: Context::default(),
            commands: Commands::default(),
            config: json!({"environment":{"environmentId":"local"},
                "settings":{"providerInstances":{"expected":{"driver":"codex"},"other":{"driver":"codex"}}},
                "providers":[provider("codex","first"),provider("expected","shared"),provider("other","shared")]}),
            shell: json!({"projects":[{"id":"p","workspaceRoot":"/demo"}],"threads":[thread]}),
            detail: json!({"thread":thread}),
            settings: Settings::default(),
            thread: "thread-a",
            generation: 1,
            clock: (1, 1),
            sent: vec![],
        };
        d.render();
        if palette {
            d.commands.picker.start();
        } else {
            let p = d.commands.picker.control;
            d.click(p);
        }
        d.render();
        assert!(d.sent.is_empty());
        assert_eq!(d.commands.picker.points.len(), 3);
        assert_eq!(d.commands.picker.points[1].1, "[expected] Same provider");
        d
    }

    fn visit(&self) -> Option<Visit> {
        Visit::current(
            &ThreadTarget {
                env: s(&self.config["environment"], "environmentId"),
                project: "p",
                thread: self.thread,
                generation: self.generation,
                shell: &self.shell,
                detail: &self.detail,
                row: &self.shell["threads"][0],
            },
            &self.settings,
            self.clock,
        )
    }
    fn frame(&mut self, events: Vec<Event>) {
        let ctx = self.ctx.clone();
        let _ = ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1360., 880.))),
                ..Default::default()
            },
            |ctx| {
                self.commands.begin_keyboard_frame(ctx, self.thread);
                self.commands.picker.observe(self.visit());
                let picker = &mut self.commands.picker;
                picker.points.clear();
                let combo = egui::CentralPanel::default()
                    .show(ctx, |ui| picker.combo(ui, &self.config, ("codex", "first")))
                    .inner;
                let window = picker.window(ctx, &self.config);
                for request in [combo, window].into_iter().flatten() {
                    if let Some(pair) =
                        self.commands
                            .picker
                            .checked(self.visit(), &self.config, request)
                    {
                        self.sent.push(pair);
                    }
                }
            },
        );
    }
    fn render(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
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
    fn click(&mut self, p: Pos2) {
        self.mouse(p, true);
        self.mouse(p, false);
    }
    fn expected(&self) -> Pos2 {
        self.commands
            .picker
            .points
            .iter()
            .find(|row| row.0 == "expected")
            .unwrap()
            .2
    }
    fn down(&mut self) {
        self.frame(vec![key(Key::ArrowDown)]);
        assert_eq!(
            self.commands
                .picker
                .search
                .as_ref()
                .unwrap()
                .highlighted
                .as_ref()
                .unwrap()
                .instance,
            "expected"
        );
    }
    fn reverse(&mut self) {
        self.config["providers"].as_array_mut().unwrap().swap(1, 2);
    }
}

#[test]
fn either_entry_point_sends_the_clicked_instance_and_slug_once() {
    for palette in [true, false] {
        let mut d = Driver::new(palette);
        d.click(d.expected());
        d.render();
        assert_eq!(d.sent, [("expected".into(), "shared".into())]);
    }
}

#[test]
fn reordered_rows_do_not_inherit_a_held_pointer() {
    for palette in [true, false] {
        let mut d = Driver::new(palette);
        let p = d.expected();
        d.mouse(p, true);
        d.reverse();
        d.mouse(p, false);
        d.render();
        assert!(d.sent.is_empty());
    }
}

#[test]
fn keyboard_follows_exact_instance_not_the_replacement_row() {
    let mut d = Driver::new(true);
    d.down();
    d.reverse();
    d.frame(vec![key(Key::Enter)]);
    assert_eq!(d.sent, [("expected".into(), "shared".into())]);
    let mut d = Driver::new(true);
    d.down();
    d.config["providers"].as_array_mut().unwrap().remove(1);
    d.frame(vec![key(Key::Enter)]);
    d.frame(vec![key(Key::Enter)]);
    assert!(d.sent.is_empty());
    assert!(!d.commands.picker.open());
}

#[test]
fn a_stale_row_cannot_cross_checks_or_fall_back_to_its_neighbor() {
    let d = Driver::new(true);
    let ticket = || {
        Ticket(
            d.commands.picker.epoch,
            items(&d.config, "p")[1].key.clone(),
        )
    };
    let changed = |config: &Value| {
        assert!(
            d.commands
                .picker
                .checked(d.visit(), config, ticket())
                .is_none()
        )
    };
    for (path, value) in [
        ("/providers/1/enabled", json!(false)),
        ("/providers/1/installed", json!(false)),
        ("/providers/1/status", json!("disabled")),
        ("/providers/1/models/0/isUnavailable", json!(true)),
        ("/providers/1/models/0/slug", json!("replacement")),
        ("/settings/providerInstances/expected/enabled", json!(false)),
        (
            "/settings/providerInstances/expected/driver",
            json!("other"),
        ),
        (
            "/settings/providerInstances/expected/config",
            json!({"homePath":"changed"}),
        ),
        (
            "/settings/projectSettingsOverrides",
            json!({"p":{"providerInstances":{"expected":{"enabled":false}}}}),
        ),
        (
            "/settings/providerModelPreferences",
            json!({"expected":{"hiddenModels":["shared"]}}),
        ),
        (
            "/managedPolicy",
            json!({"organization":"Lab","lockedSettings":[],"limits":{"providers":{"allowedDrivers":["pi"]}}}),
        ),
        (
            "/managedPolicy",
            json!({"organization":"Lab","lockedSettings":[],"limits":{"clients":["remote"]}}),
        ),
    ] {
        let mut cfg = d.config.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        cfg.pointer_mut(parent).unwrap()[key] = value;
        changed(&cfg);
    }
    for (list, index) in [("/providers", 1), ("/providers/1/models", 0)] {
        let mut cfg = d.config.clone();
        let rows = cfg.pointer_mut(list).unwrap().as_array_mut().unwrap();
        rows.push(rows[index].clone());
        changed(&cfg);
    }
}

#[test]
fn hidden_disabled_and_ambiguous_rows_disappear_from_both_menus() {
    for palette in [true, false] {
        let mut d = Driver::new(palette);
        d.config["settings"]["providerModelPreferences"] =
            json!({"expected":{"hiddenModels":["shared"]}});
        d.config["providers"][2]["enabled"] = json!(false);
        d.render();
        assert_eq!(d.commands.picker.points.len(), 1);
        assert_eq!(d.commands.picker.points[0].0, "codex");
        let duplicate = d.config["providers"][0].clone();
        d.config["providers"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        d.render();
        assert!(d.commands.picker.points.is_empty());
        assert!(d.sent.is_empty());
    }
}

#[test]
fn target_change_or_return_in_one_reply_batch_cancels_both_entry_points() {
    for palette in [true, false] {
        let mut d = Driver::new(palette);
        let p = d.expected();
        d.mouse(p, true);
        d.shell["projects"][0]["workspaceRoot"] = json!("/elsewhere");
        d.commands.picker.observe(d.visit());
        d.shell["projects"][0]["workspaceRoot"] = json!("/demo");
        d.commands.picker.observe(d.visit());
        d.mouse(p, false);
        d.render();
        assert!(d.sent.is_empty());
    }
    for field in [
        "thread",
        "visit",
        "environment",
        "archive",
        "deleted",
        "checkout",
        "handoff",
        "access",
        "config",
        "profile",
    ] {
        let mut d = Driver::new(true);
        d.down();
        match field {
            "thread" => {
                d.thread = "thread-b";
                d.detail["thread"]["id"] = json!(d.thread);
                d.shell["threads"][0]["id"] = json!(d.thread);
            }
            "visit" => d.generation += 1,
            "environment" => d.config["environment"]["environmentId"] = json!("next"),
            "archive" => d.detail["thread"]["archivedAt"] = json!("earlier"),
            "deleted" => d.shell["projects"][0]["deletedAt"] = json!("earlier"),
            "checkout" => d.detail["thread"]["worktreePath"] = json!("/other"),
            "handoff" => d.detail["thread"]["handoff"] = json!({"state":"departing"}),
            "access" => d.clock.1 += 1,
            "config" => d.clock.0 += 1,
            "profile" => d.settings.replace_project_profile(4),
            _ => unreachable!(),
        }
        d.frame(vec![key(Key::Enter)]);
        assert!(d.sent.is_empty(), "{field}");
        assert!(!d.commands.picker.open());
    }
}

#[test]
fn text_and_ime_confirmation_are_not_selection_commands() {
    let mut d = Driver::new(true);
    d.frame(vec![Event::Text("expected".into())]);
    d.render();
    assert_eq!(d.commands.picker.points.len(), 1);
    d.frame(vec![
        Event::Ime(ImeEvent::Preedit("한".into())),
        key(Key::Enter),
    ]);
    d.frame(vec![
        key(Key::Enter),
        Event::Ime(ImeEvent::Commit("한".into())),
    ]);
    d.render();
    assert!(d.sent.is_empty());
}

#[test]
fn keys_include_the_model_slug_even_within_one_instance() {
    for palette in [true, false] {
        let mut d = Driver::new(palette);
        d.config["providers"][1]["models"] =
            json!([{"slug":"shared","name":"Same model"},{"slug":"alternate","name":"Same model"}]);
        d.render();
        let p = d.expected();
        d.mouse(p, true);
        d.config["providers"][1]["models"]
            .as_array_mut()
            .unwrap()
            .swap(0, 1);
        d.mouse(p, false);
        d.render();
        assert!(d.sent.is_empty());
    }
    let mut d = Driver::new(true);
    d.config["providers"][1]["models"] =
        json!([{"slug":"shared","name":"Same model"},{"slug":"alternate","name":"Same model"}]);
    d.render();
    d.down();
    d.config["providers"][1]["models"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    d.frame(vec![key(Key::Enter)]);
    assert_eq!(d.sent, [("expected".into(), "shared".into())]);
}

#[test]
fn explicit_instance_custom_only_bypasses_its_own_hidden_slug() {
    let mut d = Driver::new(true);
    d.config["settings"]["providerModelPreferences"] =
        json!({"expected":{"hiddenModels":["shared"]},"other":{"hiddenModels":["shared"]}});
    d.config["settings"]["providerInstances"]["expected"]["config"] =
        json!({"customModels":[{"slug":"shared"}]});
    for row in [1, 2] {
        d.config["providers"][row]["models"][0]["isCustom"] = json!(true);
    }
    d.config["managedPolicy"] = json!({"organization":"Lab","lockedSettings":["defaultModelSelection"],
        "limits":{"clients":["desktop"],"providers":{"allowedDrivers":["codex"]}}});
    d.render();
    assert_eq!(d.commands.picker.points.len(), 2);
    d.down();
    d.frame(vec![key(Key::Enter)]);
    assert_eq!(d.sent, [("expected".into(), "shared".into())]);
}

#[test]
fn modified_repeat_and_new_query_enters_do_not_activate_rows() {
    for kind in ["modifier", "repeat", "query"] {
        let mut d = Driver::new(true);
        let mut enter = key(Key::Enter);
        let mut events = vec![];
        if let Event::Key { modifiers, .. } = &mut enter {
            match kind {
                "modifier" => *modifiers = Modifiers::COMMAND,
                // egui recomputes repeat from held keys. Confirm an IME
                // composition without releasing Enter, then press again.
                "repeat" => d.frame(vec![
                    Event::Ime(ImeEvent::Commit("".into())),
                    key(Key::Enter),
                ]),
                "query" => events.push(Event::Text("expected".into())),
                _ => unreachable!(),
            }
        }
        events.push(enter);
        d.frame(events);
        if kind == "repeat" {
            assert!(d.ctx.input(|i| i.events.iter().any(|e| matches!(
                e,
                Event::Key {
                    key: Key::Enter,
                    repeat: true,
                    ..
                }
            ))));
        }
        d.render();
        assert!(d.sent.is_empty(), "{kind}");
    }
}
