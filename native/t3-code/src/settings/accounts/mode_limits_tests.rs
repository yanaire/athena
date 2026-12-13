use super::*;

fn owner() -> ModeOwner {
    ModeOwner {
        environment: "local".into(),
        generation: 7,
        project: "p".into(),
        root: "/workspace".into(),
        thread: "thread".into(),
        cwd: "/checkout".into(),
        instance: "work".into(),
        clock: (3, 4),
    }
}

fn pending() -> Accounts {
    Accounts {
        modes: Some(ModeRead {
            owner: owner(),
            serial: 16,
            reply: None,
        }),
        ..Default::default()
    }
}

#[test]
fn current_reply_is_required_once_and_known_denials_still_apply() {
    let mut state = pending();
    let empty = json!({"limits":[]});
    assert!(!state.limits_ready(Some(&owner())));
    state.receive_limits(15, Some(&owner()), empty.clone());
    assert!(!state.limits_ready(Some(&owner())));
    let blocked = json!({"limits":[{"mode":"auto","reason":"managed-settings"},
        {"mode":"full-access","reason":"project-settings"}]});
    state.receive_limits(16, Some(&owner()), blocked);
    state.receive_limits(16, Some(&owner()), empty.clone());
    assert!(state.limits_ready(Some(&owner())));
    for mode in ["auto", "full-access"] {
        assert!(state.blocked(mode).is_some());
    }
    assert!(state.blocked("approval-required").is_none());
    state.reset_thread();
    state.receive_limits(16, Some(&owner()), empty.clone());
    assert!(!state.limits_ready(Some(&owner())));
    let mut fresh = pending();
    fresh.receive_limits(16, Some(&owner()), empty);
    assert!(fresh.limits_ready(Some(&owner())));
    assert!(fresh.blocked("full-access").is_none());
}

#[test]
fn every_owner_component_must_match_at_arrival_and_at_use() {
    let mut ready = pending();
    ready.receive_limits(16, Some(&owner()), json!({"limits":[]}));
    for different in [
        None,
        Some(ModeOwner {
            environment: "other".into(),
            ..owner()
        }),
        Some(ModeOwner {
            generation: 9,
            ..owner()
        }),
        Some(ModeOwner {
            project: "other".into(),
            ..owner()
        }),
        Some(ModeOwner {
            root: "/other".into(),
            ..owner()
        }),
        Some(ModeOwner {
            thread: "other".into(),
            ..owner()
        }),
        Some(ModeOwner {
            cwd: "/other".into(),
            ..owner()
        }),
        Some(ModeOwner {
            instance: "other".into(),
            ..owner()
        }),
        Some(ModeOwner {
            clock: (4, 4),
            ..owner()
        }),
        Some(ModeOwner {
            clock: (3, 5),
            ..owner()
        }),
    ] {
        let mut stale = pending();
        assert!(!ready.limits_ready(different.as_ref()));
        stale.receive_limits(16, different.as_ref(), json!({"limits":[]}));
        assert!(!stale.limits_ready(Some(&owner())));
    }
}

#[test]
fn invalid_or_partial_limits_never_mean_unrestricted() {
    for invalid in [
        Value::Null,
        json!({}),
        json!({"limits":null}),
        json!({"limits":{}}),
        json!({"limits":[],"error":"failed"}),
        json!({"limits":[{}]}),
        json!({"limits":[{"mode":"auto"}]}),
        json!({"limits":[{"mode":"full-access","reason":false}]}),
        json!({"limits":[{"mode":"auto","reason":"future-rule"}]}),
        json!({"limits":[{"mode":"unknown","reason":"user-settings"}]}),
        json!({"limits":[{"mode":"auto","reason":"user-settings"},{"mode":"auto","reason":"managed-settings"}]}),
    ] {
        let mut state = pending();
        state.receive_limits(16, Some(&owner()), invalid);
        state.receive_limits(16, Some(&owner()), json!({"limits":[]}));
        assert!(!state.limits_ready(Some(&owner())));
    }
}

#[test]
fn provider_matching_is_exact_not_a_label_or_an_ambiguous_instance() {
    let row = json!({"instanceId":"work","driver":"claudeAgent","enabled":true});
    let mut config = json!({"providers":[row],"settings":{"providerInstances":{"work":{"driver":"claudeAgent"}}}});
    assert_eq!(mode_driver(&config, "work"), Some("claudeAgent"));
    assert_eq!(mode_driver(&config, "other"), None);
    config["providers"] = json!([row, row]);
    assert_eq!(mode_driver(&config, "work"), None);
    config["providers"] = json!([row]);
    config["settings"]["providerInstances"]["work"]["driver"] = json!("codex");
    assert_eq!(mode_driver(&config, "work"), None);
    config["providers"][0]["driver"] = json!("codex");
    assert_eq!(mode_driver(&config, "work"), Some("codex"));
    config["settings"]["providerInstances"] = json!({});
    assert_eq!(mode_driver(&config, "work"), Some("codex"));
    let mut builtin = json!({"providers":[{"instanceId":"claudeAgent","driver":"claudeAgent","enabled":true}],"settings":{}});
    assert_eq!(mode_driver(&builtin, "claudeAgent"), Some("claudeAgent"));
    builtin["settings"]["providerInstances"] = json!(false);
    assert_eq!(mode_driver(&builtin, "claudeAgent"), None);
}
