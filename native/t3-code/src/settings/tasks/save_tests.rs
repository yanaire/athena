use super::*;

fn example() -> (Tasks, Value, Value, Value) {
    let item = json!({
        "id":"task", "createdAt":"creation", "updatedAt":"version",
        "projectId":"b", "threadId":"t", "threadMode":"continue",
        "runtimeMode":"approval-required", "interactionMode":"default",
        "workspaceStrategy":{"type":"root"},
        "modelSelection":{"instanceId":"codex","model":"first"}
    });
    let config = json!({"providers":[
        {"instanceId":"codex","models":[{"slug":"first"},{"slug":"second"}]},
        {"instanceId":"other","models":[{"slug":"first"}]}
    ]});
    let shell = json!({
        "projects":[{"id":"a", "workspaceRoot":"/home/a"},
                    {"id":"b","workspaceRoot":"/home/b","updatedAt":"one"}],
        "threads":[{"id":"t","projectId":"b","runtimeMode":"approval-required","worktreePath":null}]
    });
    (
        Tasks {
            snapshot: json!({"tasks":[item]}),
            ..Default::default()
        },
        config,
        shell,
        item,
    )
}

#[test]
fn save_belongs_to_the_chosen_project_account_mode_and_checkout() {
    let (tasks, config, shell, item) = example();
    let visit = egui::Id::new(15);
    let target = |s: &Value, i: &Value| tasks.save_target(&config, s, i, visit).unwrap();
    let original = target(&shell, &item);
    let mut other = shell.clone();
    other["projects"][0]["workspaceRoot"] = json!("/home/changed");
    assert_eq!(original, target(&other, &item));
    for (path, change) in [
        ("/projects/1/workspaceRoot", "/home/fresh"),
        ("/projects/1/updatedAt", "two"),
        ("/threads/0/worktreePath", "/home/checkout"),
    ] {
        let mut changed = shell.clone();
        *changed.pointer_mut(path).unwrap() = json!(change);
        assert_ne!(original, target(&changed, &item));
    }
    for (path, change) in [
        ("/threadMode", "fresh_session"),
        ("/interactionMode", "plan"),
        ("/workspaceStrategy/type", "worktree"),
        ("/modelSelection/instanceId", "other"),
        ("/modelSelection/model", "second"),
    ] {
        let mut changed = item.clone();
        *changed.pointer_mut(path).unwrap() = json!(change);
        assert_ne!(original, target(&shell, &changed));
    }
    let mut changed = item.clone();
    changed["prompt"] = json!("unrelated input is not used as an identity");
    assert_eq!(original, target(&shell, &changed));
    assert_ne!(
        Some(original),
        tasks.save_target(&config, &shell, &item, visit.with(1))
    );
}

#[test]
fn replaced_edits_and_disappearing_or_ambiguous_destinations_have_no_target() {
    let (mut tasks, config, shell, item) = example();
    let visit = egui::Id::new(15);
    let missing =
        |tasks: &Tasks, s: &Value| assert!(tasks.save_target(&config, s, &item, visit).is_none());
    for key in ["projects", "threads"] {
        let mut change = shell.clone();
        let rows = change[key].as_array_mut().unwrap();
        rows.push(rows.last().unwrap().clone());
        missing(&tasks, &change);
        change[key] = json!([]);
        missing(&tasks, &change);
    }
    for (field, value) in [
        ("archivedAt", "closed"),
        ("deletedAt", "gone"),
        ("projectId", "a"),
        ("runtimeMode", "full-access"),
    ] {
        let mut change = shell.clone();
        change["threads"][0][field] = json!(value);
        missing(&tasks, &change);
    }
    for field in ["createdAt", "updatedAt"] {
        tasks.snapshot["tasks"][0] = item.clone();
        tasks.snapshot["tasks"][0][field] = json!("different");
        missing(&tasks, &shell);
    }
    tasks.snapshot["tasks"] = json!([item, item]);
    missing(&tasks, &shell);
    tasks.snapshot["tasks"] = json!([]);
    missing(&tasks, &shell);
    let mut new_task = item;
    new_task.as_object_mut().unwrap().remove("id");
    assert!(
        tasks
            .save_target(&config, &shell, &new_task, visit)
            .is_some()
    );
}

#[test]
fn only_continuous_enabled_presses_can_reuse_the_save_control() {
    let mut tasks = Tasks::default();
    let a = Some(egui::Id::new("a"));
    let b = Some(egui::Id::new("b"));
    assert_eq!(tasks.press_start(a, 16), Some(16));
    tasks.cancel_actions(); // retire list actions while showing the editor
    assert_eq!(tasks.press_start(a, 17), Some(16));
    assert_eq!(tasks.press_start(b, 18), Some(18));
    assert_eq!(tasks.press_start(a, 19), Some(19));
    assert_eq!(tasks.press_start(a, 22), Some(22));
    assert_eq!(tasks.press_start(None, 23), None);
    assert_eq!(tasks.press_start(a, 24), Some(24));
    tasks.save_visit = None; // replacement Config or subscription
    assert_eq!(tasks.press_start(a, 25), Some(25));
}
