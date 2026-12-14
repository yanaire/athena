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

fn custom() -> Driver {
    let mut d = fixture();
    d.config["providers"][0]["auth"] = json!({"status":"authenticated"});
    d.config["providers"][0]["models"][0]["isCustom"] = json!(true);
    d.config["settings"]["providerInstances"]["codex"] = json!({"driver":"codex","config":{
        "customModels":[{"slug":"first","name":"GPT-6 Astra","capabilities":{"optionDescriptors":[
            {"id":"serviceTier","type":"select","label":"Speed","options":[{"id":"default","label":"Standard"}]},
            {"id":"reasoningEffort","type":"select","currentValue":"medium","label":"Ignored override","options":[
                {"id":"high","label":"Never print these"},
                {"id":"medium","label":"Arbitrary label","isDefault":true},
                {"id":"xhigh","label":"Provider string"},
                {"id":"low","label":"More text"}
            ]}
        ]}}]
    }});
    d.detail["thread"]["runtimeMode"] = json!("approval-required");
    d.detail["thread"]["updatedAt"] = json!("2026-03-17T19:12:18Z");
    d.shell["threads"][0] = d.detail["thread"].clone();
    d
}

#[test]
fn custom_choices_are_notes_not_supported_effort_or_a_new_default() {
    use crate::locale::{Language, activate};
    for lang in [Language::English, Language::Korean] {
        activate(lang);
        let mut d = custom();
        let before = (d.config.clone(), d.detail.clone(), d.shell.clone());
        d.status = status(&d, &json!({}));
        d.trigger();
        let mut previous = 0.;
        for label in [
            tr("Support unverified", "지원 여부 미확인"),
            tr("Configured levels", "직접 설정한 수준"),
            tr("High", "높음"),
            tr("Medium", "보통"),
            tr("Extra high", "더 높음"),
            tr("Low", "낮음"),
        ] {
            let point = d.drawn.iter().find(|(text, _)| text == label).unwrap().1;
            assert!(point.y > previous, "{label}");
            previous = point.y;
            d.click(point);
        }
        assert!(!d.drawn.iter().any(|(s, _)| matches!(
            s.as_str(),
            "Ignored override"
                | "Never print these"
                | "Arbitrary label"
                | "Provider string"
                | "More text"
        )));
        d.query("5.5");
        assert!(
            d.drawn
                .iter()
                .any(|(s, _)| s == tr("Configured levels", "직접 설정한 수준"))
        );
        d.press(Key::Escape);
        assert!(d.sent.is_empty() && d.starred.is_empty());
        assert_eq!((d.config, d.detail, d.shell), before);
    }
}

#[test]
fn stale_or_ambiguous_custom_levels_are_not_listed() {
    let mut d = custom();
    let config = d.config.clone();
    let shell = d.shell.clone();
    let detail = d.detail.clone();
    for case in [
        "unknown auth",
        "other instance",
        "wrong driver",
        "project override",
        "managed",
        "archived",
        "guest",
        "old",
        "different mode",
        "wrong environment",
        "catalog mismatch",
        "catalog duplicate",
        "string alias",
        "id alias",
        "second descriptor",
        "other trait",
        "no options",
        "unknown level",
        "missing label",
        "two defaults",
        "stale default",
        "duplicate value",
        "stored",
        "edited",
        "blocked",
        "no shell",
    ] {
        d.config = config.clone();
        d.detail = detail.clone();
        d.shell = shell.clone();
        let config = &mut d.config;
        let models =
            &mut config["settings"]["providerInstances"]["codex"]["config"]["customModels"];
        let definition = models[0].clone();
        let descriptors = &mut models[0]["capabilities"]["optionDescriptors"];
        let effort = &mut descriptors[1];
        match case {
            "unknown auth" => config["providers"][0]["auth"]["status"] = json!("unknown"),
            "other instance" => models[0]["instanceId"] = json!("expected"),
            "wrong driver" => {
                config["settings"]["providerInstances"]["codex"]["driver"] = json!("pi")
            }
            "project override" => {
                config["settings"]["projectSettingsOverrides"]["p"]["providerInstances"]["codex"] =
                    json!({})
            }
            "managed" => {
                config["managedPolicy"] = json!({"organization":"Example","lockedSettings":[]})
            }
            "archived" => d.shell["threads"][0]["archivedAt"] = json!("now"),
            "guest" => d.detail["thread"]["guestShare"] = json!({}),
            "old" => d.shell["threads"][0]["updatedAt"] = json!("older"),
            "different mode" => d.detail["thread"]["runtimeMode"] = json!("auto"),
            "wrong environment" => models[0]["environmentId"] = json!("other"),
            "catalog mismatch" => models[0]["name"] = json!("Different"),
            "catalog duplicate" => config["providers"][0]["models"]
                .as_array_mut()
                .unwrap()
                .push(definition),
            "string alias" => models.as_array_mut().unwrap().push(json!(" first ")),
            "id alias" => models.as_array_mut().unwrap().push(json!({"id":"first"})),
            "second descriptor" => descriptors[0]["id"] = json!("reasoningEffort"),
            "other trait" => descriptors[0]["id"] = json!("thought_level"),
            "no options" => effort["options"] = json!([]),
            "unknown level" => effort["options"][0]["id"] = json!("maximum"),
            "missing label" => effort["options"][0]["label"] = Value::Null,
            "two defaults" => effort["options"][2]["isDefault"] = json!(true),
            "stale default" => effort["currentValue"] = json!("high"),
            "duplicate value" => effort["options"][0]["id"] = json!("low"),
            "stored" => {
                d.detail["thread"]["modelSelection"]["options"] = json!({"reasoningEffort":"low"})
            }
            _ => {}
        }
        let options = if case == "edited" {
            json!({"reasoningEffort":"high"})
        } else {
            json!({})
        };
        d.status = display::Status::for_current(
            &d.config,
            ("codex", "first"),
            "approval-required",
            &options,
            &d.detail["thread"],
            case == "blocked",
            (case != "no shell").then_some(&d.shell["threads"][0]),
        );
        assert!(!d.status.shows_custom_levels(), "{case}");
        assert!(d.sent.is_empty() && d.starred.is_empty());
    }
}
