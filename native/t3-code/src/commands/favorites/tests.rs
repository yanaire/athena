use super::*;

fn profile() -> Value {
    json!({
        "environment":{"environmentId":"workstation"},
        "settings":{"favorites":[
            {"provider":"first","model":"alias"},
            {"provider":"second","model":"same"}
        ]},
        "providers":[
            {"instanceId":"first","displayName":"Identical","models":[{"slug":"same","aliases":["alias"]}]},
            {"instanceId":"second","displayName":"Identical","models":[{"slug":"same"}]}
        ]
    })
}

fn gesture(favorite: bool) -> picker::FavoriteIntent {
    picker::FavoriteIntent {
        provider: "first".into(),
        model: "same".into(),
        favorite,
    }
}

fn visit() -> PaletteVisit {
    PaletteVisit {
        environment: "workstation".into(),
        project: "a".into(),
        thread: "t".into(),
        generation: 12,
        clock: (8, 5),
        archived: false,
    }
}

#[test]
fn one_desktop_star_writes_one_explicit_instance_slug_and_never_replaces_the_list() {
    let mut cfg = profile();
    let on = gesture(true);
    let off = gesture(false);
    assert!(!has(&cfg["settings"], &on));
    assert_eq!(
        change(&cfg, &on),
        Some(
            json!({"patch":{"setModelFavorites":[{"provider":"first","model":"same","favorite":true}]}})
        )
    );
    assert_eq!(change(&cfg, &off), None);
    assert_eq!(cfg, profile());
    for _ in 0..2 {
        cfg["settings"]["favorites"]
            .as_array_mut()
            .unwrap()
            .push(json!({"provider":"first","model":"same"}));
    }
    assert_eq!(
        change(&cfg, &off),
        Some(
            json!({"patch":{"setModelFavorites":[{"provider":"first","model":"same","favorite":false}]}})
        )
    );
    assert_eq!(change(&cfg, &on), None);
    cfg["settings"] = json!({});
    assert!(change(&cfg, &on).is_some());
}

#[test]
fn managed_or_invalid_legacy_rows_are_not_rewritten() {
    let mut cfg = profile();
    let on = gesture(true);
    for field in ["favorites", "favorites.0"] {
        cfg["managedPolicy"] = json!({"organization":"owner","lockedSettings":[field]});
        assert!(change(&cfg, &on).is_none());
    }
    cfg["managedPolicy"]["lockedSettings"] = json!(["theme"]);
    assert!(change(&cfg, &on).is_some());
    for value in [
        json!({}),
        json!([null]),
        json!([{"provider":"bad id","model":"a"}]),
        json!([{"provider":"first","model":""}]),
        json!([{"provider":"first","model":" a"}]),
        json!([{"provider":"first","model":"a\u{feff}"}]),
        json!([{"provider":"first","model":"a","scope":"other"}]),
    ] {
        cfg["settings"]["favorites"] = value;
        assert!(change(&cfg, &on).is_none());
    }
    cfg["settings"]["favorites"] = Value::Null;
    cfg["environment"]["environmentId"] = json!("");
    assert!(change(&cfg, &on).is_none());
}

#[test]
fn only_a_matching_receipt_can_report_a_failed_change_on_this_visit() {
    let mut pending = Change {
        visit: visit(),
        serial: 45,
        intent: gesture(true),
    };
    let owner = visit();
    let mut reply = Reply {
        job: Job::ModelFavorite,
        serial: 45,
        generation: 12,
        result: Err("not for display".into()),
    };
    assert!(pending.failed(&reply, &owner, 44));
    for different in [0, 1, 2, 3, 4, 5, 6] {
        let mut elsewhere = visit();
        match different {
            0 => elsewhere.environment.push('x'),
            1 => elsewhere.project.push('x'),
            2 => elsewhere.thread.push('x'),
            3 => elsewhere.generation += 2,
            4 => elsewhere.clock.0 += 1,
            5 => elsewhere.clock.1 += 2,
            _ => elsewhere.archived = true,
        }
        assert!(!pending.failed(&reply, &elsewhere, 0));
    }
    assert!(!pending.failed(&reply, &owner, 45));
    reply.serial -= 1;
    assert!(!pending.failed(&reply, &owner, 0));
    reply.serial += 1;
    reply.generation -= 1;
    assert!(!pending.failed(&reply, &owner, 0));
    reply.generation += 1;
    reply.result = Ok(profile()["settings"].clone());
    assert!(pending.failed(&reply, &owner, 0));
    let on = json!({"favorites":[{"provider":"first","model":"same"}]});
    reply.result = Ok(on);
    assert!(!pending.failed(&reply, &owner, 0));
    pending.intent.favorite = false;
    assert!(pending.failed(&reply, &owner, 0));
    reply.result = Ok(profile()["settings"].clone());
    assert!(!pending.failed(&reply, &owner, 0));
    for bad in [Value::Null, json!({}), json!({"favorites":[{}]})] {
        reply.result = Ok(bad);
        assert!(pending.failed(&reply, &owner, 0));
    }
}
