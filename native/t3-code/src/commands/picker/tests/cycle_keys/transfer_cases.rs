//! Normal widgets and the existing inert command recorder only.
use super::*;

fn install(d: &mut Driver, status: &str, capability: Option<bool>) {
    let active = matches!(status, "preparing" | "starting" | "running" | "waiting");
    let link = capability.map(|_| "pt");
    let mut thread = json!({"id":"thread-a","projectId":"p","providerInstanceId":"codex",
        "activeProviderThreadId": link,"updatedAt":"2026-03-17T19:12:28.000Z",
        "modelSelection":{"instanceId":"codex","model":"first","options":{"reasoningEffort":"medium"}}});
    d.detail = json!({"thread":thread,"providerThreads":[],"providerSessions":[],
        "runs":[{"id":"r","threadId":"thread-a","providerInstanceId":"codex","status":status,
            "providerThreadId":link}]});
    if let Some(support) = capability {
        d.detail["providerThreads"] = json!([{"id":"pt","driver":"codex","providerInstanceId":"codex",
            "providerSessionId":"s","appThreadId":"thread-a"}]);
        d.detail["providerSessions"] = json!([{"id":"s","driver":"codex","providerInstanceId":"codex",
            "status":if active{"running"}else{"stopped"},
            "capabilities":{"sessions":{"supportsProviderSwitchingViaHandoff":support}}}]);
    }
    thread["activeRunId"] = json!(active.then_some("r"));
    thread["latestRunId"] = json!("r");
    thread["status"] = json!(status);
    d.shell["threads"][0] = thread;
}

fn open(d: &mut Driver, pointer: bool) {
    d.commands.picker.close();
    d.render();
    if pointer {
        d.click(d.commands.picker.control);
    } else {
        d.commands.picker.start();
    }
    d.render();
    assert!(d.commands.picker.open());
    assert!(d.sent.is_empty());
}

fn fixture(status: &str, capability: Option<bool>, pointer: bool) -> Driver {
    let mut d = Driver::cycling();
    d.config["providers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"driver":"claudeAgent",
        "instanceId":"claudeAgent","displayName":"Claude","installed":true,"enabled":true,
        "status":"ready","models":[{"slug":"sonnet","name":"Sonnet"}]}));
    install(&mut d, status, capability);
    open(&mut d, pointer);
    d
}

fn ticket(d: &Driver, id: &str) -> Ticket {
    Ticket(
        d.commands.picker.epoch,
        items(&d.config, "p")
            .into_iter()
            .find(|item| item.key.instance == id)
            .unwrap()
            .key,
    )
}

#[test]
fn q58_other_driver_is_visible_but_disabled_and_excluded_from_search_and_cycle() {
    for pointer in [true, false] {
        let mut d = fixture("completed", None, pointer);
        let initial = (d.scope().to_owned(), d.matches().join(","));
        d.browse("Claude");
        assert_eq!((d.scope().to_owned(), d.matches().join(",")), initial);
        open(&mut d, pointer);
        d.query("sonnet");
        assert!(d.matches().is_empty());
        d.press(Key::Enter);
        assert!(d.sent.is_empty());
        open(&mut d, true);
        for tab in ["expected", "other", "favorites", "codex"] {
            d.step(Key::ArrowDown);
            assert_eq!(d.scope(), tab);
        }
    }
}

#[test]
fn account_in_same_driver_is_browsable_but_never_committed() {
    for (status, cap) in [
        ("completed", None),
        ("running", Some(false)),
        ("preparing", None),
    ] {
        let mut d = fixture(status, cap, true);
        let before = (d.config.clone(), d.detail.clone());
        d.browse("[expected] Same provider");
        assert_eq!(d.matches(), ["expected"]);
        d.click(d.expected());
        d.render();
        assert!(d.sent.is_empty());
        open(&mut d, false);
        d.query("expected");
        assert_eq!(d.matches(), ["expected"]);
        d.press(Key::Enter);
        assert!(d.sent.is_empty());
        for id in ["expected", "other", "claudeAgent"] {
            assert!(
                d.commands
                    .picker
                    .checked(d.visit(), &d.config, &d.detail, ticket(&d, id))
                    .is_none()
            );
        }
        assert_eq!((d.config, d.detail), before);
    }
}

#[test]
fn blocked_favorites_do_not_override_the_current_model_or_swallow_same_account_options() {
    let mut d = fixture("completed", None, true);
    d.config["settings"]["favorites"] = json!([{"provider":"claudeAgent","model":"sonnet"}]);
    d.config["providers"][0]["models"]
        .as_array_mut()
        .unwrap()
        .push(json!({"slug":"second","name":"Second"}));
    open(&mut d, true);
    assert_eq!(d.scope(), "codex");
    d.browse(crate::locale::tr("Favorites", "즐겨찾기"));
    assert!(d.matches().is_empty());
    d.browse("[codex] Same provider");
    let detail = d.detail.clone();
    d.press(Key::ArrowDown);
    d.render();
    d.press(Key::Enter);
    assert_eq!(d.sent, [("codex".into(), "second".into())]);
    assert_eq!(d.detail, detail);
}

#[test]
fn bound_session_after_stop_still_allows_exact_cross_driver_selection() {
    for status in ["running", "completed"] {
        let mut d = fixture(status, Some(true), true);
        d.browse("Claude");
        assert_eq!(d.matches(), ["claudeAgent"]);
        let pt = d.commands.picker.points[0].2;
        d.click(pt);
        d.render();
        assert_eq!(d.sent, [("claudeAgent".into(), "sonnet".into())]);
    }
}

#[test]
fn stale_down_up_rejected_on_capability_update_and_old_account_ticket_dies() {
    for new_support in [Some(false), None] {
        let mut d = fixture("running", Some(true), false);
        let held = ticket(&d, "expected");
        let pos = d.expected();
        d.mouse(pos, true);
        install(&mut d, "running", new_support);
        assert!(
            d.commands
                .picker
                .checked(d.visit(), &d.config, &d.detail, held)
                .is_none()
        );
        d.mouse(pos, false);
        d.render();
        assert!(!d.commands.picker.open());
        assert!(d.sent.is_empty());
        open(&mut d, true);
        d.step(Key::ArrowDown);
        install(&mut d, "running", Some(true));
        d.press(Key::Enter);
        assert!(d.sent.is_empty());
    }
}

#[test]
fn no_new_inference_from_held_only_new_draft_or_partial_projection() {
    for mode in ["fresh", "held", "partial", "foreign", "wrong-summary"] {
        let mut d = fixture("queued", None, false);
        match mode {
            "fresh" => d.detail["runs"] = json!([]),
            "held" => d.detail["runs"][0]["queueHeld"] = json!(true),
            "partial" => d.detail["providerThreads"] = Value::Null,
            "foreign" => d.detail["runs"][0]["threadId"] = json!("other"),
            _ => d.shell["threads"][0]["latestRunId"] = json!("older"),
        }
        // Unknown does not grant a permission or replace catalog checks.
        assert!(d.visit().unwrap().transfer.is_none());
        let key = ticket(&d, "expected");
        d.config["providers"][1]["enabled"] = json!(false);
        assert!(
            d.commands
                .picker
                .checked(d.visit(), &d.config, &d.detail, key)
                .is_none()
        );
        assert!(d.sent.is_empty());
    }
}

#[test]
fn continuation_family_from_catalog_only_if_supplied() {
    let mut d = fixture("completed", None, true);
    d.config["providers"][0]["continuation"] = json!({"groupKey":"red"});
    d.config["providers"][1]["continuation"] = json!({"groupKey":"red"});
    d.config["providers"][2]["continuation"] = json!({"groupKey":"blue"});
    open(&mut d, true);
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "expected");
    d.step(Key::ArrowDown);
    assert_eq!(d.scope(), "favorites");
    d.query("other");
    assert!(d.matches().is_empty());
    assert!(d.sent.is_empty());
}

#[test]
fn real_empty_thread_keeps_both_entry_points_and_no_new_permissions() {
    for pointer in [true, false] {
        let mut d = fixture("completed", None, pointer);
        d.detail["runs"] = json!([]);
        d.shell["threads"][0]["latestRunId"] = Value::Null;
        d.shell["threads"][0]["status"] = json!("idle");
        open(&mut d, pointer);
        d.browse("Claude");
        assert_eq!(d.matches(), ["claudeAgent"]);
        let point = d.commands.picker.points[0].2;
        d.click(point);
        d.render();
        assert_eq!(d.sent, [("claudeAgent".into(), "sonnet".into())]);
    }
}
