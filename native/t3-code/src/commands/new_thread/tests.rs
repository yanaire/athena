use super::*;
use serde_json::json;

fn fixture() -> (PaletteVisit, Value) {
    let visit = PaletteVisit {
        environment: "local".into(),
        project: "p".into(),
        thread: "t".into(),
        generation: 3,
        clock: (4, 1),
        archived: false,
    };
    let folder = |id: &str, title: &str| {
        let root = if cfg!(windows) {
            format!("C:/mock/{id}")
        } else {
            format!("/mock/{id}")
        };
        json!({"id":id,"title":title,"workspaceRoot":root})
    };
    let mut shell = json!({"snapshotSequence":3,"projects":[folder("first","Twin"),folder("p","Example"),folder("last","Twin"),folder("star","Pinned"),folder("past","Closed"),folder("temp","Scratch")]});
    shell["projects"][3]["pinnedAt"] = json!("now");
    shell["projects"][4]["archivedAt"] = json!("past");
    shell["projects"][5]["isScratch"] = json!(true);
    (visit, shell)
}

#[test]
fn current_then_pinned_then_shell_order_with_only_ambiguous_paths_shown() {
    let (visit, shell) = fixture();
    let list = projects(&visit, &Value::Null, &shell).unwrap();
    assert!(!list.direct);
    let ids = list
        .choices
        .iter()
        .map(|v| v.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["p", "star", "first", "last"]);
    for (i, p) in list.choices.iter().enumerate() {
        assert_eq!(p.label.contains("/mock/"), i >= 2);
    }
    let mut other = shell.clone();
    other["projects"][2]["workspaceRoot"] = json!("/changed");
    assert_ne!(
        projects(&visit, &Value::Null, &other).unwrap().stamp,
        list.stamp
    );
    let scratch = projects(
        &visit,
        &json!({"scratchWorkspaceRoot":shell["projects"][1]["workspaceRoot"]}),
        &shell,
    )
    .unwrap();
    assert_ne!(list.stamp, scratch.stamp);
    assert_eq!(scratch.choices[0].id, visit.project);
    assert!(
        scratch.choices[0]
            .label
            .ends_with(tr("No project", "프로젝트 없음"))
    );
    assert_eq!(scratch.choices.len(), 4);
}

#[test]
fn invalid_sibling_never_silently_promotes_the_current_project() {
    let (visit, mut shell) = fixture();
    shell["projects"].as_array_mut().unwrap().truncate(2);
    shell["projects"][0]["environmentId"] = json!("elsewhere");
    let list = projects(&visit, &Value::Null, &shell).unwrap();
    assert_eq!(list.choices.len(), 1);
    assert!(!list.direct);
    shell["projects"][0]["id"] = json!("p");
    assert!(projects(&visit, &Value::Null, &shell).is_none());
    shell["projects"].as_array_mut().unwrap().remove(0);
    assert!(projects(&visit, &Value::Null, &shell).unwrap().direct);
    shell["snapshotSequence"] = Value::Null;
    assert!(projects(&visit, &Value::Null, &shell).is_none());
}

#[test]
fn opening_and_editing_with_enter_never_launch_the_first_match() {
    let (visit, shell) = fixture();
    let list = projects(&visit, &Value::Null, &shell).unwrap();
    let ctx = Context::default();
    let mut chooser = Chooser {
        anchor: Anchor::Sidebar(Id::new("test")),
        stamp: list.stamp,
        sequence: list.sequence,
        search: String::new(),
        cursor: 0,
        pass: ctx.cumulative_pass_nr(),
        seen: ctx.cumulative_pass_nr(),
    };
    let enter = |pressed| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let mut frame = |events| {
        let mut choice = Pick::Open;
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| choice = chooser.show(ctx, &list.choices, false),
        );
        choice
    };
    assert!(matches!(frame(vec![enter(true)]), Pick::Open));
    assert!(matches!(frame(vec![enter(false)]), Pick::Open));
    assert!(matches!(
        frame(vec![Event::Paste("pinned".into()), enter(true)]),
        Pick::Open
    ));
    assert!(matches!(frame(vec![enter(false)]), Pick::Open));
    assert!(matches!(frame(vec![enter(true)]), Pick::Select(1)));
}

#[test]
fn shortcut_needs_contiguous_visits_not_a_sidebar_response() {
    let button = Anchor::Sidebar(Id::new("test"));
    assert!(button.live(1, 1));
    assert!(!button.live(1, 2));
    assert!(Anchor::Shortcut.live(1, 1));
    assert!(Anchor::Shortcut.live(1, 2));
    assert!(!Anchor::Shortcut.live(1, 3));
    assert!(!Anchor::Shortcut.live(u64::MAX, 0));
}

#[test]
fn opening_chord_with_enter_never_confirms_in_either_order() {
    let key = |key, modifiers, pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    for reversed in [false, true] {
        let ctx = Context::default();
        let mut events = vec![
            key(Key::N, Modifiers::COMMAND, true),
            key(Key::Enter, Modifiers::NONE, true),
        ];
        if reversed {
            events.reverse();
        }
        let keep = [
            Event::Paste("typed".into()),
            key(Key::N, Modifiers::COMMAND, false),
        ];
        events.extend(keep.clone());
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                assert!(!cancel_mixed(ctx, |k, _| k == Key::O));
                assert!(cancel_mixed(ctx, |k, m| k == Key::N && m.command));
                assert!(ctx.input(|i| i.events == keep));
            },
        );
    }
}

#[test]
fn destination_stamp_treats_reset_and_override_as_different_from_inheritance() {
    let (visit, shell) = fixture();
    let mut config = json!({"settings":{"projectSettingsOverrides":{"p":{}}}});
    let before = projects(&visit, &config, &shell).unwrap().stamp;
    config["settings"]["projectSettingsOverrides"]["p"]["defaultModelSelection"] = Value::Null;
    let reset = projects(&visit, &config, &shell).unwrap().stamp;
    assert_ne!(before, reset);
    config["settings"]["projectSettingsOverrides"]["p"]["defaultModelSelection"] =
        json!({"instanceId":"lab","model":"shared"});
    let first = projects(&visit, &config, &shell).unwrap().stamp;
    assert_ne!(reset, first);
    config["settings"]["projectSettingsOverrides"]["p"]["defaultModelSelection"]["instanceId"] =
        json!("home");
    assert_ne!(first, projects(&visit, &config, &shell).unwrap().stamp);
}

#[test]
fn palette_project_entry_needs_one_fresh_gesture() {
    let ctx = Context::default();
    let enter = |repeat| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    };
    for (events, expected) in [
        (vec![enter(false)], true),
        (vec![enter(true)], false),
        (vec![Event::Paste("text".into()), enter(false)], false),
        (
            vec![
                enter(false),
                Event::Ime(egui::ImeEvent::Commit("한".into())),
            ],
            false,
        ),
    ] {
        let mut allowed = false;
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| allowed = palette_activation(ctx),
        );
        assert_eq!(allowed, expected);
    }
}
