use super::*;
use egui::{CentralPanel, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

fn fixture() -> Value {
    let row = |id| {
        json!({"instanceId":id,"driver":"codex","displayName":"Same",
        "enabled":true,"installed":true,"status":"ready","models":[{"slug":"kept"}]})
    };
    json!({
        "environment":{"environmentId":"local"},
        "settings":{"providerInstances":{"work":{"driver":"codex","config":{"homePath":"fixture-A"}}}},
        "providers":[row("codex"),row("work")]
    })
}

#[test]
fn only_one_unambiguous_installed_local_codex_instance_is_eligible() {
    let mut data = fixture();
    assert!(eligible(&data, "codex") && eligible(&data, "work"));
    data["managedPolicy"] = json!({"organization":"Lab","lockedSettings":["defaultModelSelection"],
        "limits":{"clients":["desktop"],"providers":{"allowedDrivers":["codex"]}}});
    assert!(eligible(&data, "work"));
    for (path, replacement) in [
        ("/environment/environmentId", json!(" ")),
        ("/providers/0/instanceId", json!("work")),
        ("/providers/1/enabled", json!(false)),
        ("/providers/1/installed", json!(false)),
        ("/providers/1/driver", json!("claudeAgent")),
        ("/managedPolicy", json!({})),
        ("/managedPolicy/limits/clients", json!(["remote"])),
        (
            "/managedPolicy/limits/providers/allowedDrivers",
            json!(["claudeAgent"]),
        ),
        (
            "/managedPolicy/limits/providers/allowedDrivers",
            json!("codex"),
        ),
        ("/settings/providerInstances/work", json!({})),
        ("/settings/providerInstances/work/driver", json!("pi")),
        (
            "/settings/providerInstances/work/config",
            json!({"setupMode":"managed"}),
        ),
        (
            "/settings/providerInstances/work/config",
            json!({"setupMode":false}),
        ),
    ] {
        let mut invalid = data.clone();
        *invalid.pointer_mut(path).unwrap() = replacement;
        assert!(!eligible(&invalid, "work"), "{path}");
    }
    data["settings"]["providers"]["codex"] = json!({"setupMode":"managed"});
    assert!(!eligible(&data, "work"));
    data["settings"]["providerInstances"]["work"]["config"]["setupMode"] = json!("existing");
    assert!(eligible(&data, "work") && !eligible(&data, "codex"));
    data["settings"]["providers"]["codex"]["enabled"] = json!(false);
    assert!(!eligible(&data, "work"));
}

fn response(outcome: Outcome) -> Value {
    let mut row = fixture()["providers"][1].take();
    if !matches!(outcome, Outcome::Ready) {
        let message = match outcome {
            Outcome::Launch => {
                "Could not start Codex CLI. Check the executable and its permissions."
            }
            Outcome::Initialize => "Codex app-server did not complete initialization.",
            Outcome::Timeout => "Timed out while checking Codex app-server provider status.",
            _ => "/fixture/PRIVATE-cli-output",
        };
        row["status"] = json!("error");
        row["installed"] = json!(outcome != Outcome::Launch);
        row["auth"] = json!({"status":"unknown"});
        row["message"] = json!(message);
    }
    json!({"providers":[row]})
}

#[test]
fn matches_only_known_single_row_reply_shapes() {
    for status in [
        Outcome::Ready,
        Outcome::Launch,
        Outcome::Initialize,
        Outcome::Timeout,
    ] {
        let result = response(status);
        assert_eq!(Outcome::from_reply(&result, "work"), Some(status));
        assert_eq!(Outcome::from_reply(&result, "codex"), None);
        let row = &result["providers"][0];
        let double = json!({"providers":[row,row]});
        assert_eq!(Outcome::from_reply(&double, "work"), None);
    }
    for (key, value) in [
        ("installed", json!(true)),
        ("enabled", json!(false)),
        ("auth", json!({"status":"authenticated"})),
        ("driver", json!("pi")),
        ("message", json!("/fixture/PRIVATE-invalid")),
    ] {
        let mut result = response(Outcome::Launch);
        result["providers"][0][key] = value;
        assert_eq!(Outcome::from_reply(&result, "work"), None);
    }
    assert_eq!(Outcome::from_reply(&json!({"providers":[]}), "work"), None);
    let mut unavailable = response(Outcome::Unknown);
    assert_eq!(Outcome::from_reply(&unavailable, "work"), None);
    unavailable["providers"][0]["message"] =
        json!("Could not complete the Codex provider status check.");
    assert_eq!(
        Outcome::from_reply(&unavailable, "work"),
        Some(Outcome::Unknown)
    );
}

struct Demo {
    ctx: Context,
    config: Value,
    check: Check,
    generation: u64,
    clock: Clock,
    ready: bool,
    commands: Vec<Value>,
    point: Option<Pos2>,
}

impl Demo {
    fn new() -> Self {
        Self {
            ctx: Default::default(),
            config: fixture(),
            check: Default::default(),
            generation: 7,
            clock: (12, 4),
            ready: true,
            commands: vec![],
            point: None,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> String {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 420.))),
            events,
            ..Default::default()
        };
        self.point = None;
        let output = self.ctx.run(raw, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let view = View {
                    config: &self.config,
                    generation: self.generation,
                    clock: self.clock,
                    ready: self.ready,
                };
                self.check.retain(&self.config, self.generation, self.clock);
                for p in rows(&self.config, "providers") {
                    let id = s(p, "instanceId");
                    ui.push_id(id, |ui| {
                        if let Some(response) = self
                            .check
                            .card(ui, view, id, |input| self.commands.push(input))
                            && id == "work"
                        {
                            self.point = Some(response.interact_rect.center());
                        }
                    });
                }
            });
        });
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(txt) => Some(txt.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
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

    fn click(&mut self) {
        self.frame(vec![]);
        let pos = self.point.unwrap();
        self.button(pos, true);
        self.button(pos, false);
    }

    fn deliver(&mut self, reply: Result<Value, String>) {
        self.check
            .finish(&self.config, self.generation, self.clock, reply);
    }
}

#[test]
fn explicit_pointer_release_only_once_then_scoped_error_and_recovery() {
    crate::locale::activate(crate::locale::Language::Korean);
    let mut d = Demo::new();
    let original = d.config.clone();
    let first = d.frame(vec![]);
    assert_eq!(first.matches("실행 상태 확인").count(), 2);
    d.ready = false;
    d.click();
    d.ready = true;
    let pos = d.point.unwrap();
    d.button(pos, true);
    assert!(d.commands.is_empty());
    d.button(pos, false);
    d.click();
    assert_eq!(
        d.commands,
        vec![json!({"instanceId":"work","fresh":true,"refreshModels":true})]
    );
    assert!(d.frame(vec![]).contains("실행 확인 중"));
    d.clock.0 += 1;
    d.ready = false;
    d.deliver(Ok(response(Outcome::Launch)));
    assert!(!d.frame(vec![]).contains(Outcome::Launch.label()));
    let mut next = original.clone();
    next["providers"][1]["checkedAt"] = json!("later");
    d.check.config_changed(&original, &next);
    d.config = next;
    d.ready = true;
    let text = d.frame(vec![]);
    assert_eq!(text.matches(Outcome::Launch.label()).count(), 1);
    d.click();
    d.clock.0 += 1;
    d.deliver(Ok(response(Outcome::Ready)));
    let text = d.frame(vec![]);
    assert!(text.contains(Outcome::Ready.label()) && !text.contains(Outcome::Launch.label()));
    assert_eq!(
        d.config["providers"][1]["models"],
        original["providers"][1]["models"]
    );
    assert_eq!(d.commands.len(), 2);
}

#[test]
fn old_tickets_are_not_reused_after_replacement_or_switch_back() {
    for case in 0..8 {
        let mut d = Demo::new();
        d.click();
        d.clock.0 += 1;
        match case {
            0 => d.clock.0 += 2,
            1 => d.clock.1 += 2,
            2 => d.generation += 2,
            3 => d.check.clear(),
            4..=6 => {
                let mut changed = d.config.clone();
                match case {
                    4 => {
                        changed["settings"]["providerInstances"]["work"]["config"]["homePath"] =
                            json!("fixture-B")
                    }
                    5 => changed["environment"]["environmentId"] = json!("local-B"),
                    _ => {
                        changed["managedPolicy"] = json!({"organization":"Lab","lockedSettings":[],"limits":{"providers":{"allowedDrivers":[]}}})
                    }
                }
                d.check.config_changed(&d.config, &changed);
                d.check.config_changed(&changed, &d.config);
            }
            _ => d.clock.0 -= 1,
        }
        d.deliver(Ok(response(Outcome::Ready)));
        assert!(d.check.0.is_none(), "{case}");
        assert!(!d.frame(vec![]).contains(Outcome::Ready.label()));
    }
    let mut d = Demo::new();
    d.frame(vec![]);
    let pos = d.point.unwrap();
    d.button(pos, true);
    d.clock.0 += 2;
    d.button(pos, false);
    assert!(d.commands.is_empty());
}

#[test]
fn no_raw_messages_paths_or_old_results_survive_a_new_check() {
    let mut d = Demo::new();
    for reply in [
        Err("PRIVATE raw error".to_owned()),
        Ok(response(Outcome::Unknown)),
    ] {
        d.click();
        d.clock.0 += 1;
        d.deliver(reply);
        let text = d.frame(vec![]);
        assert!(text.contains(Outcome::Unknown.label()) && !text.contains("PRIVATE"));
        d.clock.0 += 1;
        assert!(!d.frame(vec![]).contains(Outcome::Unknown.label()));
    }
}

#[test]
fn switching_language_does_not_start_a_new_check_or_turn_a_launch_error_into_success() {
    use crate::locale::{Language::*, activate};
    activate(English);
    let mut d = Demo::new();
    assert_eq!(d.frame(vec![]).matches("Check launch status").count(), 2);
    d.click();
    assert!(d.frame(vec![]).contains("Checking launch status…"));
    activate(Korean);
    assert!(d.frame(vec![]).contains("실행 확인 중…"));
    d.clock.0 += 1;
    d.deliver(Ok(response(Outcome::Launch)));
    assert!(d.frame(vec![]).contains("Codex를 시작하지 못했습니다."));
    activate(English);
    let text = d.frame(vec![]);
    assert!(text.contains("Could not start Codex.") && !text.contains(Outcome::Ready.label()));
    assert_eq!(
        d.commands,
        vec![json!({"instanceId":"work","fresh":true,"refreshModels":true})]
    );
}
