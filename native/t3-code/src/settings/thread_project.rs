//! Entry point shared by the desktop header and thread context menus.
//! The project editor writes through App.project. Never retarget it to a
//! different project's menu row, even if it has the same display name.
use super::*;

struct Target<'a> {
    env: &'a str,
    project: &'a str,
    thread: &'a str,
    generation: u64,
    shell: &'a Value,
    detail: &'a Value,
    row: &'a Value,
}

// A stale search row is not authoritative. Require the current shell and
// detail to agree as well. A native shell can omit the environment field.
impl Target<'_> {
    fn resolve(&self) -> Option<&Value> {
        let live = |row: &Value| {
            row["deletedAt"].is_null()
                && row["archivedAt"].is_null()
                && row.get("environmentId").is_none_or(|id| id == self.env)
        };
        if [self.env, self.project, self.thread]
            .iter()
            .any(|s| s.trim().is_empty())
            || !live(self.shell)
            || !live(self.detail)
        {
            return None;
        }
        let mut projects = rows(self.shell, "projects")
            .iter()
            .filter(|p| p["id"] == self.project);
        let project = projects.next()?;
        if projects.next().is_some()
            || !live(project)
            || s(project, "workspaceRoot").trim().is_empty()
        {
            return None;
        }
        let mut threads = rows(self.shell, "threads")
            .iter()
            .filter(|t| t["id"] == self.thread);
        let current = threads.next()?;
        if threads.next().is_some()
            || self.row["updatedAt"] != current["updatedAt"]
            || ![self.row, current, &self.detail["thread"]]
                .into_iter()
                .all(|t| t["id"] == self.thread && t["projectId"] == self.project && live(t))
        {
            return None;
        }
        Some(project)
    }
}

impl Settings {
    fn project_menu_button(
        &mut self,
        ui: &mut Ui,
        target: Target<'_>,
        blocked: bool,
    ) -> Option<egui::Response> {
        if blocked
            || self.visible
            || self.sessions.has_pending_selection()
            || (self.workspace["id"].is_string()
                && self.workspace["id"] != target.project
                && (!self.script_name.is_empty() || !self.script_command.is_empty()))
        {
            return None;
        }
        let project = target.resolve()?;
        let scope = (
            "thread-project",
            target.env,
            target.project,
            target.thread,
            target.generation,
        );
        let response = ui.push_id(scope, |ui| ui.button("프로젝트 설정")).inner;
        if response.clicked() {
            // Same controls as the existing Project tab. Don't run the generic
            // tab transition: it tears down previews and aborts pending logins.
            self.sessions.hide_idle_view();
            self.removing = false;
            self.workspace = project.clone();
            self.scan = Value::Null;
            self.layout = Value::Null;
            self.tab = 1;
            self.visible = true;
            ui.close();
        }
        Some(response)
    }
}

impl App {
    pub(crate) fn thread_project_menu(&mut self, ui: &mut Ui, row: &Value) {
        let blocked = self.archived
            || [
                Job::Sessions,
                Job::ImportHistory,
                Job::UpdateProject,
                Job::NewProject,
                Job::MoveThread,
                Job::GrantFolder,
                Job::Layout,
                Job::Scan,
                Job::Open,
                Job::Create,
                Job::Rewind,
                Job::Settings,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job));
        let target = Target {
            env: s(&self.config["environment"], "environmentId"),
            project: &self.project,
            thread: &self.thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row,
        };
        if self
            .settings
            .project_menu_button(ui, target, blocked)
            .is_some_and(|r| r.clicked())
        {
            // Use the already loaded policy and folder catalog, never change
            // the selected checkout just to display project information.
            self.load_project_layout();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{
        CentralPanel, Context, Event, Key, Modifiers, PointerButton, Popup, Pos2, RawInput, Rect,
    };

    fn fixture() -> (Value, Value, Value) {
        let thread = json!({"id":"t","projectId":"p"});
        let shell = json!({
            "projects":[{"id":"other","title":"Twin","workspaceRoot":"/b"},
                        {"id":"p","title":"Twin","workspaceRoot":"/a"}],
            "threads":[{"id":"another","projectId":"other"},thread]
        });
        (shell, json!({"thread":thread}), thread)
    }

    fn target<'a>(shell: &'a Value, detail: &'a Value, row: &'a Value) -> Target<'a> {
        Target {
            env: "local",
            thread: "t",
            project: "p",
            generation: 1,
            shell,
            detail,
            row,
        }
    }

    #[test]
    fn requires_current_unambiguous_project_and_thread_in_this_environment() {
        let (shell, detail, row) = fixture();
        let selected = target(&shell, &detail, &row);
        assert_eq!(selected.resolve().unwrap()["workspaceRoot"], "/a");
        assert!(
            Target {
                env: "",
                ..selected
            }
            .resolve()
            .is_none()
        );
        for bad in [
            json!({}),
            json!({"id":"another","projectId":"p"}),
            json!({"id":"t","projectId":"other"}),
            json!({"id":"t","projectId":"p","archivedAt":"now"}),
            json!({"id":"t","projectId":"p","deletedAt":"now"}),
            json!({"id":"t","projectId":"p","environmentId":"foreign"}),
        ] {
            assert!(target(&shell, &detail, &bad).resolve().is_none());
            let stale = json!({"thread":bad});
            assert!(target(&shell, &stale, &row).resolve().is_none());
            let mut missing = shell.clone();
            missing["threads"][1] = bad;
            assert!(target(&missing, &detail, &row).resolve().is_none());
        }
        let stale_row = json!({"id":"t","projectId":"p","updatedAt":"old"});
        assert!(target(&shell, &detail, &stale_row).resolve().is_none());
        for field in [
            "archivedAt",
            "deletedAt",
            "environmentId",
            "workspaceRoot",
            "id",
        ] {
            let mut changed = shell.clone();
            changed["projects"][1][field] = json!(if field == "workspaceRoot" {
                " "
            } else {
                "other"
            });
            assert!(target(&changed, &detail, &row).resolve().is_none());
        }
        for field in ["threads", "projects"] {
            let mut changed = shell.clone();
            changed[field][0] = shell[field][1].clone();
            assert!(target(&changed, &detail, &row).resolve().is_none());
        }
    }

    #[derive(Default)]
    struct Driver {
        ctx: Context,
        settings: Settings,
        anchor: Pos2,
        entry: Option<Pos2>,
        focused: bool,
        activations: usize,
        generation: u64,
        blocked: bool,
    }

    impl Driver {
        fn frame(&mut self, context: bool, events: Vec<Event>) {
            let (shell, detail, row) = fixture();
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(840., 560.))),
                events,
                ..Default::default()
            };
            self.entry = None;
            self.focused = false;
            let _ = self.ctx.run(raw, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(if context { 204. } else { 244. });
                    let mut menu = |ui: &mut Ui| {
                        ui.set_min_width(158.);
                        assert!(!ui.button("태그 편집…").clicked());
                        let mut active = target(&shell, &detail, &row);
                        active.generation = self.generation;
                        if let Some(item) =
                            self.settings.project_menu_button(ui, active, self.blocked)
                        {
                            self.entry = Some(item.interact_rect.center());
                            self.focused = item.has_focus();
                            if item.clicked() {
                                self.activations += 1;
                            }
                        }
                        assert!(!ui.button("대화 ID 복사").clicked());
                    };
                    if context {
                        let anchor = thread_row(ui, Icon::Chat, "테스트", true, None);
                        self.anchor = anchor.rect.center();
                        anchor.context_menu(menu);
                    } else {
                        let anchor = button(ui, Icon::More, "", false);
                        self.anchor = anchor.rect.center();
                        Popup::menu(&anchor).show(&mut menu);
                    }
                });
            });
        }

        fn mouse(&mut self, context: bool, pos: Pos2, button: PointerButton, pressed: bool) {
            self.frame(
                context,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }

        fn key(&mut self, context: bool, key: Key) {
            for pressed in [true, false] {
                self.frame(
                    context,
                    vec![Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
        }

        fn open(&mut self, context: bool) {
            self.frame(context, vec![]);
            self.frame(context, vec![]);
            let button = if context {
                PointerButton::Secondary
            } else {
                PointerButton::Primary
            };
            self.mouse(context, self.anchor, button, true);
            self.mouse(context, self.anchor, button, false);
            self.frame(context, vec![]);
            self.frame(context, vec![]);
        }
    }

    #[test]
    fn header_and_sidebar_context_menu_enter_current_project_once() {
        for context in [false, true] {
            let mut d = Driver::default();
            d.settings.query = "preserved".into();
            d.settings.workspace = json!({"id":"other"});
            d.settings.layout = json!({"commands":[{"kind":"old"}]});
            d.open(context);
            let pos = d.entry.expect("project entry");
            assert!(!d.settings.visible);
            for pressed in [true, false] {
                d.mouse(context, pos, PointerButton::Primary, pressed);
            }
            d.frame(context, vec![]);
            assert_eq!(d.activations, 1);
            assert!(d.settings.visible);
            assert_eq!(d.settings.tab, 1);
            assert_eq!(d.settings.workspace["workspaceRoot"], "/a");
            assert_eq!(d.settings.query, "preserved");
            assert!(d.settings.layout.is_null());
        }
    }

    #[test]
    fn no_entry_when_import_busy_or_settings_already_open_and_escape_is_inert() {
        for visible in [true, false] {
            let mut d = Driver {
                blocked: !visible,
                ..Default::default()
            };
            d.settings.visible = visible;
            d.settings.tab = 8;
            d.open(true);
            assert!(d.entry.is_none());
            assert_eq!(d.settings.tab, 8);
            assert_eq!(d.settings.visible, visible);
            assert_eq!(d.activations, 0);
        }
        let mut d = Driver::default();
        d.open(false);
        assert!(d.entry.is_some());
        d.key(false, Key::Escape);
        d.frame(false, vec![]);
        assert!(d.entry.is_none());
        assert!(!d.settings.visible);
        assert_eq!(d.activations, 0);
    }

    #[test]
    fn another_projects_unsaved_script_stays_private() {
        let mut d = Driver::default();
        d.settings.workspace = json!({"id":"other"});
        d.settings.script_command = "demo script".into();
        d.open(false);
        assert!(d.entry.is_none());
        assert_eq!(d.settings.script_command, "demo script");
        assert_eq!(d.settings.workspace["id"], "other");
        assert_eq!(d.activations, 0);
    }

    #[test]
    fn press_from_prior_visit_does_not_open_reused_row() {
        let mut d = Driver::default();
        d.open(true);
        let pos = d.entry.unwrap();
        d.mouse(true, pos, PointerButton::Primary, true);
        d.generation += 1;
        d.mouse(true, pos, PointerButton::Primary, false);
        assert!(!d.settings.visible);
        assert_eq!(d.activations, 0);
    }

    #[test]
    fn import_starting_mid_click_cancels_the_entry() {
        let mut d = Driver::default();
        d.open(true);
        let pos = d.entry.unwrap();
        d.mouse(true, pos, PointerButton::Primary, true);
        d.blocked = true;
        d.mouse(true, pos, PointerButton::Primary, false);
        assert!(!d.settings.visible);
        assert_eq!(d.activations, 0);
    }

    #[test]
    fn keyboard_activates_the_open_item_without_a_second_pointer_click() {
        let mut d = Driver::default();
        d.open(false);
        assert!(d.entry.is_some());
        // Tab traverses both the trigger and the menu's neighboring controls.
        // Only press Enter once the actual settings entry has keyboard focus.
        for _ in 0..4 {
            d.key(false, Key::Tab);
            if d.focused {
                break;
            }
        }
        assert!(d.focused, "Tab never reached the settings item");
        assert!(!d.settings.visible);
        d.key(false, Key::Enter);
        assert_eq!(d.activations, 1);
        assert!(d.settings.visible);
        assert_eq!(d.settings.tab, 1);
    }
}
