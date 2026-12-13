use super::*;
use egui::{Vec2, pos2};

impl Driver {
    fn docked() -> Self {
        let mut d = Self::new(true);
        d.screen = vec2(1024., 656.);
        d.docked = true;
        d.config["providers"] = json!([{
            "displayName":"Codex","enabled":true,"installed":true,"status":"ready","instanceId":"codex","driver":"codex",
            "supportedRuntimeModes":["approval-required","full-access"],
            "models":[{"slug":"first","name":"GPT-6 Astra"},{"slug":"second","name":"GPT-5.5"}]
        }]);
        d.status =
            display::Status::read(&d.config, "codex", "approval-required", &json!({}), false);
        d.trigger();
        d
    }

    fn label(&self, text: &str) -> Pos2 {
        self.drawn
            .iter()
            .find(|(label, _)| label == text)
            .unwrap_or_else(|| panic!("missing {text:?}: {:?}", self.drawn))
            .1
    }
}

#[test]
fn desktop_end_anchor_and_rows_match_the_reference_at_1024() {
    let mut d = Driver::docked();
    let search = d.commands.picker.search.as_ref().unwrap();
    let anchor = search.anchor.unwrap();
    let expected = Rect::from_min_size(pos2(337., 200.), vec2(554., 393.));
    assert_eq!(
        anchor,
        Rect::from_min_size(pos2(802., 597.), vec2(89., 28.))
    );
    assert_eq!(
        display::bounds(Rect::from_min_size(Pos2::ZERO, d.screen), Some(anchor)),
        expected
    );
    assert_eq!(d.tab_pos(tr("Favorites", "즐겨찾기")), pos2(360., 223.));
    assert_eq!(d.tab_pos("Codex"), pos2(360., 268.));
    let first = d.commands.picker.points[0].2;
    assert_eq!(first, pos2(540.5, 270.));
    assert_eq!(d.commands.picker.points[1].2, first + vec2(0., 34.));
    assert!((d.label("GPT-6 Astra").y - 270.).abs() < 1.);
    let header = d.label(tr("Effort", "추론 수준"));
    let current = d.label(tr("Not set", "미설정"));
    let access = d.label(tr("Supervised", "감독"));
    assert!(header.x > 698. && header.y < 244.);
    assert!(current.x > 698. && (current.y - first.y).abs() < 1.);
    assert!(access.x > 698. && access.y > 547. && expected.contains(access));
    let before = d.config.clone();
    for point in [current, access] {
        d.click(point);
        d.render();
        assert!(d.commands.picker.open() && d.sent.is_empty());
    }
    let search = d.label(tr("Search models...", "모델 검색..."));
    assert!((search.y - 222.).abs() < 1.5);
    d.click(search);
    d.query("5.5");
    assert_eq!(d.matches(), ["codex"]);
    assert_eq!(d.commands.picker.points[0].2, pos2(518., 270.));
    assert_eq!(d.label(tr("Not set", "미설정")), current);
    assert_eq!(d.label(tr("Supervised", "감독")), access);
    d.press(Key::Escape);
    assert_eq!(d.config, before);
    assert!(d.sent.is_empty());
}

#[test]
fn small_viewports_shift_inside_edges_without_losing_the_active_row() {
    let mut d = Driver::docked();
    for size in [
        vec2(768., 460.),
        vec2(640., 260.),
        vec2(390., 284.),
        vec2(314., 184.),
        vec2(1024., 656.),
    ] {
        d.screen = size;
        d.render();
        let view = Rect::from_min_size(Pos2::ZERO, size);
        let anchor = d.commands.picker.search.as_ref().unwrap().anchor;
        let panel = display::bounds(view, anchor);
        assert!(view.shrink(8.).contains_rect(panel));
        assert!(panel.contains(d.commands.picker.points[0].2));
        assert!(panel.contains(d.label(tr("Supervised", "감독"))));
        assert_eq!(d.highlight(), ("first", true));
        assert!(d.sent.is_empty());
    }
    let second = d.commands.picker.points[1].2;
    d.mouse(second, true);
    d.screen = Vec2::new(768., 460.);
    d.render();
    d.mouse(second, false);
    assert!(d.sent.is_empty());
}

#[test]
fn selected_account_focus_round_trip_and_text_alternatives() {
    let mut d = Driver::docked();
    let field = d.ctx.memory(|m| m.focused()).unwrap();
    d.reported.clear();
    d.press(Key::ArrowLeft);
    assert_ne!(d.ctx.memory(|m| m.focused()), Some(field));
    assert!(
        d.reported
            .iter()
            .any(|info| info.label.as_deref() == Some("Codex") && info.selected == Some(true)),
        "{:?}",
        d.reported
    );
    d.press(Key::ArrowRight);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.query("5");
    d.press(Key::ArrowLeft);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(field));
    d.press(Key::Escape);
    assert!(d.sent.is_empty());
    d.trigger();
    let active = d.commands.picker.points[0].2;
    d.click(active);
    assert!(
        d.reported.iter().any(|info| info.label.as_deref()
            == Some("Codex   /   GPT-6 Astra · first")
            && info.selected == Some(true)),
        "{:?}",
        d.reported
    );
    assert_eq!(d.sent, [("codex".into(), "first".into())]);
}

#[test]
fn current_effort_and_access_are_labels_not_permissions_or_option_lists() {
    use crate::locale::{Language, activate};
    for lang in [Language::Korean, Language::English] {
        activate(lang);
        let mut d = Driver::docked();
        let before = d.config.clone();
        let high = json!({"reasoningEffort":"high","secret":"hidden"});
        d.status = display::Status::read(&d.config, "codex", "full-access", &high, false);
        d.render();
        d.label(tr("High", "높음"));
        d.label(tr("Full access", "전체 액세스"));
        d.press(Key::ArrowDown);
        assert_eq!(d.highlight(), ("second", true));
        d.label(tr("High", "높음"));
        assert!(!d.drawn.iter().any(|(s, _)| s.contains("hidden")));
        assert_eq!(d.config, before);
        assert!(d.sent.is_empty());
        for (provider, mode, blocked) in [
            ("codex", "full-access", true),
            ("codex", "auto", false),
            ("missing", "full-access", false),
        ] {
            let status = display::Status::read(
                &d.config,
                provider,
                mode,
                &json!({"reasoningEffort":"secret-value"}),
                blocked,
            );
            assert!(status.mode.is_none() && status.effort.is_none());
        }
        d.config["managedPolicy"] = json!({"organization":"Lab","lockedSettings":[],"limits":{"maxRuntimeMode":"approval-required"}});
        assert!(
            display::Status::read(&d.config, "codex", "full-access", &high, false)
                .mode
                .is_none()
        );
    }
}

#[test]
fn status_does_not_label_an_unavailable_current_model() {
    let mut d = Driver::docked();
    d.browse(tr("All", "전체"));
    d.config["settings"]["providerModelPreferences"] = json!({"codex":{"hiddenModels":["first"]}});
    d.commands.picker.start();
    d.render();
    assert!(d.commands.picker.open());
    assert!(!d.drawn.iter().any(|(s, _)| s == tr("Supervised", "감독")));
    assert_eq!(d.matches(), ["codex"]);
    assert!(d.sent.is_empty());
}

#[test]
fn moving_tabs_or_trigger_during_press_is_not_an_activation() {
    let mut d = Driver::docked();
    let p = d.tab_pos(tr("Favorites", "즐겨찾기"));
    d.mouse(p, true);
    d.screen = vec2(820., 518.);
    d.render();
    d.mouse(p, false);
    d.render();
    assert_eq!(d.matches(), ["codex", "codex"]);
    assert!(d.sent.is_empty());
    d.press(Key::Escape);
    d.render();
    let p = d.commands.picker.control;
    d.mouse(p, true);
    d.screen = vec2(1024., 656.);
    d.render();
    d.mouse(p, false);
    d.render();
    assert!(!d.commands.picker.open());
    assert!(d.sent.is_empty());
}

#[test]
fn only_the_current_drivers_recognized_effort_keys_are_reported() {
    let d = Driver::docked();
    let mut cfg = d.config;
    for (driver, effort, accepted) in [
        ("codex", "high", true),
        ("codex", "max", false),
        ("pi", "minimal", true),
        ("pi", "off", true),
        ("pi", "max", false),
        ("claudeAgent", "max", true),
        ("claudeAgent", "minimal", false),
        ("fx", "xhigh", true),
        ("unknown", "low", false),
    ] {
        cfg["providers"][0]["driver"] = json!(driver);
        let opts = json!({"reasoningEffort":effort});
        assert_eq!(
            display::Status::read(&cfg, "codex", "approval-required", &opts, false)
                .effort
                .is_some(),
            accepted,
            "{driver}: {effort}"
        );
    }
    cfg["providers"][0]["driver"] = json!("codex");
    let duplicate = cfg["providers"][0].clone();
    cfg["providers"].as_array_mut().unwrap().push(duplicate);
    let value = display::Status::read(
        &cfg,
        "codex",
        "approval-required",
        &json!({"reasoningEffort":"high"}),
        false,
    );
    assert!(value.mode.is_none() && value.effort.is_none());
}

#[test]
fn keyboard_can_reveal_and_filter_a_long_provider_rail_without_selecting_a_model() {
    let mut d = Driver::docked();
    for i in 0..14 {
        let mut next = d.config["providers"][0].clone();
        let id = format!("acct{i}");
        next["instanceId"] = json!(id);
        next["displayName"] = json!(format!("Account {i}"));
        d.config["settings"]["providerInstances"][&id] = json!({"driver":"codex"});
        d.config["providers"].as_array_mut().unwrap().push(next);
    }
    d.trigger();
    d.press(Key::ArrowLeft);
    for i in 0..14 {
        d.press(Key::Tab);
        d.render();
        let label = format!("Account {i}");
        let response = d
            .ctx
            .read_response(d.ctx.memory(|m| m.focused()).unwrap())
            .unwrap();
        assert!(
            response.interact_rect.contains(response.rect.center()),
            "not visible: {i} {:?}",
            response.rect
        );
        assert_eq!(response.rect.center(), d.tab_pos(&label), "{i}");
        d.label(&label);
        assert!(d.sent.is_empty());
    }
    d.press(Key::Enter);
    d.render();
    assert_eq!(d.matches(), ["acct13", "acct13"]);
    assert!(d.sent.is_empty());
    d.press(Key::Escape);
    assert!(!d.commands.picker.open());
}

#[test]
fn a_click_off_the_card_dismisses_it_without_reopening_or_dispatching() {
    let mut d = Driver::docked();
    d.click(d.commands.picker.control);
    d.render();
    assert!(!d.commands.picker.open());
    assert!(d.sent.is_empty());
}

#[test]
fn provider_icons_are_driver_marks_not_accounts_or_selection_commands() {
    use crate::locale::{Language, activate};
    for lang in [Language::Korean, Language::English] {
        activate(lang);
        let mut d = Driver::docked();
        let first = tr("Cloud", "클라우드");
        let second = tr("Cloud lab", "클라우드 연구실");
        d.config["providers"][0]["displayName"] = json!(first);
        d.config["providers"].as_array_mut().unwrap().push(json!({
            "instanceId":"claudeAgent", "driver":"claudeAgent", "displayName":second,
            "enabled":true,"installed":true,"status":"ready",
            "models":[{"name":"Claude sample","slug":"sample"}]
        }));
        let mark = |d: &Driver, icon: ProviderMark, size: u8, at: Pos2| {
            let id = icon
                .cached(&d.ctx, size)
                .expect("missing icon texture")
                .id();
            assert!(
                d.icons.iter().any(|(v, p)| *v == id && p.distance(at) < 1.),
                "expected {icon:?} at {at:?}: {:?}",
                d.icons
            );
            assert!(
                !d.drawn
                    .iter()
                    .any(|(v, _)| matches!(v.as_str(), "Co" | "Cl"))
            );
        };
        let config = d.config.clone();
        d.render();
        mark(&d, ProviderMark::Codex, 20, d.tab_pos(first));
        mark(&d, ProviderMark::Claude, 20, d.tab_pos(second));
        mark(&d, ProviderMark::Codex, 16, pos2(411., 270.));
        mark(&d, ProviderMark::Codex, 16, pos2(819., 611.));
        d.browse(second);
        d.render();
        mark(&d, ProviderMark::Claude, 16, pos2(411., 270.));
        mark(&d, ProviderMark::Codex, 16, pos2(819., 611.));
        d.reported.clear();
        d.press(Key::ArrowLeft);
        assert!(
            d.reported
                .iter()
                .any(|info| info.label.as_deref() == Some(second) && info.selected == Some(true))
        );
        d.press(Key::ArrowRight);
        d.press(Key::Escape);
        assert!(d.sent.is_empty());
        assert_eq!(d.config, config);
    }
}

#[test]
fn mark_disambiguation_keeps_duplicate_account_names_and_fails_closed() {
    let mut d = Driver::new(true);
    for account in ["expected", "other"] {
        let title = format!("[{account}] Same provider");
        let at = d.tab_pos(&title);
        let id = ProviderMark::Codex.cached(&d.ctx, 20).unwrap().id();
        assert!(d.icons.iter().any(|(v, p)| *v == id && p.distance(at) < 1.));
        d.browse(&title);
        assert_eq!(d.matches(), [account]);
        d.reported.clear();
        d.press(Key::ArrowLeft);
        assert!(
            d.reported
                .iter()
                .any(|info| info.label.as_deref() == Some(&title) && info.selected == Some(true))
        );
        d.press(Key::ArrowRight);
    }
    assert!(d.sent.is_empty());
    let config = json!({"environment":{"environmentId":"local"}});
    for row in [
        json!({"displayName":"Codex","instanceId":"codex"}),
        json!({"displayName":"Claude","driver":"custom"}),
        json!({"driver":" codex"}),
        json!({"driver":"claudeAgent","environmentId":"other"}),
        json!({"driver":"codex","environmentId":null}),
    ] {
        assert_eq!(display::driver_mark(&config, &row), None);
    }
}

#[test]
fn an_unlabelled_active_instance_needs_a_live_exact_catalogue_row() {
    let mut d = Driver::docked();
    d.press(Key::Escape);
    let marked = |d: &Driver| {
        ProviderMark::Codex
            .cached(&d.ctx, 16)
            .is_some_and(|icon| d.icons.iter().any(|(id, _)| *id == icon.id()))
    };
    d.config["providers"][0]["displayName"] = Value::Null;
    d.render();
    assert!(marked(&d));
    let original = d.config.clone();
    for (field, value) in [
        ("enabled", json!(false)),
        ("status", json!("offline")),
        ("driver", Value::Null),
        ("environmentId", json!("different")),
    ] {
        d.config = original.clone();
        d.config["providers"][0][field] = value;
        d.render();
        assert!(!marked(&d), "{field}");
    }
    d.config = original.clone();
    d.config["providers"]
        .as_array_mut()
        .unwrap()
        .push(original["providers"][0].clone());
    d.render();
    assert!(!marked(&d) && d.sent.is_empty());
}
