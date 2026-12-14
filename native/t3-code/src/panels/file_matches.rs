//! Scope Files row gestures to the displayed reply. All edits to the private
//! directory, query or filters reload synchronously. Jobs admits only the
//! latest Files serial and each reply replaces the whole, immutable list.
//! A serial + row position identifies the result without retaining its text.
use super::{App, FileScope, Job, Panel, Tools, s};
use egui::{Event, FontId, Galley, Id, Key, PointerButton, Response, Ui};
use serde_json::Value;
use std::sync::Arc;

pub(super) const LIMIT: usize = 200;

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Folder,
    Names,
    Contents,
}

impl Source {
    fn of(tools: &Tools) -> Self {
        if tools.search.trim().is_empty() {
            Self::Folder
        } else if tools.content_search {
            Self::Contents
        } else {
            Self::Names
        }
    }
}

#[derive(PartialEq)]
enum Phase {
    Pending,
    Ready,
    More,
}

pub(super) struct Listing {
    scope: FileScope,
    pub(super) serial: u64,
    source: Source,
    phase: Phase,
    visit: Option<(u64, Id)>,
}

impl Listing {
    pub(super) fn pending(app: &App, cwd: String, access_at_read: u64) -> Self {
        Self {
            scope: FileScope {
                generation: app.generation,
                access_at_read,
                environment: s(&app.config["environment"], "environmentId").to_owned(),
                project: app.project.clone(),
                cwd,
            },
            serial: app.jobs.last_issued(),
            source: Source::of(&app.tools),
            phase: Phase::Pending,
            visit: None,
        }
    }

    pub(super) fn current(&self, app: &App) -> bool {
        app.tools.panel == Panel::Files
            && app.tools.file.is_empty()
            && self.source == Source::of(&app.tools)
            && self.scope.access_at_read == app.jobs.provider_clock().1
            && self.scope.current(app)
    }

    pub(super) fn complete(mut self, data: &Value) -> Option<Self> {
        if self.phase != Phase::Pending || data.get("error").is_some() {
            return None;
        }
        let (key, other) = if self.source == Source::Contents {
            ("matches", "entries")
        } else {
            ("entries", "matches")
        };
        let rows = data[key].as_array()?;
        if data.get(other).is_some() {
            return None;
        }
        self.phase = if self.source == Source::Names
            && data["truncated"] == true
            && rows.len() == LIMIT
            && rows.iter().all(valid_entry)
        {
            Phase::More
        } else {
            Phase::Ready
        };
        Some(self)
    }

    fn visit(&mut self, pass: u64, enabled: bool) -> Option<Id> {
        let previous = self.visit.take();
        if !enabled || self.phase == Phase::Pending {
            return None;
        }
        let id = previous
            .filter(|(last, _)| last.checked_add(1) == Some(pass))
            .map_or_else(|| Id::new(("file-rows", self.serial, pass)), |(_, id)| id);
        self.visit = Some((pass, id));
        Some(id)
    }

    // Reserve space below the list. Do not insert a widget ahead of the rows:
    // their origin, focus and hit targets should not shift with the hint.
    pub(super) fn footer(&self, app: &App, ui: &Ui) -> Option<Arc<Galley>> {
        if self.phase != Phase::More || app.jobs.busy(Job::Files) || !self.current(app) {
            return None;
        }
        let note = ui.painter().layout(
            crate::locale::tr(
                "More matches available. Refine your search.",
                "결과가 더 있습니다. 검색어를 구체적으로 입력하세요.",
            )
            .to_owned(),
            FontId::proportional(12.),
            super::muted(),
            ui.available_width().max(1.),
        );
        (ui.available_height() - note.size().y - ui.spacing().item_spacing.y
            >= 65. + ui.visuals().clip_rect_margin)
            .then_some(note)
    }
}

impl App {
    pub(crate) fn open_picked_file(&mut self, path: &str, line: Option<u64>) {
        if self.tools.dirty()
            || self.tools.saving.is_some()
            || self.jobs.busy(Job::Read)
            || self.jobs.busy(Job::Save)
        {
            return;
        }
        self.tools.panel = Panel::Files;
        self.tools.focus_search = false;
        if self.tools.file == path
            && self.owns_file()
            && (line.is_none()
                || self
                    .tools
                    .file_owner
                    .as_ref()
                    .is_some_and(|owner| owner.access_at_read == self.jobs.provider_clock().1))
        {
            // A second reveal of the same loaded document should not discard
            // the editor or its Undo history. The next frame consumes the line.
            if line.is_some() {
                self.tools.line = line;
            }
            return;
        }
        self.read_panel_file(path, line);
    }

    pub(super) fn owns_file_rows(&self) -> bool {
        !self.jobs.busy(Job::Files)
            && self
                .tools
                .file_listing
                .as_ref()
                .is_some_and(|list| list.phase != Phase::Pending && list.current(self))
    }

    pub(super) fn file_row_visit(&mut self, ui: &Ui) -> Option<Id> {
        let ctx = ui.ctx();
        let active = self.owns_file_rows()
            && ui.is_enabled()
            && ctx.input(|i| {
                i.focused
                    && !(i.pointer.primary_down()
                        && i.raw
                            .events
                            .iter()
                            .any(|e| matches!(e, Event::MouseWheel { .. })))
            })
            && !self.commands.ime_active()
            && !self.commands.find
            && !self.commands.palette
            && !self.commands.picker.open()
            && !self.composer_covered()
            && self.rename.is_none()
            && !self.stash_open
            && !self.guest.dialog_open()
            && !self.inbox.tag_dialog_open()
            && !self.tools.review.dialog_open()
            && !self.forge.open()
            && !egui::Popup::is_any_open(ctx)
            && !ctx.memory(|m| m.top_modal_layer().is_some());
        self.tools
            .file_listing
            .as_mut()?
            .visit(ctx.cumulative_pass_nr(), active)
    }
}

// Keep the scroll area and search field outside this namespace. Only the
// rows lose pointer capture / keyboard focus when the result set changes.
pub(super) fn show(ui: &mut Ui, visit: Option<Id>, draw: impl FnOnce(&mut Ui)) {
    ui.push_id(visit, |ui| {
        if visit.is_none() {
            ui.disable();
        }
        draw(ui);
    });
}

pub(super) fn valid_entry(row: &Value) -> bool {
    !s(row, "path").is_empty() && matches!(s(row, "kind"), "directory" | "file")
}

pub(super) fn chosen(row: Response) -> bool {
    if !row.enabled() || !row.clicked() {
        return false;
    }
    let mouse = row.clicked_by(PointerButton::Primary);
    // Use egui's captured widget ID, not the rect at release: the scroll
    // area may have moved since the initial press even on a normal click.
    // egui treats Enter/Space on a focused row as a click, including
    // repeats. Don't reinterpret a mixed navigation/edit as another open.
    row.ctx.input(|i| {
        let mut key = None;
        for e in &i.raw.events {
            match e {
                Event::Key {
                    pressed: true,
                    key: k @ (Key::Enter | Key::Space),
                    modifiers,
                    repeat: false,
                    ..
                } if !mouse && key.is_none() && modifiers.is_none() => key = Some(*k),
                Event::Key { pressed: true, .. }
                | Event::Paste(_)
                | Event::Cut
                | Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Preedit(_))
                | Event::MouseWheel { .. } => return false,
                Event::Text(s) if key != Some(Key::Space) || s != " " => return false,
                Event::PointerButton { .. } if !mouse => return false,
                _ => {}
            }
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pending() -> Listing {
        Listing {
            scope: FileScope {
                generation: 1,
                access_at_read: 1,
                environment: "env".into(),
                project: "project".into(),
                cwd: "root".into(),
            },
            source: Source::Names,
            serial: 1,
            phase: Phase::Pending,
            visit: None,
        }
    }

    fn more(data: &Value) -> bool {
        pending()
            .complete(data)
            .is_some_and(|list| list.phase == Phase::More)
    }

    #[test]
    fn rows_need_a_continuous_visible_visit_to_the_same_reply() {
        let mut list = pending();
        assert!(list.visit(1, true).is_none());
        let data = json!({"entries":[{"kind":"file","path":"name"}]});
        let mut list = list.complete(&data).unwrap();
        let first = list.visit(2, true).unwrap();
        assert_eq!(list.visit(3, true), Some(first));
        assert!(list.visit(4, false).is_none());
        let second = list.visit(5, true).unwrap();
        assert_ne!(second, first);
        assert_ne!(list.visit(7, true), Some(second));
        let mut next = pending();
        next.serial = 2;
        assert_ne!(next.complete(&data).unwrap().visit(2, true), Some(first));
    }

    #[test]
    fn a_replacement_at_the_same_position_needs_a_new_click() {
        let ctx = egui::Context::default();
        let mut pos = egui::Pos2::ZERO;
        let mut frame = |list: &mut Listing, down: Option<bool>| {
            let events = down.map_or_else(Vec::new, |pressed| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            });
            let mut clicked = false;
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show(ui, list.visit(ctx.cumulative_pass_nr(), true), |ui| {
                            let (rect, row) =
                                ui.allocate_exact_size(egui::vec2(150., 34.), egui::Sense::click());
                            pos = rect.center();
                            clicked |= chosen(row);
                        });
                    });
                },
            );
            clicked
        };
        let result = json!({"entries":[{"kind":"file","path":"demo"}]});
        let mut a = pending().complete(&result).unwrap();
        let mut b = pending().complete(&result).unwrap();
        b.serial += 1;
        assert!(!frame(&mut a, None));
        assert!(!frame(&mut a, Some(true)));
        assert!(!frame(&mut b, Some(false)));
        assert!(!frame(&mut b, Some(true)));
        assert!(frame(&mut b, Some(false)));
    }

    #[test]
    fn file_rows_require_the_correct_reply_shape_and_only_names_can_refine() {
        let files =
            json!({"entries":vec![json!({"kind":"file","path":"example"});LIMIT],"truncated":true});
        let hits = json!({"matches":[{"path":"example","lineNumber":82}],"truncated":true});
        let mut folder = pending();
        folder.source = Source::Folder;
        assert!(folder.complete(&files).unwrap().phase == Phase::Ready);
        let mut content = pending();
        content.source = Source::Contents;
        assert!(content.complete(&hits).unwrap().phase == Phase::Ready);
        let mut content = pending();
        content.source = Source::Contents;
        assert!(content.complete(&files).is_none());
        assert!(pending().complete(&hits).is_none());
    }

    #[test]
    fn filename_limit_is_not_evidence_of_more_matches_by_itself() {
        let entries = (0..LIMIT)
            .map(|i| json!({"kind":"file", "path":format!("f{i}")}))
            .collect::<Vec<_>>();
        let mut response = json!({"entries":entries});
        for value in [Value::Null, json!(false), json!("true"), json!(1)] {
            response["truncated"] = value;
            assert!(!more(&response));
        }
        response["truncated"] = json!(true);
        let list = pending().complete(&response).unwrap();
        assert!(list.phase == Phase::More);
        assert!(list.complete(&response).is_none());
        response["entries"][0]["kind"] = json!("directory");
        assert!(more(&response));
        response["entries"].as_array_mut().unwrap().pop();
        assert!(!more(&response));
    }

    #[test]
    fn filename_hint_is_not_for_content_or_unverified_results() {
        let mut data =
            json!({"entries":vec![json!({"kind":"file","path":"example"});LIMIT],"truncated":true});
        data["matches"] = json!([]);
        assert!(!more(&data));
        data.as_object_mut().unwrap().remove("matches");
        data["error"] = json!("failed");
        assert!(!more(&data));
        data.as_object_mut().unwrap().remove("error");
        data["entries"][0]["path"] = Value::Null;
        assert!(!more(&data));
    }
}
