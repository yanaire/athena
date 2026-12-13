use super::*;

fn context() -> (Value, Value, Value) {
    let selection = json!({"instanceId":"work","model":"offline"});
    let row = json!({"id":"a","projectId":"p","worktreePath":null,"deletedAt":null,
        "modelSelection":selection,"providerInstanceId":"work"});
    let shell =
        json!({"projects":[{"id":"p","workspaceRoot":"/demo","archivedAt":null}],"threads":[row]});
    let config = json!({"environment":{"environmentId":"local"},
        "settings":{"providerInstances":{"work":{"driver":"codex"}}},
        "providers":[{"instanceId":"work","driver":"codex","auth":{"status":"authenticated"},
                       "installed":true,"enabled":true,"status":"ready"}]});
    (shell, json!({"thread":row}), config)
}

fn current(shell: &Value, detail: &Value, config: &Value) -> Option<Owner> {
    Owner::current(
        &ThreadTarget {
            env: "local",
            project: "p",
            thread: "a",
            generation: 1,
            shell,
            detail,
            row: &shell["threads"][0],
        },
        &Settings::default(),
        config,
        (2, 5),
    )
}

fn owner() -> Owner {
    let (shell, detail, config) = context();
    current(&shell, &detail, &config).unwrap()
}

fn rows_for_a() -> [Value; 2] {
    [1, 2].map(|i| {
        json!({"threadId":"a","terminalId":format!("tty-{i}"),
        "generation":format!("visit-{i}"),"status":"running","cwd":"/demo",
        "worktreePath":null,"reset":true,"delta":format!("new output {i}")})
    })
}

// A second pane was deliberately selected before switching away.
fn previous() -> Terminals {
    let mut a = Terminals::default();
    a.begin("a", Some(owner()), true);
    a.active = "tty-2".into();
    a.selection.chosen = true;
    a.focus = true;
    a.secondary = Some("tty-1".into());
    for mut item in rows_for_a() {
        item["delta"] = json!("old output");
        let mut pane = Pane::create(24, 80);
        pane.ingest(item);
        a.panes.insert(s(&pane.state, "terminalId").into(), pane);
    }
    a
}

fn again() -> Terminals {
    let mut b = previous().park(Some(owner())).terminals;
    assert!(b.panes.is_empty() && b.active.is_empty() && !b.focus && !b.focused);
    let mut other = owner();
    other.thread = "b".into();
    b.begin("b", Some(other), true);
    assert!(b.selection.pending.is_none() && !b.opened);
    b.park(None).terminals
}

#[test]
fn second_tab_on_explicit_return_no_input_focus_or_old_output() {
    let mut tabs = again();
    tabs.restore(Some(owner()), &rows_for_a());
    assert!(tabs.active.is_empty());
    tabs.begin("a", Some(owner()), true);
    let mut rows = rows_for_a();
    rows[1]["status"] = json!("exited");
    tabs.restore(Some(owner()), &rows);
    assert_eq!(tabs.active, "tty-2");
    assert!(tabs.panes.is_empty() && tabs.secondary.is_none() && tabs.start_command.is_none());
    assert!(!tabs.focus && !tabs.focused && tabs.opened);
    assert!(tabs.selection.saved.is_empty() && tabs.selection.pending.is_none());
}

#[test]
fn never_choose_a_replacement_or_create_a_closed_session() {
    let [a, b] = rows_for_a();
    let mut cases = vec![vec![], vec![a.clone()], vec![b.clone(), b.clone()]];
    for (field, value) in [
        ("threadId", json!("b")),
        ("generation", json!("replacement")),
        ("generation", Value::Null),
        ("worktreePath", json!("/other")),
        ("cwd", json!("/other")),
        ("reset", json!(false)),
        ("status", json!("closed")),
    ] {
        let mut other = b.clone();
        other[field] = value;
        cases.push(vec![a.clone(), other]);
    }
    for list in cases {
        let mut tabs = again();
        tabs.begin("a", Some(owner()), true);
        tabs.restore(Some(owner()), &list);
        assert!(tabs.opened && tabs.active.is_empty() && tabs.selection.pending.is_none());
        tabs.restore(Some(owner()), &rows_for_a());
        assert!(tabs.active.is_empty());
    }
}

#[test]
fn invalid_or_replaced_owner_never_inherits_the_preference() {
    for change in [
        (|o: &mut Owner| o.environment = "other".into()) as fn(&mut Owner),
        |o| o.project = "other".into(),
        |o| o.root = "/other".into(),
        |o| o.checkout = Some("/checkout".into()),
        |o| o.thread = "b".into(),
        |o| o.instance = "other".into(),
        |o| o.profile = egui::Id::new("other"),
        |o| o.clock.0 += 1,
        |o| o.clock.1 += 1,
    ] {
        let changed = || {
            let mut o = owner();
            change(&mut o);
            Some(o)
        };
        assert!(
            previous()
                .park(changed())
                .terminals
                .selection
                .saved
                .is_empty()
        );
        for at_read in [false, true] {
            let mut tabs = again();
            tabs.begin("a", if at_read { Some(owner()) } else { changed() }, true);
            tabs.restore(changed(), &rows_for_a());
            assert!(tabs.active.is_empty());
        }
    }
    let mut tabs = again();
    tabs.begin("a", Some(owner()), true);
    tabs.active = "deliberate".into();
    tabs.restore(Some(owner()), &rows_for_a());
    assert_eq!(tabs.active, "deliberate");
}

#[test]
fn shell_detail_and_authenticated_instance_must_agree() {
    let (shell, detail, config) = context();
    for pointer in [
        "/projects/0/archivedAt",
        "/threads/0/deletedAt",
        "/threads/0/modelSelection/instanceId",
        "/threads/0/providerInstanceId",
        "/threads/0/worktreePath",
        "/threads/0/projectId",
    ] {
        let mut altered = shell.clone();
        *altered
            .pointer_mut(pointer)
            .unwrap_or_else(|| panic!("{pointer}")) = json!("stale");
        assert!(current(&altered, &detail, &config).is_none());
    }
    for status in ["unknown", "unauthenticated"] {
        let mut altered = config.clone();
        altered["providers"][0]["auth"]["status"] = json!(status);
        assert!(current(&shell, &detail, &altered).is_none());
    }
    let mut duplicate = config.clone();
    duplicate["providers"]
        .as_array_mut()
        .unwrap()
        .push(config["providers"][0].clone());
    assert!(current(&shell, &detail, &duplicate).is_none());
    let mut hidden = detail.clone();
    hidden["thread"]["handoff"] = json!({"state":"departed"});
    assert!(current(&shell, &hidden, &config).is_none());
}

#[test]
fn capped_and_no_implicit_or_unverified_remembering() {
    let mut tabs = previous();
    tabs.selection.chosen = false;
    assert!(
        tabs.park(Some(owner()))
            .terminals
            .selection
            .saved
            .is_empty()
    );
    assert!(previous().park(None).terminals.selection.saved.is_empty());
    let mut tabs = previous();
    for i in 0..LIMIT {
        let mut known = owner();
        known.thread = format!("older-{i}");
        tabs.selection.saved.push_back((
            known,
            Tab {
                id: "tab".into(),
                generation: "old".into(),
            },
        ));
    }
    let saved = tabs.park(Some(owner())).terminals.selection.saved;
    assert_eq!(saved.len(), LIMIT);
    assert_eq!(saved.front().unwrap().0.thread, "a");
    assert_eq!(
        saved.back().unwrap().0.thread,
        format!("older-{}", LIMIT - 2)
    );
}
