use super::*;

struct Local {
    shell: Value,
    detail: Value,
    env: &'static str,
    generation: u64,
}

impl Local {
    fn sample() -> Self {
        let a = json!({"id":"ta","projectId":"a"});
        Self {
            env: "local",
            generation: 1,
            detail: json!({"thread":a}),
            shell: json!({
                "threads":[a,{"id":"tb","projectId":"b"}],
                "projects":[{"id":"a","title":"Twin","workspaceRoot":"/a"},
                            {"id":"b","title":"Twin","workspaceRoot":"/b"}]
            }),
        }
    }

    fn target(&self) -> ThreadTarget<'_> {
        let thread = s(&self.detail["thread"], "id");
        ThreadTarget {
            env: self.env,
            project: s(&self.detail["thread"], "projectId"),
            thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row: rows(&self.shell, "threads")
                .iter()
                .find(|r| r["id"] == thread)
                .unwrap_or(&Value::Null),
        }
    }

    fn open(&self) -> Settings {
        let mut settings = Settings {
            visible: true,
            tab: 1,
            ..Default::default()
        };
        settings.bind_project(&self.target(), 10);
        assert!(settings.visit(&self.target()).is_some());
        settings
    }
}

#[test]
fn commands_are_scoped_at_dispatch_and_never_retargeted() {
    let mut local = Local::sample();
    let mut settings = local.open();
    settings.workspace["title"] = json!("A draft");
    settings.editor.active.as_mut().unwrap().title_edited = true;
    let title = json!({"type":"project.update","projectId":"a","title":"A draft"});
    let remove = json!({"type":"project.delete","projectId":"a","force":true});
    assert!(!settings.allowed(&local.target(), Job::UpdateProject, &remove));
    settings.removing = true;
    let actions = [
        (Job::UpdateProject, title),
        (Job::UpdateProject, remove),
        (Job::Layout, json!({"projectId":"a"})),
        (Job::GrantFolder, json!({"projectId":"a"})),
        (Job::MoveThread, json!({"threadId":"ta"})),
        (Job::Scan, json!({"workspaceRoot":"/a"})),
    ];
    // Only capture the pre-dispatch decision; no Workspace, RPCs or jobs.
    let capture = |local: &Local, settings: &Settings| {
        actions
            .iter()
            .filter(|(job, input)| settings.allowed(&local.target(), *job, input))
            .collect::<Vec<_>>()
    };
    assert_eq!(capture(&local, &settings).len(), actions.len());
    assert!(!settings.allowed(
        &local.target(),
        Job::UpdateProject,
        &json!({"type":"project.delete","projectId":"b"})
    ));
    local.detail["thread"] = local.shell["threads"][1].clone();
    assert!(capture(&local, &settings).is_empty());
    for kind in ["project.update", "project.delete"] {
        assert!(!settings.allowed(
            &local.target(),
            Job::UpdateProject,
            &json!({"type":kind,"projectId":"b"})
        ));
    }
    local.detail["thread"] = local.shell["threads"][0].clone();
    local.generation += 2;
    assert!(capture(&local, &settings).is_empty());
}

#[test]
fn root_checkout_archive_and_missing_or_ambiguous_rows_block_the_current_visit() {
    for case in 0..9 {
        let mut local = Local::sample();
        let mut settings = local.open();
        match case {
            0 => local.shell["projects"][0]["workspaceRoot"] = json!("/replacement"),
            1 => local.shell["projects"][0]["archivedAt"] = json!("now"),
            2 => local.shell["projects"][0]["deletedAt"] = json!("now"),
            3 => local.shell["threads"][0]["worktreePath"] = json!("/new"),
            4 => {
                local.shell["threads"][0]["worktreePath"] = json!("/new");
                local.detail["thread"]["worktreePath"] = json!("/new");
            }
            5 => local.shell["projects"][1] = local.shell["projects"][0].clone(),
            6 => local.env = "other",
            7 => local.shell["threads"] = json!([]),
            _ => settings.workspace["id"] = json!("b"),
        }
        assert!(settings.visit(&local.target()).is_none(), "{case}");
        assert!(!settings.accepts(&local.target(), Job::Layout, 11, Some(&json!({}))));
    }
}

#[test]
fn a_draft_is_only_restored_on_explicit_reentry_not_by_a_late_reply() {
    let mut local = Local::sample();
    let mut settings = local.open();
    let original = settings.visit(&local.target()).unwrap().widget;
    settings.workspace["title"] = json!("unsaved A");
    settings.script_name = "label A".into();
    settings.script_command = "sample A".into();
    settings.run_setup = true;
    settings.removing = true;
    settings.layout = json!({"commands":[{"kind":"old"}]});
    settings.scan = json!({"folders":["/old"]});
    settings.park_project();
    assert!(settings.workspace.is_null() && settings.layout.is_null() && settings.scan.is_null());
    assert!(!settings.removing);
    local.detail["thread"] = local.shell["threads"][1].clone();
    local.generation += 1;
    settings.bind_project(&local.target(), 20);
    assert_eq!(settings.workspace["title"], "Twin");
    assert!(
        settings.script_name.is_empty()
            && settings.script_command.is_empty()
            && !settings.run_setup
    );
    settings.script_name = "label B".into();
    settings.park_project();
    local.detail["thread"] = local.shell["threads"][0].clone();
    local.generation += 1;
    assert!(settings.visit(&local.target()).is_none());
    settings.bind_project(&local.target(), 30);
    assert_ne!(settings.visit(&local.target()).unwrap().widget, original);
    assert_eq!(settings.workspace["title"], "unsaved A");
    assert_eq!(settings.script_name, "label A");
    assert_eq!(settings.script_command, "sample A");
    assert!(settings.run_setup && !settings.removing);
    for job in [
        Job::Scan,
        Job::Layout,
        Job::UpdateProject,
        Job::MoveThread,
        Job::GrantFolder,
    ] {
        assert!(!settings.accepts(&local.target(), job, 30, Some(&local.shell["projects"][0])));
        assert!(!settings.accepts(&local.target(), job, 19, None));
        assert!(settings.accepts(&local.target(), job, 31, Some(&local.shell["projects"][0])));
    }
    assert!(!settings.accepts(
        &local.target(),
        Job::UpdateProject,
        32,
        Some(&local.shell["projects"][1])
    ));
    let mut foreign = local.shell["projects"][0].clone();
    foreign["environmentId"] = json!("another");
    assert!(!settings.accepts(&local.target(), Job::GrantFolder, 33, Some(&foreign)));
    settings.updated_workspace(local.shell["projects"][0].clone());
    assert_eq!(settings.workspace["title"], "unsaved A");
    settings.visible = false;
    assert!(!settings.accepts(&local.target(), Job::Scan, 33, None));
}

#[test]
fn profile_change_drops_drafts_and_needs_readbacks_issued_after_the_change() {
    let mut local = Local::sample();
    let mut settings = local.open();
    settings.script_command = "A only".into();
    settings.park_project();
    assert_eq!(settings.editor.drafts.len(), 1);
    settings.replace_project_profile(100);
    local.env = "replacement";
    assert!(settings.editor.drafts.is_empty());
    settings.editor.observe(Job::Shell, 99);
    settings.editor.observe(Job::Thread, 100);
    settings.bind_project(&local.target(), 100);
    assert!(settings.visit(&local.target()).is_none());
    settings.editor.observe(Job::Shell, 101);
    settings.bind_project(&local.target(), 101);
    assert!(settings.visit(&local.target()).is_none());
    settings.editor.observe(Job::Thread, 102);
    assert!(settings.visit(&local.target()).is_none());
    settings.bind_project(&local.target(), 102);
    assert!(settings.visit(&local.target()).is_some());
    assert!(settings.script_command.is_empty());
}

#[test]
fn draft_memory_is_bounded_and_never_restored_to_another_root() {
    let mut local = Local::sample();
    let mut settings = local.open();
    for i in 0..12 {
        settings.script_name = format!("iteration-{i}");
        settings.park_project();
        local.shell["projects"][0]["workspaceRoot"] = json!(format!("/replacement-{i}"));
        settings.bind_project(&local.target(), 12 + i);
        assert!(settings.script_name.is_empty());
    }
    assert_eq!(settings.editor.drafts.len(), 8);
}

#[test]
fn a_project_only_selection_is_not_permission_to_move_a_stale_thread() {
    let local = Local::sample();
    let mut settings = local.open();
    settings.park_project();
    let mut target = local.target();
    target.thread = "";
    settings.bind_project(&target, 14);
    assert!(settings.visit(&target).is_none());
    target.detail = &Value::Null;
    settings.bind_project(&target, 15);
    assert!(settings.allowed(
        &target,
        Job::UpdateProject,
        &json!({"projectId":"a","type":"project.update","pinned":true})
    ));
    assert!(!settings.allowed(&target, Job::MoveThread, &json!({"threadId":"ta"})));
}

#[test]
fn held_pointer_does_not_carry_across_a_reopened_editor() {
    let mut local = Local::sample();
    let mut settings = local.open();
    let ctx = egui::Context::default();
    let mut events = vec![];
    let mut center = egui::Pos2::ZERO;
    let mut frame = |settings: &Settings, local: &Local, pressed: Option<bool>| {
        let input = pressed
            .map(|pressed| {
                vec![
                    egui::Event::PointerMoved(center),
                    egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            })
            .unwrap_or_default();
        let _ = ctx.run(
            egui::RawInput {
                events: input,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if let Some(v) = settings.visit(&local.target()) {
                        let save = ui.push_id(v.widget, |ui| ui.button("이름 저장")).inner;
                        center = save.rect.center();
                        if save.clicked() {
                            let cmd =
                                json!({"projectId":local.target().project,"type":"project.update"});
                            if settings.allowed(&local.target(), Job::UpdateProject, &cmd) {
                                events.push(cmd);
                            }
                        }
                    }
                });
            },
        );
    };
    frame(&settings, &local, None);
    frame(&settings, &local, Some(true));
    settings.park_project();
    local.generation += 2;
    settings.bind_project(&local.target(), 20);
    frame(&settings, &local, Some(false));
    frame(&settings, &local, Some(true));
    frame(&settings, &local, Some(false));
    assert_eq!(
        events,
        vec![json!({"projectId":"a","type":"project.update"})]
    );
}

#[test]
fn stale_catalog_or_scan_cannot_surface_as_current_folder_actions() {
    let local = Local::sample();
    let mut settings = local.open();
    let tracked = json!({"name":"library","path":"/sibling"});
    settings.workspace["trackedFolders"] = json!([tracked]);
    assert!(settings.project_folder(&tracked));
    assert!(!settings.project_folder(&json!({"name":"library","path":"/previous"})));
    assert!(!settings.project_folder(&json!({"name":"other name","path":"/sibling"})));
    for (path, expected) in [
        ("/a/sub/repo", true),
        ("/a", false),
        ("/a/../b", false),
        ("/ab/sub", false),
    ] {
        assert_eq!(
            settings.project_folder(&json!({"path":path,"discovered":true})),
            expected
        );
    }
    assert!(!settings.accepts(
        &local.target(),
        Job::Scan,
        15,
        Some(&json!({"workspaceRoot":"/b"}))
    ));
}

mod title;
