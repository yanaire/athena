//! The file palette is a separate read-only profile. Neither a search nor
//! cancellation touches the Files panel's directory, document or undo history.
use super::{App, Job, Panel, s, tr};
use crate::theme::{self, Icon};
use egui::{Context, Event, Id, Key, Modifiers, PointerButton, TextEdit};
use serde_json::{Value, json};
use std::collections::HashSet;

mod content;
const LIMIT: usize = 200;

// Both search modes target the same server-authorized workspace. Never
// decode, canonicalize or trim a displayed path into a different target.
fn valid(path: &str) -> bool {
    path.len() <= 4096
        && !path.contains(['\\', ':'])
        && !path
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && path
            .split('/')
            .all(|c| c.trim() == c && !matches!(c, "" | "." | ".."))
}

struct Entry {
    path: String,
    name: usize,
    hit: Option<content::Hit>,
}

fn entries(data: &Value) -> Option<Vec<Entry>> {
    let raw = data["entries"].as_array()?;
    if raw.len() > LIMIT {
        return None;
    }
    let mut seen = HashSet::new();
    raw.iter()
        .map(|row| {
            let path = row["path"].as_str()?;
            if row["kind"] != "file" || !seen.insert(path) || !valid(path) {
                return None;
            }
            let name = path.rfind('/').map_or(0, |slash| slash + 1);
            Some(Entry {
                path: path.to_owned(),
                name,
                hit: None,
            })
        })
        .collect()
}

// Keep only the current view's results, never a cache of previously
// selected files or queries. A new refresh cannot reuse a row's gesture.
enum Results {
    New,
    Loading(u64),
    Ready(u64, Vec<Entry>),
    Failed,
    TooLong,
}

pub(super) struct Page {
    scope: Id,
    content: Option<content::Search>,
    parent: bool,
    field: Id,
    query: String,
    results: Results,
    cursor: usize,
    ready_at: f64,
    seen: Option<u64>,
    // A release or Enter must target the same result set we previously painted.
    painted: Option<u64>,
    press: Option<usize>,
    sequence: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gesture {
    Key(Key),
    Down,
    Up,
    Click,
    Quiet,
    Block,
}

fn gesture(ctx: &Context) -> Gesture {
    ctx.input(|i| {
        if !i.focused || i.modifiers != Modifiers::NONE || !i.raw.dropped_files.is_empty() {
            return Gesture::Block;
        }
        let mut kind = Gesture::Quiet;
        for e in &i.raw.events {
            kind = match e {
                Event::PointerMoved(_)
                | Event::MouseMoved(_)
                | Event::Key { pressed: false, .. } => continue,
                Event::Key {
                    key: key @ (Key::ArrowUp | Key::ArrowDown | Key::Enter | Key::Space),
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } if (!*repeat || matches!(key, Key::ArrowUp | Key::ArrowDown))
                    && *modifiers == Modifiers::NONE
                    && kind == Gesture::Quiet
                    && !i.pointer.any_down() =>
                {
                    Gesture::Key(*key)
                }
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                    ..
                } if *modifiers == Modifiers::NONE => match (kind, *pressed) {
                    (Gesture::Quiet, true) => Gesture::Down,
                    (Gesture::Quiet, false) => Gesture::Up,
                    (Gesture::Down, false) => Gesture::Click,
                    _ => return Gesture::Block,
                },
                _ => return Gesture::Block,
            };
        }
        kind
    })
}

// Only the matched row's text is painted; ranking and the target path
// come from the server. Indices here are original UTF-8 byte ranges.
fn ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let mut raw = query.trim();
    while !raw.is_empty() {
        if let Some(s) = raw.strip_prefix(['@', '/']) {
            raw = s;
        } else if raw.starts_with("../") || raw.starts_with("./") {
            raw = raw.split_once('/').unwrap().1;
        } else if matches!(raw, "." | "..") {
            return vec![];
        } else {
            break;
        }
    }
    let mut needle = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .peekable();
    let mut hits: Vec<std::ops::Range<usize>> = Vec::new();
    for (start, ch) in text.char_indices() {
        if needle.peek().is_none() {
            break;
        }
        let mut hit = false;
        for lower in ch.to_lowercase() {
            if needle.next_if_eq(&lower).is_some() {
                hit = true;
            }
        }
        if hit {
            let end = start + ch.len_utf8();
            if let Some(previous) = hits.last_mut().filter(|r| r.end == start) {
                previous.end = end;
            } else {
                hits.push(start..end);
            }
        }
    }
    if needle.next().is_some() {
        return Vec::new();
    }
    hits
}

pub(super) fn highlight(
    p: &egui::Painter,
    job: &mut egui::text::LayoutJob,
    query: &str,
    size: f32,
) {
    if query.trim().is_empty() {
        return;
    }
    let marks = ranges(&job.text, query);
    if marks.is_empty() {
        return;
    }
    let mut normal = job.sections[0].format.clone();
    normal.color = theme::muted();
    let strong = egui::TextFormat {
        font_id: theme::heading::font(p, size, true),
        color: theme::ink(),
        ..normal.clone()
    };
    let mut pos = 0;
    job.sections.clear();
    for range in marks {
        if pos < range.start {
            job.sections.push(egui::text::LayoutSection {
                leading_space: 0.,
                byte_range: pos..range.start,
                format: normal.clone(),
            });
        }
        pos = range.end;
        job.sections.push(egui::text::LayoutSection {
            leading_space: 0.,
            byte_range: range,
            format: strong.clone(),
        });
    }
    if pos < job.text.len() {
        job.sections.push(egui::text::LayoutSection {
            leading_space: 0.,
            byte_range: pos..job.text.len(),
            format: normal,
        });
    }
}

fn allowed(app: &App, ctx: &Context) -> Option<Id> {
    let visit = app.palette_visit();
    if app.commands.ime_active() && app.commands.files.is_none()
        || app.forge.open()
        || app.composer_covered()
        || app.commands.picker.open()
        || app.commands.find
        || app.commands.new_thread.is_some()
        || app.rename.is_some()
        || app.tools.dirty()
        || app.stash_open
        || app.guest.dialog_open()
        || app.inbox.tag_dialog_open()
        || app.tools.review.dialog_open()
        || app.outputs_sheet_layout(ctx)
        || app.permission_pending()
        || app.awaiting_composer_reply()
        || app.tools.panel == Panel::Device
        || app.tools.panel == Panel::Terminal && app.tools.terminals.focused
        || app.tools.panel == Panel::Browser && app.tools.browser.focused
        || !app.jobs.provider_catalog_ready(visit.clock)
        || [
            Job::Read,
            Job::Save,
            Job::Access,
            Job::MoveThread,
            Job::Handoff,
            Job::Rewind,
            Job::Open,
            Job::NewProject,
            Job::UpdateProject,
            Job::Setup,
            Job::GrantFolder,
            Job::Focus,
        ]
        .iter()
        .any(|job| app.jobs.busy(*job))
        || egui::Popup::is_any_open(ctx)
        || ctx.memory(|m| {
            m.top_modal_layer()
                .is_some_and(|l| l.id != Id::new("command-palette"))
        })
        || !ctx.input(|i| i.focused)
    {
        return None;
    }
    let current = app.command_target()?;
    let project = app.settings.ready_checkout(&current)?;
    if [current.row, &current.detail["thread"]]
        .iter()
        .any(|r| !r["guestShare"].is_null() || !r["handoff"].is_null())
    {
        return None;
    }
    Some(Id::new((
        "palette-files",
        ctx.viewport_id(),
        visit,
        s(project, "workspaceRoot"),
        app.cwd(),
    )))
}

impl Page {
    fn new(scope: Id, ctx: &Context, sequence: u64) -> Self {
        let field = Id::new(("file-picker-field", ctx.viewport_id()));
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field));
        Self {
            scope,
            parent: false,
            content: None,
            field,
            sequence,
            ready_at: 0.,
            seen: None,
            painted: None,
            cursor: 0,
            query: String::new(),
            results: Results::New,
            press: None,
        }
    }

    fn command(&self) -> &'static str {
        if self.content.is_some() {
            "projectSearch.toggle"
        } else {
            "filePicker.toggle"
        }
    }

    fn clear(&self, ctx: &Context) {
        ctx.memory_mut(|m| m.surrender_focus(self.field));
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(self.field));
    }

    fn receive(&mut self, serial: u64, reply: Result<Value, String>) {
        if matches!(self.results,Results::Loading(s) if s==serial) {
            self.results = reply
                .ok()
                .and_then(|data| {
                    if let Some(search) = &mut self.content {
                        search.rows(&data)
                    } else {
                        entries(&data)
                    }
                })
                .map_or(Results::Failed, |v| Results::Ready(serial, v));
        }
    }

    fn render(&mut self, ctx: &Context, project: &str, ime: bool) -> Action {
        let pass = ctx.cumulative_pass_nr();
        let first = self.seen.is_none();
        let continuous = self.seen.replace(pass).and_then(|p| p.checked_add(1)) == Some(pass);
        let mut gesture = if ime || !continuous {
            Gesture::Block
        } else {
            gesture(ctx)
        };
        let mut action = Action::None;
        // Match the original top-anchored list: fewer hits shrink the panel
        // downwards without sliding the field under a held pointer.
        let screen = ctx.content_rect();
        let h = screen.height();
        let top = if screen.width() >= 640. {
            (h * 0.25).min(h * 0.9 - 420.).max(h * 0.10)
        } else {
            (h * 0.04).max(16.)
        };
        let id = Id::new("command-palette");
        let area =
            egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, egui::vec2(0., top));
        let modal = egui::Modal::new(id).area(area).show(ctx, |ui| {
            ui.set_width((screen.width() - 46.).clamp(180., 562.));
            // An unmodified vertical arrow already belongs to the visible
            // results. A single-line TextEdit would also move its caret to the
            // beginning/end, causing the next typed letter to change the prefix.
            if let Gesture::Key(k @ (Key::ArrowUp | Key::ArrowDown))=gesture
                && matches!(&self.results,Results::Ready(serial,rows) if self.painted==Some(*serial) && !rows.is_empty())
                && ui.memory(|m|m.has_focus(self.field))
                && !ui.input_mut(|i|i.consume_key(Modifiers::NONE,k))
            {
                gesture=Gesture::Block;
            }
            let editor=TextEdit::singleline(&mut self.query).id(self.field).return_key(None);
            let (field,changed)=if let Some(search)=&mut self.content{
                ui.horizontal(|ui|{
                    let width=(ui.available_width()-110.).max(40.);
                    let editor=editor.desired_width(width).hint_text(tr("Search project contents…","프로젝트 내용 검색…"));
                    let r=ui.add(editor);
                    let changed=search.options(ui,gesture);
                    (r,changed)
                }).inner
            }else{
                (ui.add(editor.desired_width(f32::INFINITY).hint_text(tr("Search files…","파일 검색…"))),false)
            };
            if first||changed {
                field.request_focus();
            }
            if field.changed() || changed {
                let too_long=if self.content.is_some(){
                    !self.query.trim().is_empty() && self.query.encode_utf16().count()>256
                }else{
                    self.query.trim().encode_utf16().count()>256 || self.query.trim().to_lowercase().chars().count()>256
                };
                self.results = if too_long { Results::TooLong } else { Results::New };
                self.ready_at = ctx.input(|i| i.time) + 0.120;
                self.cursor = 0;
                self.press = None;
                self.painted = None;
            }
            ui.separator();
            ui.add(
                egui::Label::new(egui::RichText::new(project).size(12.).color(theme::muted()))
                    .selectable(false)
                    .truncate(),
            );
            let message = if let Some(search)=&self.content{
                search.status(ui,&self.results,self.query.trim().is_empty());
                ""
            }else{match &self.results {
                Results::New | Results::Loading(_) if self.query.trim().is_empty() => {
                    tr("Indexing workspace files…", "작업 공간 파일을 정리하는 중…")
                }
                Results::New | Results::Loading(_) => {
                    tr("Searching workspace files…", "작업 공간 파일 검색 중…")
                }
                Results::Failed => tr(
                    "Could not search this workspace.",
                    "작업 공간에서 파일을 찾지 못했습니다.",
                ),
                Results::TooLong => tr("Use up to 256 characters.", "256자 이내로 입력해 주세요."),
                Results::Ready(_, items) if items.is_empty() && self.query.trim().is_empty() => {
                    tr("No files found.", "표시할 파일이 없습니다.")
                }
                Results::Ready(_, items) if items.is_empty() => {
                    tr("No matching files.", "일치하는 파일이 없습니다.")
                }
                _ => "",
            }};
            let height = (h * 0.90 - top - if self.content.is_some(){156.}else{130.}).clamp(55.,290.);
            let revision = match &self.results {
                Results::Ready(n, _) => Some(*n),
                _ => None,
            };
            let armed =
                continuous && revision.is_some() && self.painted == revision && !field.changed();
            self.painted = revision;
            let press = self.press.take();
            // Pin to the unscrolled origin. ScrollArea rounds its content
            // after subtracting the offset; adding that offset back can shift
            // the title by an entire pixel at either end of a long list.
            let origin=ui.available_rect_before_wrap().min;
            egui::ScrollArea::vertical()
                .id_salt(("file-results", self.scope, revision))
                .max_height(height)
                .min_scrolled_height(if self.content.is_some(){height}else{55.})
                .auto_shrink([false, self.content.is_none()])
                .show(ui, |ui| {
                    if self.content.is_some() {
                        use egui::emath::GuiRounding;
                        let top=origin.round_to_pixels(ui.pixels_per_point()).round_ui().y;
                        let mut clip=ui.clip_rect();
                        clip.min.y=clip.top().max(top);
                        clip.max.y=clip.bottom().min(top+height);
                        ui.set_clip_rect(clip);
                    }
                    if !message.is_empty() {
                        theme::caption(ui, message);
                        return;
                    }
                    let Results::Ready(serial, items) = &self.results else {
                        return;
                    };
                    let len = items.len();
                    if len == 0 {
                        return;
                    }
                    let previous = self.cursor;
                    if armed && field.has_focus() {
                        match gesture {
                            Gesture::Key(Key::ArrowUp) => {
                                self.cursor = (self.cursor + len - 1) % len
                            }
                            Gesture::Key(Key::ArrowDown) => self.cursor = (self.cursor + 1) % len,
                            _ => {}
                        }
                    }
                    let limit=self.content.as_mut().map_or(len,|search|search.window(self.cursor,len));
                    if self.content.is_some(){ui.spacing_mut().item_spacing.y=0.;}
                    let mut pinned=content::Pinned::default();
                    for (index, item) in items.iter().take(limit).enumerate() {
                        let active = self.cursor == index;
                        let r = ui
                            .scope_builder(
                                egui::UiBuilder::new().id((
                                    "picker-row",
                                    self.scope,
                                    *serial,
                                    index,
                                )),
                                |ui| {
                                    if let Some(hit)=&item.hit {return hit.show(ui,item,active,&mut pinned);}
                                    super::recent::item_row(
                                        ui,
                                        &item.path[item.name..],
                                        &item.path,
                                        active,
                                        Icon::Files,
                                        &self.query,
                                    )
                                },
                            )
                            .inner;
                        let visible = ui.clip_rect().contains(r.rect.center())
                            && (item.hit.is_none() || r.interact_rect.contains(r.rect.center()));
                        let enter = gesture == Gesture::Key(Key::Enter);
                        if active && (!armed || previous != self.cursor || enter && !visible) {
                            if item.hit.is_some() && ui.clip_rect().height()>=content::ROW_HEIGHT*2. {
                                let mut target=r.rect;
                                target.min.y-=content::ROW_HEIGHT;
                                ui.scroll_to_rect(target,None);
                            }else{
                                r.scroll_to_me(None);
                            }
                        }
                        if !armed || !visible || !r.enabled() {
                            continue;
                        }
                        if item.hit.is_some() && gesture==Gesture::Quiet && r.hovered() && ctx.input(|i| !i.pointer.any_down() && i.pointer.delta()!=egui::Vec2::ZERO){
                            self.cursor=index;
                        }
                        let held = r.is_pointer_button_down_on();
                        if held
                            && matches!(
                                (gesture, press),
                                (Gesture::Down, _) | (Gesture::Quiet, Some(_))
                            )
                            && (gesture == Gesture::Down || press == Some(index))
                        {
                            self.press = Some(index);
                            self.cursor = index;
                        }
                        let clicked = r.clicked_by(PointerButton::Primary)
                            && (gesture == Gesture::Click
                                || gesture == Gesture::Up && press == Some(index))
                            && r.interact_pointer_pos()
                                .is_some_and(|p| r.interact_rect.contains(p));
                        if clicked || enter && (active && field.has_focus() || r.has_focus()) {
                            action = Action::Open(index);
                        }
                    }
                    pinned.flush(ui,None);
                    if let Some(search)=&mut self.content{search.more(ui,len);}
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                theme::caption(ui, tr("↑ ↓  Navigate", "↑ ↓  이동"));
                theme::caption(ui, tr("Enter  Open file", "Enter  파일 열기"));
                theme::caption(ui, tr("Esc  Back", "Esc  뒤로"));
            });
        });
        if modal.should_close() {
            return Action::Close;
        }
        if !ime
            && matches!(self.results, Results::New)
            && (self.content.is_none() || !self.query.trim().is_empty())
            && ctx.input(|i| !i.raw.events.iter().any(|e| matches!(e, Event::Ime(_))))
        {
            let remaining = self.ready_at - ctx.input(|i| i.time);
            if remaining <= 0. {
                return Action::Search;
            }
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining.min(0.120)));
        }
        action
    }
}

enum Action {
    None,
    Close,
    Search,
    Open(usize),
}

impl App {
    // A child search returns to the command palette on Escape, whereas
    // invoking the same resolved command closes this overlay entirely.
    pub(super) fn file_picker_keys(&mut self, ctx: &Context) {
        let Some((key, mods, repeat)) = ctx.input(|i| {
            let mut keys = i.events.iter().filter_map(|e| match e {
                Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } => Some((*key, *modifiers, *repeat)),
                _ => None,
            });
            let first = keys.next()?;
            keys.next().is_none().then_some(first)
        }) else {
            return;
        };
        let back = key == Key::Escape && mods == Modifiers::NONE;
        if !back
            && !self
                .shortcut_binding(key, mods, false, ctx.wants_keyboard_input())
                .active
                .is_some_and(|b| {
                    self.commands
                        .files
                        .as_ref()
                        .is_some_and(|page| b["command"] == page.command())
                })
        {
            return;
        }
        ctx.input_mut(|i| i.consume_key(mods, key));
        if repeat || !super::appearance::clean_chord(ctx) {
            return;
        }
        if back {
            if let Some(page) = self.commands.files.take() {
                page.clear(ctx);
                self.commands.auto_focus = true;
                if page.parent {
                    self.commands.highlighted = Some(super::PaletteTarget::Command(page.command()));
                }
            }
        } else {
            self.commands.palette = false;
        }
        ctx.request_repaint();
    }
    pub(super) fn open_file_picker(&mut self, ctx: &Context, parent: bool, command: &str) {
        if self.tools.dirty() {
            self.error = Some(
                tr(
                    "Save your edited file first.",
                    "편집 중인 파일을 먼저 저장해 주세요.",
                )
                .into(),
            );
            return;
        }
        let Some(scope) = allowed(self, ctx) else {
            return;
        };
        let Some(sequence) = self.shell["snapshotSequence"].as_u64() else {
            return;
        };
        let query = parent.then(|| std::mem::take(&mut self.commands.query));
        self.commands
            .open_palette(self.palette_visit(), &self.shell);
        if let Some(previous) = query {
            self.commands.query = previous;
        }
        let mut page = Page::new(scope, ctx, sequence);
        page.parent = parent;
        page.content = (command == "projectSearch.toggle").then(content::Search::default);
        self.commands.files = Some(page);
        ctx.request_repaint();
    }

    pub(crate) fn file_picker_response(&mut self, reply: crate::jobs::Reply) {
        if reply.generation == self.generation
            && self.commands.palette
            && self.archive_visit_active(reply.serial)
            && let Some(page) = &mut self.commands.files
        {
            page.receive(reply.serial, reply.result);
        }
    }

    pub(super) fn file_picker_window(&mut self, ctx: &Context) {
        let owner = allowed(self, ctx);
        let Some(mut page) = self.commands.files.take() else {
            return;
        };
        let current = self.shell["snapshotSequence"].as_u64();
        if !self.commands.palette
            || current < Some(page.sequence)
            || owner != Some(page.scope)
            || self.commands.palette_visit.as_ref() != Some(&self.palette_visit())
        {
            self.commands.palette = false;
            page.clear(ctx);
            return;
        }
        page.sequence = current.unwrap_or(page.sequence);
        // CommandPalette is also used for its input barrier. Do not send
        // stale results back into that parent or into the underlying draft.
        let action = page.render(
            ctx,
            s(self.project_row(), "title"),
            self.commands.ime_active(),
        );
        if matches!(action, Action::Close) {
            self.commands.palette = false;
            page.clear(ctx);
            return;
        }
        if matches!(action, Action::Search | Action::Open(_))
            && allowed(self, ctx) != Some(page.scope)
        {
            self.commands.palette = false;
            page.clear(ctx);
            return;
        }
        match action {
            Action::Search => {
                if let Some(search) = &page.content {
                    self.load(
                        Job::FilePicker,
                        "projects.searchContents",
                        search.request(&self.cwd(), &page.query),
                    );
                } else {
                    self.load(Job::FilePicker,"projects.searchEntries",
                        json!({"cwd":self.cwd(),"query":page.query.trim(),"kind":"file","limit":LIMIT}));
                }
                page.results = Results::Loading(self.jobs.last_issued());
                ctx.request_repaint();
            }
            Action::Open(index) => {
                self.commands.palette = false;
                page.clear(ctx);
                if let Results::Ready(serial, items) = page.results
                    && self.archive_visit_active(serial)
                    && !self.jobs.busy(Job::FilePicker)
                    && let Some(item) = items.get(index)
                {
                    self.open_picked_file(&item.path, item.hit.as_ref().map(|hit| hit.line));
                }
                return;
            }
            Action::None | Action::Close => {}
        }
        self.commands.files = Some(page);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput, Rect, vec2};

    #[test]
    fn names_keep_order_and_relative_spelling_but_never_alias_paths() {
        let success = json!({"entries":[{"kind":"file","path":"lib/한 글.rs"},{"kind":"file","path":"run #2 %.rs"}]});
        let items = entries(&success).unwrap();
        assert_eq!(&items[0].path[items[0].name..], "한 글.rs");
        assert_eq!(items[1].path, "run #2 %.rs");
        for path in [
            "",
            "..",
            "note/../other",
            "/root",
            "C:/file",
            "n\\a",
            ".. /doc",
            "a/",
            "x//y",
            "a/./b",
            "a\nb",
            "a\u{202e}txt",
        ] {
            assert!(entries(&json!({"entries":[{"kind":"file","path":path}]})).is_none());
        }
        assert!(
            entries(&json!({"entries":[{"kind":"file","path":"x"},{"kind":"file","path":"x"}]}))
                .is_none()
        );
        assert!(entries(&json!({"entries":[{"kind":"directory","path":"lib"}]})).is_none());
        assert!(entries(&json!({})).is_none());
        assert!(entries(&json!({"entries":[]})).unwrap().is_empty());
    }

    #[test]
    fn paint_only_fuzzy_matches_do_not_change_the_path_or_result_order() {
        assert_eq!(ranges("TestFlags.tsx", "tsfl"), [0..1, 2..3, 4..6]);
        assert_eq!(
            ranges("src/TestFlags.tsx", "@./t S fL"),
            [4..5, 6..7, 8..10]
        );
        assert_eq!(ranges("src/긴파일.md", "../긴일"), [4..7, 10..13]);
        assert_eq!(ranges("K/K.md", "kk"), [0..1, 2..5]);
        assert!(ranges("src/server.ts", "xyX").is_empty());
        assert!(ranges("README", " ").is_empty());
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
            physical_key: Some(key),
        }
    }
    fn frame(ctx: &Context, page: &mut Page, time: f64, events: Vec<Event>) -> Action {
        let mut action = Action::None;
        let out = ctx.run(
            RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(840., 560.))),
                events,
                ..Default::default()
            },
            |ctx| {
                action = page.render(ctx, "Sample", false);
            },
        );
        assert!(out.platform_output.commands.is_empty());
        action
    }

    #[test]
    fn moving_between_results_does_not_move_a_mid_query_insertion_point() {
        for (q, next) in [("ui", "uXi"), ("자료", "자X료")] {
            let ctx = Context::default();
            let mut page = Page::new(Id::new("A"), &ctx, 7);
            frame(&ctx, &mut page, 0., vec![]);
            frame(&ctx, &mut page, 0.1, vec![Event::Text(q.into())]);
            assert_eq!(page.query, q);
            page.results = Results::Loading(2);
            page.receive(2,Ok(json!({"entries":[{"kind":"file","path":"ui.rs"},{"kind":"file","path":"ui.md"}]})));
            frame(&ctx, &mut page, 0.2, vec![]);
            frame(&ctx, &mut page, 0.3, vec![key(Key::ArrowLeft, true)]);
            frame(&ctx, &mut page, 0.4, vec![key(Key::ArrowLeft, false)]);
            let caret = || {
                TextEdit::load_state(&ctx, Id::new(("file-picker-field", ctx.viewport_id())))
                    .unwrap()
                    .cursor
                    .char_range()
                    .unwrap()
            };
            let before = caret();
            assert_eq!(before.primary.index, 1);
            for (n, (k, down, index)) in [
                (Key::ArrowUp, true, 1),
                (Key::ArrowUp, true, 0),
                (Key::ArrowUp, false, 0),
                (Key::ArrowDown, true, 1),
                (Key::ArrowDown, false, 1),
            ]
            .into_iter()
            .enumerate()
            {
                assert!(matches!(
                    frame(&ctx, &mut page, 0.5 + 0.1 * n as f64, vec![key(k, down)]),
                    Action::None
                ));
                assert_eq!(page.cursor, index);
                assert_eq!(caret(), before);
            }
            frame(&ctx, &mut page, 1.1, vec![Event::Text("X".into())]);
            assert_eq!(page.query, next);
            assert!(matches!(page.results, Results::New));
            assert_eq!(page.cursor, 0);
        }
    }

    #[test]
    fn new_text_waits_for_quiet_and_stale_or_missing_answers_cannot_select() {
        let c = Context::default();
        let mut page = Page::new(Id::new("A"), &c, 4);
        assert!(matches!(frame(&c, &mut page, 0., vec![]), Action::Search));
        page.results = Results::Loading(1);
        assert!(matches!(frame(&c, &mut page, 0.1, vec![]), Action::None));
        assert!(matches!(
            frame(&c, &mut page, 0.2, vec![Event::Paste("doc".into())]),
            Action::None
        ));
        page.receive(1, Ok(json!({"entries":[{"kind":"file","path":"old"}]})));
        assert!(matches!(
            frame(&c, &mut page, 0.31, vec![key(Key::Enter, true)]),
            Action::None
        ));
        assert!(matches!(
            frame(&c, &mut page, 0.33, vec![key(Key::Enter, false)]),
            Action::Search
        ));
        page.results = Results::Loading(2);
        page.receive(1, Err("superseded".into()));
        assert!(matches!(page.results, Results::Loading(2)));
        page.receive(2, Err("failed".into()));
        assert!(matches!(page.results, Results::Failed));
        assert!(matches!(
            frame(&c, &mut page, 0.53, vec![key(Key::Enter, true)]),
            Action::None
        ));
        page.clear(&c);
        assert!(TextEdit::load_state(&c, page.field).is_none());
    }

    #[test]
    fn opening_requires_an_already_drawn_choice_and_a_single_press() {
        let c = Context::default();
        let mut page = Page::new(Id::new("A"), &c, 1);
        frame(&c, &mut page, 0., vec![]);
        page.results = Results::Loading(4);
        page.receive(
            4,
            Ok(json!({"entries":[{"kind":"file","path":"one"},{"kind":"file","path":"two"}]})),
        );
        assert!(matches!(
            frame(&c, &mut page, 0.06, vec![key(Key::Enter, true)]),
            Action::None
        ));
        frame(&c, &mut page, 0.12, vec![key(Key::Enter, false)]);
        frame(&c, &mut page, 0.18, vec![key(Key::ArrowUp, true)]);
        assert_eq!(page.cursor, 1);
        frame(&c, &mut page, 0.24, vec![key(Key::ArrowUp, false)]);
        assert!(matches!(
            frame(&c, &mut page, 0.3, vec![key(Key::Enter, true)]),
            Action::Open(1)
        ));
        assert!(matches!(
            frame(&c, &mut page, 0.36, vec![key(Key::Enter, true)]),
            Action::None
        ));
        frame(&c, &mut page, 0.42, vec![key(Key::Enter, false)]);
        assert!(matches!(
            frame(
                &c,
                &mut page,
                0.48,
                vec![key(Key::ArrowDown, true), key(Key::Enter, true)]
            ),
            Action::None
        ));
    }
}
