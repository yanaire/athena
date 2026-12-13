use super::*;
use crate::locale::{Language, activate};
use egui::{Event, FullOutput, Key, PointerButton, Pos2, RawInput, Shape};

#[test]
fn lane_follows_real_canvas_thresholds_and_existing_width_preferences() {
    for (w, h, visible) in [
        (1011., 184., false),
        (1012., 183., false),
        (1012., 184., true),
    ] {
        assert_eq!(fits(Rect::from_min_size(Pos2::ZERO, vec2(w, h))), visible);
    }
    // Measured Chromium v0.1.15 examples, plus a collapsed rail and a wide workspace.
    for (window, rail, preference, left, width) in [
        (1268., 256., "comfortable", 304., 640.),
        (1280., 256., "comfortable", 304., 652.),
        (1440., 256., "comfortable", 380., 736.),
        (1440., 256., "wide", 304., 812.),
        (1440., 256., "full", 304., 812.),
        (1024., 0., "comfortable", 48., 652.),
        (1744., 256., "comfortable", 632., 736.),
    ] {
        let settings =
            crate::settings::Settings::new(&json!({"preferences":{"chatWidth":preference}}));
        let mut rect = Rect::from_min_max(pos2(rail, 52.), pos2(window, 800.));
        let lane = |r| settings.prefs.chat_width.lane(r, window);
        let available = canvas_width(rect, lane(rect));
        rect.max.x = rect.min.x + available;
        let chat = lane(rect);
        assert_eq!((chat.left(), chat.width()), (left, width));
        assert!(chat.right() <= window - 324.);
    }
}

struct Driver {
    ctx: Context,
    card: Card<'static>,
    canvas: Rect,
    hits: Vec<Action>,
}

impl Driver {
    fn new() -> Self {
        activate(Language::English);
        let mut d = Self {
            ctx: Context::default(),
            card: Card {
                visit: Id::new("visit"),
                environment: "Render scenarios",
                portable: false,
                editor: false,
                scripts: false,
                enabled: true,
                git: Some(Git {
                    branch: "main",
                    changes: "+0 -0".to_owned(),
                    can_commit: false,
                }),
            },
            canvas: Rect::from_min_max(pos2(256., 52.), pos2(1280., 800.)),
            hits: Vec::new(),
        };
        d.frame(vec![]);
        d
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_max(Pos2::ZERO, self.canvas.max)),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        if let Some(a) = self.card.draw(ui, self.canvas) {
                            self.hits.push(a);
                        }
                    });
            },
        )
    }
    fn press(&mut self, y: f32, pressed: bool) {
        let pos = pos2(1088., y);
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]);
    }
    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
    }
}

#[test]
fn original_inline_card_matches_both_desktop_sizes_and_compacts_for_short_windows() {
    let mut d = Driver::new();
    for (w, h, expected, labels) in [
        (
            1280.,
            800.,
            231.,
            vec![
                "Render scenarios",
                "Open in editor",
                "Add project script",
                "main",
                "Commit",
                "Changes",
                "+0 -0",
            ],
        ),
        (
            1440.,
            900.,
            231.,
            vec![
                "Render scenarios",
                "Open in editor",
                "Add project script",
                "main",
                "Commit",
                "Changes",
                "+0 -0",
            ],
        ),
        (
            1280.,
            275.,
            199.,
            vec![
                "Open in editor",
                "Add project script",
                "main",
                "Commit",
                "Changes",
                "+0 -0",
            ],
        ),
        (
            1280.,
            236.,
            160.,
            vec!["Add project script", "main", "Commit", "Changes", "+0 -0"],
        ),
    ] {
        d.canvas.max = pos2(w, h);
        let r = Rect::from_min_size(pos2(w - 292., 64.), vec2(280., expected));
        for dark in [true, false] {
            apply(&d.ctx, dark, [61, 91, 203]);
            let out = d.frame(vec![]);
            assert!(
                out.shapes
                    .iter()
                    .any(|s| matches!(&s.shape,Shape::Rect(p) if p.rect==r && p.fill==surface()))
            );
            let mut shown = vec![];
            for s in &out.shapes {
                if let Shape::Text(t) = &s.shape {
                    assert!(r.contains_rect(Rect::from_min_size(t.pos, t.galley.size())));
                    shown.push(t.galley.text());
                }
            }
            // The right-aligned change totals can be painted before the label.
            assert_eq!(shown.len(), labels.len());
            for expected in &labels {
                assert!(shown.contains(expected), "{expected}");
            }
        }
    }
    assert!(d.hits.is_empty());
}

#[test]
fn keyboard_skips_unavailable_actions_and_keeps_its_target_across_language_changes() {
    let mut d = Driver::new();
    d.key(Key::Tab);
    for action in [
        Action::Files,
        Action::Scripts,
        Action::Branch,
        Action::Changes,
    ] {
        let id = d.card.visit.with(action);
        assert_eq!(d.ctx.memory(|m| m.focused()), Some(id));
        activate(Language::Korean);
        d.frame(vec![]);
        assert_eq!(d.ctx.memory(|m| m.focused()), Some(id));
        d.key(Key::Enter);
        activate(Language::English);
        d.key(Key::Tab);
    }
    assert_eq!(
        d.hits,
        [
            Action::Files,
            Action::Scripts,
            Action::Branch,
            Action::Changes
        ]
    );
}

#[test]
fn held_or_disabled_actions_cannot_move_between_checkouts() {
    let mut d = Driver::new();
    d.press(204., true);
    d.card.visit = Id::new("later visit");
    d.press(204., false);
    for y in [121., 236.] {
        d.press(y, true);
        d.press(y, false);
    }
    d.card.enabled = false;
    d.frame(vec![]);
    d.press(268., true);
    d.press(268., false);
    assert!(d.hits.is_empty());
    d.card.enabled = true;
    d.card.editor = true;
    d.card.git.as_mut().unwrap().can_commit = true;
    d.frame(vec![]);
    for y in [89., 121., 153., 204., 236., 268.] {
        d.press(y, true);
        d.press(y, false);
    }
    assert_eq!(
        d.hits,
        [
            Action::Files,
            Action::Editor,
            Action::Scripts,
            Action::Branch,
            Action::Commit,
            Action::Changes
        ]
    );
}

#[test]
fn show_only_observed_status_and_never_echo_paths_or_cross_environment_data() {
    activate(Language::English);
    let mut git = json!({"isRepo":true,"refName":"feature/panel",
        "workingTree":{"rootPath":"/repo","files":[{"path":"private-file"}],"insertions":0,"deletions":0}});
    fn read(v: &Value) -> Option<Git<'_>> {
        Git::read(v, "private-env", "/repo/subdirectory")
    }
    let status = read(&git).unwrap();
    assert!(status.can_commit && status.branch == "feature/panel" && status.changes == "+0 -0");
    git["workingTree"]["insertions"] = Value::Null;
    git["workingTree"]["filesOmitted"] = json!(true);
    let status = read(&git).unwrap();
    assert!(!status.can_commit && status.changes.is_empty());
    for hidden in [
        "/private/root",
        "C:\\private",
        "bad\nprivate",
        "private-env",
        "",
    ] {
        git["refName"] = json!(hidden);
        assert_eq!(read(&git).unwrap().branch, "Branch");
    }
    assert!(Git::read(&git, "private-env", "/repo-two").is_none());
    git["environmentId"] = json!("other");
    assert!(read(&git).is_none());
    assert!(read(&Value::Null).is_none());
}

#[test]
fn central_panel_keeps_the_composer_id_and_clips_chat_before_the_card() {
    let ctx = Context::default();
    let width = crate::settings::Preferences::default().chat_width;
    let mut original_id = None;
    for (window, open, x, w) in [
        (1280., true, 304., 652.),
        (1280., false, 400., 736.),
        (1024., false, 304., 672.),
        (1440., true, 380., 736.),
    ] {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(window, 800.))),
                ..Default::default()
            },
            |ctx| {
                egui::SidePanel::left("rail")
                    .exact_width(256.)
                    .show(ctx, |_| {});
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let canvas = ui.available_rect_before_wrap();
                        let child =
                            chat_child(ui, canvas, open.then(|| width.lane(canvas, window)));
                        let lane = width.lane(child.available_rect_before_wrap(), window);
                        assert_eq!((lane.left(), lane.width()), (x, w));
                        assert_eq!(child.id(), *original_id.get_or_insert(child.id()));
                        if open {
                            assert!(child.clip_rect().right() <= window - 292.);
                        }
                    });
            },
        );
    }
}
