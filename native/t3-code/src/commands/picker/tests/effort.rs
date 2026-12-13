use super::*;

fn fixture() -> Driver {
    let mut d = Driver::new(true);
    d.screen = vec2(1024., 656.);
    d.docked = true;
    d.config["providers"][0]["displayName"] = json!("Codex");
    d.config["providers"][0]["supportedRuntimeModes"] = json!(["approval-required"]);
    d.config["providers"][0]["models"] = json!([
        {"slug":"first","name":"GPT-6 Astra","capabilities":null},
        {"slug":"second","name":"GPT-5.5","capabilities":{"optionDescriptors":[]}}
    ]);
    d.config["providers"][1]["models"] = json!([
        {"slug":"first","name":"GPT-6 Astra","capabilities":{"optionDescriptors":[]}}
    ]);
    d.detail["thread"]["providerInstanceId"] = json!("codex");
    d.detail["thread"]["modelSelection"] = json!({"instanceId":"codex","model":"first"});
    d.shell["threads"][0] = d.detail["thread"].clone();
    d
}

fn status(d: &Driver, options: &Value) -> display::Status {
    display::Status::for_current(
        &d.config,
        ("codex", "first"),
        "approval-required",
        options,
        &d.detail["thread"],
        false,
        d.shell["threads"].get(0),
    )
}

#[test]
fn only_the_active_empty_model_gets_the_localized_no_levels_label() {
    use crate::locale::{Language, activate};
    for (lang, label) in [
        (Language::Korean, "추론 수준 없음"),
        (Language::English, "No effort levels"),
    ] {
        activate(lang);
        let mut d = fixture();
        let before = (d.config.clone(), d.detail.clone());
        d.status = status(&d, &json!({}));
        d.trigger();
        assert!(d.drawn.iter().any(|(s, _)| s == label));
        assert!(d.drawn.iter().any(|(s, _)| s == tr("Supervised", "감독")));
        d.press(Key::ArrowDown);
        assert_eq!(d.highlight(), ("second", true));
        d.query("5.5");
        assert!(d.drawn.iter().any(|(s, _)| s == label));
        d.press(Key::Escape);
        assert!(d.sent.is_empty() && d.starred.is_empty());
        assert_eq!((d.config, d.detail), before);
    }
}

#[test]
fn empty_draft_does_not_replace_explicit_or_ambiguous_wire_options() {
    let mut d = fixture();
    for (raw, empty) in [
        (json!({}), true),
        (json!([]), true),
        (Value::Null, false),
        (json!(""), false),
        (json!({"reasoningEffort":"high"}), false),
        (json!({"serviceTier":"fast"}), false),
        (json!([{"id":"reasoningEffort","value":"high"}]), false),
        (json!([{}]), false),
    ] {
        d.detail["thread"]["modelSelection"]["options"] = raw.clone();
        let expected = if empty {
            tr("No effort levels", "추론 수준 없음")
        } else {
            tr("Not set", "미설정")
        };
        assert_eq!(status(&d, &json!({})).effort, Some(expected), "{raw}");
        assert_eq!(
            status(&d, &json!({"reasoningEffort":"high"})).effort,
            Some(tr("High", "높음"))
        );
    }
    d.detail["thread"]["modelSelection"]["options"] = json!({});
    for options in [
        json!({"reasoningEffort":null}),
        json!({"reasoningEffort":"unknown"}),
        json!({"serviceTier":"fast"}),
        json!([]),
        Value::Null,
    ] {
        assert_eq!(
            status(&d, &options).effort,
            display::Status::read(&d.config, "codex", "approval-required", &options, false).effort
        );
    }
    assert!(d.sent.is_empty() && d.starred.is_empty());
}

#[test]
fn no_levels_is_not_inferred_from_another_account_slug_or_missing_capabilities() {
    let mut d = fixture();
    let before = (d.config.clone(), d.detail.clone());
    for case in [
        "absent",
        "capabilities",
        "duplicate-model",
        "duplicate-account",
        "foreign",
        "slug",
        "instance",
        "thread",
        "legacy-conflict",
        "missing",
        "unknown-driver",
    ] {
        (d.config, d.detail) = before.clone();
        let provider = &mut d.config["providers"][0];
        let saved = &mut d.detail["thread"]["modelSelection"];
        match case {
            "absent" => {
                provider["models"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("capabilities");
            }
            "capabilities" => {
                provider["models"][0]["capabilities"] = json!({"optionDescriptors":[]})
            }
            "duplicate-model" => provider["models"][1]["slug"] = json!("first"),
            "duplicate-account" => d.config["providers"][1]["instanceId"] = json!("codex"),
            "foreign" => provider["environmentId"] = json!("elsewhere"),
            "slug" => saved["model"] = json!("second"),
            "instance" => saved["instanceId"] = json!("expected"),
            "thread" => d.detail["thread"]["providerInstanceId"] = json!("other"),
            "legacy-conflict" => saved["provider"] = json!("other"),
            "missing" => *saved = Value::Null,
            "unknown-driver" => provider["driver"] = json!("unknown"),
            _ => unreachable!(),
        }
        assert_eq!(
            status(&d, &json!({})).effort,
            display::Status::read(&d.config, "codex", "approval-required", &json!({}), false)
                .effort,
            "{case}"
        );
    }
    assert!(d.sent.is_empty() && d.starred.is_empty());
}

#[test]
fn unavailable_active_model_cannot_borrow_a_visible_rows_no_levels_label() {
    for case in ["hidden", "unavailable", "missing"] {
        let mut d = fixture();
        // The second row remains visible but is not the active model.
        d.config["providers"][0]["models"][1]["capabilities"] = Value::Null;
        match case {
            "hidden" => {
                d.config["settings"]["providerModelPreferences"]["codex"]["hiddenModels"] =
                    json!(["first"])
            }
            "unavailable" => d.config["providers"][0]["models"][0]["isUnavailable"] = json!(true),
            "missing" => {
                d.config["providers"][0]["models"]
                    .as_array_mut()
                    .unwrap()
                    .remove(0);
            }
            _ => unreachable!(),
        }
        d.commands.picker.start();
        d.status = status(&d, &json!({}));
        d.render();
        assert_eq!(d.highlight(), ("second", true));
        assert!(
            d.drawn
                .iter()
                .any(|(s, _)| s == tr("Unavailable", "사용 불가"))
        );
        assert!(
            !d.drawn
                .iter()
                .any(|(s, _)| s == tr("No effort levels", "추론 수준 없음"))
        );
        assert!(d.sent.is_empty() && d.starred.is_empty());
    }
}

#[test]
fn effort_requires_the_same_visible_model_trigger_in_the_request_pass() {
    let mut d = fixture();
    d.commands.picker.close();
    let ctx = Context::default();
    let draw = |d: &mut Driver, request: bool, render: bool, change_visit: bool, enabled: bool| {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, d.screen)),
                ..Default::default()
            },
            |ctx| {
                let active = ("codex", "first");
                d.commands.picker.observe(d.visit());
                if request {
                    d.commands.picker.request_effort(ctx, &d.config, active);
                }
                if change_visit {
                    d.generation += 1;
                    d.commands.picker.observe(d.visit());
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    if render {
                        ui.add_enabled_ui(enabled, |ui| {
                            d.commands.picker.trigger(ui, &d.config, active)
                        });
                    }
                });
            },
        );
    };
    draw(&mut d, false, true, false, true);
    draw(&mut d, true, false, false, true);
    draw(&mut d, false, true, false, true);
    assert!(!d.commands.picker.open());
    draw(&mut d, true, true, true, true);
    assert!(!d.commands.picker.open());
    draw(&mut d, true, true, false, false);
    assert!(!d.commands.picker.open());
    draw(&mut d, true, true, false, true);
    assert!(d.commands.picker.search.as_ref().unwrap().anchor.is_some());
    assert!(d.sent.is_empty() && d.starred.is_empty());
}

#[test]
fn saved_array_is_a_note_only_for_the_confirmed_active_model() {
    use crate::locale::{Language, activate};
    for lang in [Language::English, Language::Korean] {
        activate(lang);
        let mut d = fixture();
        d.detail["thread"]["modelSelection"]["options"] = json!([
            {"id":"fastMode","value":false},
            {"id":"reasoningEffort","value":"high"}
        ]);
        d.shell["threads"][0] = d.detail["thread"].clone();
        let before = (d.config.clone(), d.detail.clone(), d.shell.clone());
        d.status = status(&d, &json!({}));
        let note = tr("Saved: High", "저장값: 높음");
        assert_eq!(d.status.effort, Some(note));
        d.trigger();
        let point = d.drawn.iter().find(|(label, _)| label == note).unwrap().1;
        d.click(point);
        d.query("5.5");
        assert!(d.drawn.iter().any(|(label, _)| label == note));
        d.press(Key::Escape);
        assert!(d.sent.is_empty() && d.starred.is_empty());
        assert_eq!((d.config, d.detail, d.shell), before);
    }
}

#[test]
fn ambiguous_or_stale_options_do_not_receive_a_saved_label() {
    let mut d = fixture();
    let raw = json!([{"id":"reasoningEffort","value":"high"}]);
    let before = (d.config.clone(), d.detail.clone());
    d.detail["thread"]["modelSelection"]["options"] = raw.clone();
    d.shell["threads"][0] = d.detail["thread"].clone();
    assert_eq!(
        status(&d, &json!({})).effort,
        Some(tr("Saved: High", "저장값: 높음"))
    );
    for case in [
        "duplicate",
        "conflict",
        "missing",
        "unknown",
        "driver",
        "account",
        "model",
        "legacy",
        "other-env",
        "other-row",
        "stale",
        "disabled",
        "pending",
        "blocked",
        "policy",
        "changed-mode",
        "duplicate-instance",
        "thread-env",
        "model-env",
        "not-array",
        "unknown-object",
    ] {
        (d.config, d.detail) = before.clone();
        let thread = &mut d.detail["thread"];
        let saved = &mut thread["modelSelection"];
        saved["options"] = raw.clone();
        let provider = &mut d.config["providers"][0];
        match case {
            "duplicate" => saved["options"]
                .as_array_mut()
                .unwrap()
                .push(raw[0].clone()),
            "conflict" => saved["options"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"effort","value":"low"})),
            "missing" => saved["options"][0]["value"] = Value::Null,
            "unknown" => saved["options"][0]["value"] = json!("not-a-level"),
            "driver" => saved["options"][0]["value"] = json!("max"),
            "account" => saved["instanceId"] = json!("other"),
            "model" => saved["model"] = json!("second"),
            "legacy" => saved["provider"] = json!("other"),
            "other-env" => provider["environmentId"] = json!("foreign"),
            "other-row" => provider["models"][1]["slug"] = json!("first"),
            "disabled" => provider["enabled"] = json!(false),
            "changed-mode" => thread["runtimeMode"] = json!("full-access"),
            "duplicate-instance" => d.config["providers"][1]["instanceId"] = json!("codex"),
            "thread-env" => thread["environmentId"] = json!("other"),
            "model-env" => provider["models"][0]["environmentId"] = json!("other"),
            "not-array" => saved["options"] = json!({"reasoningEffort":"high"}),
            "unknown-object" => saved["options"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"other","value":{"key":true}})),
            "policy" => {
                d.config["managedPolicy"] = json!({"organization":"demo","lockedSettings":[],"limits":{"providers":{"allowedDrivers":[]}}})
            }
            _ => {}
        }
        let mut shell = thread.clone();
        if case == "stale" {
            shell["modelSelection"]["options"][0]["value"] = json!("low");
        }
        let out = display::Status::for_current(
            &d.config,
            ("codex", "first"),
            "approval-required",
            &json!({}),
            thread,
            case == "blocked",
            (case != "pending").then_some(&shell),
        );
        assert_eq!(
            out.effort,
            display::Status::read(
                &d.config,
                "codex",
                "approval-required",
                &json!({}),
                case == "blocked"
            )
            .effort,
            "{case}"
        );
        assert_eq!(
            status(&d, &json!({"reasoningEffort":"low"})).effort,
            (case != "duplicate-instance").then(|| tr("Low", "낮음")),
            "{case}"
        );
    }
}
