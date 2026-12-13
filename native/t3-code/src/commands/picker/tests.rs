use super::*;
use egui::{Event, ImeEvent, PointerButton, Pos2, RawInput, Rect, vec2};

mod cycle_keys;
mod docked;
mod effort;
mod favorite_order;
mod interrupted;
mod jump_keys;
mod query_left;
mod stars;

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
    allow_favorites: bool,
    starred: Vec<FavoriteIntent>,
    painted: Vec<String>,
    drawn: Vec<(String, Pos2)>,
    icons: Vec<(egui::TextureId, Pos2)>,
    reported: Vec<egui::WidgetInfo>,
    screen: egui::Vec2,
    docked: bool,
    status: display::Status,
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
            allow_favorites: false,
            starred: vec![],
            painted: vec![],
            drawn: vec![],
            icons: vec![],
            reported: vec![],
            screen: vec2(1360., 880.),
            docked: false,
            status: display::Status::default(),
        };
        d.render();
        if palette {
            d.commands.picker.start();
        } else {
            let p = d.commands.picker.control;
            d.click(p);
            d.render();
            assert_eq!(d.matches(), ["codex"]);
            assert!(d.sent.is_empty());
            let all = d.tab_pos(crate::locale::tr("All", "전체"));
            d.click(all);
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
            "codex",
        )
    }
    fn frame(&mut self, events: Vec<Event>) {
        self.frame_with_focus(events, true);
    }
    fn frame_with_focus(&mut self, events: Vec<Event>, focused: bool) {
        let ctx = self.ctx.clone();
        let output = ctx.run(
            RawInput {
                focused,
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
                ..Default::default()
            },
            |ctx| {
                self.commands.begin_keyboard_frame(ctx, self.thread);
                self.commands.picker.observe(self.visit());
                let picker = &mut self.commands.picker;
                picker.points.clear();
                let active = ("codex", "first");
                egui::CentralPanel::default().show(ctx, |ui| {
                    if self.docked {
                        let panel = Rect::from_min_max(
                            egui::pos2(8., self.screen.y - 60.),
                            egui::pos2(self.screen.x - 126., self.screen.y - 28.),
                        );
                        let mut bar = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(panel)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        picker.trigger(&mut bar, &self.config, active);
                    } else {
                        picker.trigger(ui, &self.config, active);
                    }
                });
                let composing = self.commands.ime_owner.is_some();
                // The harness has no application or workspace. Test the
                // normal modelPickerOpen rule and competing inactive rules.
                let step = picker.menu_step(ctx, &self.config, composing, jump_keys::applies);
                let input = WindowInput {
                    composing,
                    allow_favorites: self.allow_favorites,
                    jump_labels: jumps::labels(&self.config, jump_keys::applies),
                    step,
                };
                match picker.window(ctx, &self.config, active, self.status, input) {
                    Some(Pick::Model(ticket)) => self.sent.extend(self.commands.picker.checked(
                        self.visit(),
                        &self.config,
                        &self.detail,
                        ticket,
                    )),
                    Some(Pick::Favorite(request)) => {
                        self.starred.extend(self.commands.picker.checked_favorite(
                            self.visit(),
                            &self.config,
                            &self.detail,
                            self.allow_favorites,
                            request,
                        ))
                    }
                    None => {}
                }
            },
        );
        self.reported.extend(
            output
                .platform_output
                .events
                .iter()
                .map(|event| event.widget_info().clone()),
        );
        self.icons = output
            .shapes
            .iter()
            .filter_map(|clip| {
                let egui::Shape::Mesh(mesh) = &clip.shape else {
                    return None;
                };
                let rect = mesh.calc_bounds();
                clip.clip_rect
                    .contains(rect.center())
                    .then_some((mesh.texture_id, rect.center()))
            })
            .collect();
        self.drawn = output
            .shapes
            .iter()
            .filter_map(|clip| {
                let egui::Shape::Text(t) = &clip.shape else {
                    return None;
                };
                let pt = t.pos + t.galley.rect.center().to_vec2();
                clip.clip_rect
                    .contains(pt)
                    .then(|| (t.galley.text().to_owned(), pt))
            })
            .collect();
        // Check the visible label in the real clipped output, independently
        // of the picker's own hit rectangles and activation guard.
        self.painted = output
            .shapes
            .into_iter()
            .filter_map(|clip| {
                let egui::Shape::Text(text) = clip.shape else {
                    return None;
                };
                let (_, label) = text.galley.job.text.split_once("   /   ")?;
                clip.clip_rect
                    .contains(text.pos + text.galley.size() * 0.5)
                    .then(|| label.to_owned())
            })
            .collect();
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
    fn tab_pos(&self, label: &str) -> Pos2 {
        self.commands
            .picker
            .search
            .as_ref()
            .unwrap()
            .tabs
            .iter()
            .find(|t| t.0 == label)
            .unwrap()
            .1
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
                .checked(d.visit(), config, &d.detail, ticket())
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

impl Driver {
    fn query(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.render();
        assert!(self.sent.is_empty());
    }
    fn matches(&self) -> Vec<&str> {
        self.commands
            .picker
            .points
            .iter()
            .map(|row| row.0.as_str())
            .collect()
    }
}

#[test]
fn search_combines_real_provider_model_and_slug_fields_but_not_other_rows() {
    for (query, wanted) in [
        ("copilot opus", true),
        ("coplt op", true),
        ("codex opus", true),
        ("copilot shared", true),
        ("연구팀 opus", true),
        ("ct opus", false),
        ("copilot first", false),
        ("copilot absent", false),
        ("expected opus", false),
    ] {
        let mut d = Driver::new(true);
        d.config["providers"][1]["displayName"] = json!("연구팀 GitHub Copilot");
        d.config["providers"][1]["models"][0]["name"] = json!("Claude Opus 4.7");
        let before = d.config.clone();
        d.query(query);
        if wanted {
            assert_eq!(d.matches(), ["expected"], "{query}");
            d.frame(vec![key(Key::Enter)]);
            assert_eq!(d.sent, [("expected".into(), "shared".into())]);
        } else {
            assert!(d.matches().is_empty(), "{query}");
            d.frame(vec![key(Key::Enter)]);
            assert!(d.sent.is_empty());
        }
        assert_eq!(d.config, before);
    }
}

#[test]
fn search_exact_name_precedes_version_extensions_and_highlight_stays_on_key() {
    for pointer in [false, true] {
        let mut d = Driver::new(true);
        d.config["providers"][0]["models"][0]["name"] = json!("GPT-6.1 Sol");
        d.config["providers"][1]["models"][0]["name"] = json!("GPT-6 Sol");
        d.config["settings"]["favorites"] = json!([{"provider":"codex","model":"first"}]);
        d.query(" gpt-6   SOL ");
        assert_eq!(d.matches(), ["expected", "codex"]);
        let pos = d.expected();
        if pointer {
            d.mouse(pos, true);
        }
        d.config["providers"][0]["models"][0]["name"] = json!("GPT-6 Sol");
        d.config["providers"][1]["models"][0]["name"] = json!("GPT-6.1 Sol");
        d.render();
        assert_eq!(d.matches(), ["codex", "expected"]);
        if pointer {
            d.mouse(pos, false);
            assert!(d.sent.is_empty());
        } else {
            d.frame(vec![key(Key::Enter)]);
            assert_eq!(d.sent, [("expected".into(), "shared".into())]);
        }
    }
}

#[test]
fn search_does_not_promote_a_neighbor_after_the_highlight_stops_matching() {
    for hide in [false, true] {
        let mut d = Driver::new(true);
        d.config["settings"]["favorites"] = json!([{"provider":"other","model":"shared"}]);
        d.render();
        assert_eq!(d.matches(), ["codex", "expected", "other"]);
        d.query("codex shared");
        assert_eq!(d.matches(), ["other", "expected"]);
        if hide {
            d.config["settings"]["providerModelPreferences"] =
                json!({"other":{"hiddenModels":["shared"]}});
        } else {
            d.config["providers"][2]["models"][0]["slug"] = json!("gone");
        }
        d.frame(vec![key(Key::Enter)]);
        assert!(d.sent.is_empty());
        assert!(!d.commands.picker.open());
    }
}

#[test]
fn optional_subprovider_and_short_name_are_only_matched_when_present() {
    let mut d = Driver::new(true);
    d.config["providers"][1]["models"][0]["subProvider"] = json!("GitHub Copilot");
    d.config["providers"][1]["models"][0]["shortName"] = json!("Opus");
    d.query("coplt op");
    assert_eq!(d.matches(), ["expected"]);
    d.config["providers"][1]["models"][0]["subProvider"] = Value::Null;
    d.frame(vec![key(Key::Enter)]);
    assert!(d.sent.is_empty());
    assert!(!d.commands.picker.open());
}

#[test]
fn pasted_terms_are_not_truncated_into_a_valid_selection() {
    let mut d = Driver::new(true);
    d.query(&("same ".repeat(64) + "missing"));
    assert!(d.matches().is_empty());
    d.frame(vec![key(Key::Enter)]);
    assert!(d.sent.is_empty());
}

fn long_palette() -> Driver {
    let mut d = Driver::new(true);
    let models: Vec<_> = (0..72)
        .map(|i| {
            let slug = if i == 0 {
                "first".to_owned()
            } else {
                format!("m{i}")
            };
            let name = if i == 43 {
                "Research".to_owned()
            } else {
                format!("Research mode {i}")
            };
            json!({"slug":slug,"name":name})
        })
        .collect();
    d.config["providers"][0]["models"] = json!(models);
    d.render();
    d
}

impl Driver {
    fn settle(&mut self) {
        for _ in 0..30 {
            self.frame(vec![]);
        }
    }
    fn press(&mut self, k: Key) {
        self.frame(vec![key(k)]);
        let mut release = key(k);
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        self.frame(vec![release]);
    }
    fn highlight(&self) -> (&str, bool) {
        let state = self.commands.picker.search.as_ref().unwrap();
        (&state.highlighted.as_ref().unwrap().slug, state.visible)
    }
}

#[test]
fn query_and_keyboard_navigation_reveal_the_selected_row_in_a_long_palette() {
    let mut d = long_palette();
    for _ in 0..25 {
        d.press(Key::ArrowDown);
    }
    d.settle();
    assert_eq!(d.highlight(), ("m25", true));
    assert!(d.painted.iter().any(|v| v == "Research mode 25"));
    d.query("Research");
    d.settle();
    assert_eq!(d.highlight(), ("m43", true));
    assert!(d.painted.iter().any(|v| v == "Research"));
    assert!(d.sent.is_empty());
    d.press(Key::Enter);
    assert_eq!(d.sent, [("codex".into(), "m43".into())]);
}

#[test]
fn a_hidden_row_requires_a_second_enter_after_it_is_visible() {
    let mut d = long_palette();
    d.query("Research");
    d.settle();
    assert_eq!(d.highlight(), ("m43", true));
    assert!(d.painted.iter().any(|v| v == "Research"));
    // A live title update moves the active pair far down without changing
    // its key. It must not cause an automatic selection or pin the scrollbar.
    d.config["providers"][0]["models"][43]["name"] = json!("Research mode 43");
    d.settle();
    assert_eq!(d.highlight(), ("m43", false));
    assert!(!d.painted.iter().any(|v| v == "Research mode 43"));
    d.press(Key::Enter);
    assert!(d.sent.is_empty());
    d.settle();
    assert_eq!(d.highlight(), ("m43", true));
    assert!(d.painted.iter().any(|v| v == "Research mode 43"));
    d.press(Key::Enter);
    assert_eq!(d.sent, [("codex".into(), "m43".into())]);
}

#[test]
fn scroll_does_not_follow_an_uncommitted_query_or_take_focus() {
    let mut d = long_palette();
    for _ in 0..25 {
        d.press(Key::ArrowDown);
    }
    d.settle();
    let focus = d.ctx.memory(|m| m.focused()).unwrap();
    d.frame(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("Research".into())),
        key(Key::Enter),
    ]);
    d.settle();
    assert_eq!(d.commands.ime_owner, Some(focus));
    assert!(!d.painted.iter().any(|v| v == "Research"));
    d.frame(vec![
        Event::Ime(ImeEvent::Commit("Research".into())),
        key(Key::Enter),
    ]);
    d.settle();
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(focus));
    assert!(d.painted.iter().any(|v| v == "Research"));
    assert!(d.sent.is_empty());
}

#[test]
fn manual_wheel_scroll_does_not_snap_back_until_an_explicit_key() {
    let mut d = long_palette();
    d.query("Research");
    d.settle();
    let p = d.commands.picker.points[0].2;
    d.frame(vec![
        Event::PointerMoved(p),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., -435.),
            modifiers: Modifiers::NONE,
        },
    ]);
    d.settle();
    assert!(!d.painted.iter().any(|v| v == "Research"));
    assert_eq!(d.highlight(), ("m43", false));
    d.press(Key::Enter);
    d.settle();
    assert!(d.painted.iter().any(|v| v == "Research"));
    assert!(d.sent.is_empty());
}
impl Driver {
    fn trigger(&mut self) {
        self.press(Key::Escape);
        self.render();
        assert!(!self.commands.picker.open());
        self.click(self.commands.picker.control);
        self.render();
        assert!(self.commands.picker.open());
        assert!(self.sent.is_empty());
    }
    fn browse(&mut self, label: &str) {
        self.click(self.tab_pos(label));
        self.render();
        assert!(self.sent.is_empty());
    }
}

#[test]
fn pointer_opens_active_then_account_filter_searches_everywhere_and_restores() {
    let mut d = Driver::new(false);
    let before = d.config.clone();
    d.trigger();
    assert_eq!(d.matches(), ["codex"]);
    d.browse("[expected] Same provider");
    assert_eq!(d.matches(), ["expected"]);
    d.query("other");
    assert_eq!(d.matches(), ["other"]);
    assert!(d.commands.picker.search.as_ref().unwrap().tabs.is_empty());
    for _ in 0..5 {
        d.press(Key::Backspace);
    }
    d.render();
    assert_eq!(d.matches(), ["expected"]);
    d.press(Key::Enter);
    assert_eq!(d.sent, [("expected".into(), "shared".into())]);
    assert_eq!(d.config, before);
}

#[test]
fn only_exact_visible_favorites_override_the_initial_pointer_filter() {
    let mut d = Driver::new(true);
    d.config["settings"]["providerModelPreferences"] =
        json!({"expected":{"hiddenModels":["shared"]}});
    d.config["settings"]["favorites"] = json!([
        {"provider":"expected","model":"shared"},
        {"provider":"other","model":"unknown"}
    ]);
    d.trigger();
    assert_eq!(d.matches(), ["codex"]);
    d.browse(crate::locale::tr("Favorites", "즐겨찾기"));
    assert!(d.matches().is_empty());
    d.press(Key::Enter);
    assert!(d.sent.is_empty());
    d.config["settings"]["favorites"] = json!([{"provider":"other","model":"shared"}]);
    let before = d.config.clone();
    d.trigger();
    assert_eq!(d.matches(), ["other"]);
    d.query("first");
    assert_eq!(d.matches(), ["codex"]);
    d.press(Key::Escape);
    assert!(!d.commands.picker.open());
    assert!(d.sent.is_empty());
    assert_eq!(d.config, before);
}

#[test]
fn provider_change_and_ime_keys_are_not_model_actions() {
    for palette in [false, true] {
        let mut d = Driver::new(palette);
        d.browse("[other] Same provider");
        assert_eq!(d.matches(), ["other"]);
        d.frame(vec![
            Event::Ime(ImeEvent::Preedit("ㅎ".into())),
            key(Key::Enter),
        ]);
        d.frame(vec![
            key(Key::Escape),
            Event::Ime(ImeEvent::Commit("한".into())),
        ]);
        d.render();
        assert!(d.sent.is_empty());
        assert!(d.commands.picker.open());
        d.press(Key::Escape);
        assert!(!d.commands.picker.open());
        assert!(d.sent.is_empty());
    }
}

#[test]
fn selected_account_must_remain_available_even_while_query_is_global() {
    for change in ["auth", "provider", "active", "policy"] {
        let mut d = Driver::new(false);
        d.browse("[expected] Same provider");
        d.query("other");
        assert_eq!(d.matches(), ["other"]);
        match change {
            "auth" => {
                d.config["providers"][1]["auth"] = json!({"status":"authenticated","source":"new"})
            }
            "provider" => {
                d.config["settings"]["providerInstances"]["expected"]["enabled"] = json!(false)
            }
            "active" => d.config["providers"][0]["auth"] = json!({"status":"unauthenticated"}),
            _ => {
                d.config["managedPolicy"] = json!({"organization":"Lab","lockedSettings":[],"limits":{"providers":{"allowedDrivers":["pi"]}}})
            }
        }
        d.press(Key::Enter);
        assert!(!d.commands.picker.open(), "{change}");
        assert!(d.sent.is_empty(), "{change}");
    }
}

#[test]
fn a_removed_or_reordered_provider_tab_cannot_switch_to_a_neighbor_on_release() {
    for hide in [true, false] {
        let mut d = Driver::new(false);
        let p = d.tab_pos("[expected] Same provider");
        d.mouse(p, true);
        if hide {
            d.config["providers"][1]["enabled"] = json!(false);
        } else {
            d.reverse();
        }
        d.frame(vec![]);
        d.mouse(p, false);
        d.render();
        assert!(d.sent.is_empty());
        assert!(matches!(
            d.commands.picker.search.as_ref().unwrap().scope,
            Scope::All
        ));
    }
}
#[test]
fn pointer_highlights_current_slug_even_if_not_first_and_uses_only_display_labels() {
    let mut d = Driver::new(true);
    d.config["providers"][0]["models"] = json!([
        {"slug":"another","name":"Another"},
        {"slug":"first","name":"Current"}
    ]);
    d.config["providers"][0]["auth"] = json!({"status":"authenticated","source":"not-for-display"});
    d.config["settings"]["providers"]["codex"] = json!({"localFolder":"private-directory"});
    let before = d.config.clone();
    d.trigger();
    assert_eq!(d.highlight(), ("first", true));
    assert_eq!(
        filters::title(&d.config, ("codex", "first")),
        "[codex] Same provider · Current"
    );
    assert_eq!(d.matches(), ["codex", "codex"]);
    d.query("not-for-display");
    assert!(d.matches().is_empty());
    d.press(Key::Escape);
    assert!(d.sent.is_empty());
    assert_eq!(d.config, before);
}

#[cfg(feature = "smoke")]
#[test]
fn smoke_probe_targets_the_actual_model_button() {
    let mut d = Driver::new(true);
    d.press(Key::Escape);
    d.render();
    assert!(!d.commands.picker.open());
    let id = d
        .commands
        .picker
        .trigger_id
        .expect("instrumented model button");
    let target = d.ctx.read_response(id).expect("current visible button");
    assert!(target.enabled() && target.interact_rect.is_positive());
    assert_eq!(target.interact_rect.center(), d.commands.picker.control);
    d.click(target.interact_rect.center());
    d.render();
    assert!(d.commands.picker.open());
    assert_eq!(d.matches(), ["codex"]);
    d.press(Key::Escape);
    d.render();
    assert!(!d.commands.picker.open());
    assert!(d.sent.is_empty());
}
