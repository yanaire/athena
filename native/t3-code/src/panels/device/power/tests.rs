use super::*;

fn example() -> PanelState {
    PanelState {
        thread: "t".into(),
        data: json!({"revision":7,"hosts":[{"id":"local","kind":"local"}],
            "easHosts":[{"id":"remote","kind":"eas"}],"simlockHosts":[],
            "hostStatuses":{"remote":{"status":"ready"}},
            "devices":[{"hostId":"remote","id":"x","platform":"ios","physical":false,"booted":false},
                       {"hostId":"local","id":"a","platform":"android","physical":false,"booted":true}],
            "sessions":[]}),
        ..Default::default()
    }
}

#[test]
fn first_device_repaint_preserves_the_warning_not_old_controls() {
    let mut page = example();
    page.controls = true;
    page.chooser = true;
    page.detail = json!({"unchanged":true});
    page.confirm = Some(Request::new(Power::Start, &page.data["devices"][0]));
    page.sync_tab(&[]);
    assert!(page.chooser && !page.controls && page.target.is_empty());
    assert_eq!(page.detail, json!({"unchanged":true}));
    assert!(page.confirm.as_ref().unwrap().current(&page).is_some());
    let session = json!({"threadId":"t","hostId":"local","deviceId":"a","platform":"android"});
    page.sync_tab(&[session]);
    assert!(page.confirm.is_none() && page.detail.is_null() && page.chooser);
    assert_eq!(page.target, "local#a");
}

#[test]
fn accepted_replacements_and_visit_gaps_drop_warning_and_press() {
    let mut page = example();
    let armed = |page: &mut PanelState| {
        page.confirm = Some(Request::new(Power::Start, &page.data["devices"][0]));
        page.gesture.pressed = Some(Id::new(1));
    };
    let first = page.data.clone();
    armed(&mut page);
    page.update(json!({"revision":6}));
    assert!(page.confirm.is_some());
    page.update(json!({"revision":7}));
    page.update(first);
    assert!(page.confirm.is_none() && page.gesture.pressed.is_none());
    let owner = Some(Id::new("t"));
    for (changed, pass) in [(None, 4), (Some(Id::new("other")), 4), (owner, 5)] {
        page.observe_power(owner, 3);
        armed(&mut page);
        page.observe_power(changed, pass);
        assert!(page.confirm.is_none() && page.gesture.pressed.is_none());
    }
}

#[test]
fn target_requires_unique_current_host_device_and_matching_session() {
    let mut page = example();
    let start = Request::new(Power::Start, &page.data["devices"][0]);
    assert!(start.current(&page).is_some());
    page.data["hosts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"remote","kind":"eas"}));
    assert!(start.current(&page).is_none());
    page.data["hosts"].as_array_mut().unwrap().pop();
    page.data["devices"][0]["booted"] = json!(true);
    assert!(start.current(&page).is_none());
    page.target = "local#a".into();
    let off = Request::new(Power::PowerOff, &page.data["devices"][1]);
    assert!(off.current(&page).is_none());
    let session = json!({"threadId":"t","hostId":"local","deviceId":"a","platform":"android","openedAt":"synthetic"});
    page.data["sessions"] = json!([session]);
    assert_eq!(off.current(&page).unwrap().1, &session);
    page.data["sessions"] = json!([session, session]);
    assert!(off.current(&page).is_none());
    page.data["sessions"] = json!([session]);
    page.data["devices"][1]["physical"] = json!(true);
    assert!(off.current(&page).is_none());
}
