use super::*;
use crate::app::id;
use crate::locale::tr;
use egui::{Color32, Event, FontId, Key, Modifiers, Rect, Sense, StrokeKind};
use std::collections::BTreeMap;
use vt100::{Color, Parser};

mod context;
mod selection;

#[derive(Default)]
pub struct Terminals {
    panes: BTreeMap<String, Pane>,
    selection: selection::Selection,
    active: String,
    secondary: Option<String>,
    columns: bool,
    focus: bool,
    opened: bool,
    pub focused: bool,
    start_command: Option<(String, String)>,
}

struct Pane {
    state: Value,
    parser: Parser,
    preedit: String,
    selection: Option<((u16, u16), (u16, u16))>,
    pixels: f32,
    last_size: (u16, u16),
}

#[derive(Default)]
struct Output {
    write: String,
    resize: Option<(u16, u16)>,
    selected: bool,
    focus: bool,
}

const BG: Color32 = Color32::from_rgb(24, 27, 36);
const FG: Color32 = Color32::from_rgb(219, 225, 239);

#[path = "../../common/ansi.rs"]
mod palette;
fn ansi(color: Color, default: Color32) -> Color32 {
    let (r, g, b) = palette::rgb(color, (default.r(), default.g(), default.b()));
    Color32::from_rgb(r, g, b)
}

fn keystroke(key: Key, mods: Modifiers, application: bool) -> Option<String> {
    if mods.mac_cmd {
        return None;
    }
    let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let escaped = if application { "\x1bO" } else { "\x1b[" };
    let cursor = |code| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{code}")
        } else {
            format!("{escaped}{code}")
        }
    };
    if mods.ctrl {
        let name = key.name().as_bytes();
        if name.len() == 1 && name[0].is_ascii_alphabetic() {
            return Some(char::from(name[0].to_ascii_uppercase() - 64).to_string());
        }
        if key == Key::Space {
            return Some("\0".to_owned());
        }
    }
    Some(match key {
        Key::ArrowUp => cursor('A'),
        Key::ArrowDown => cursor('B'),
        Key::ArrowRight => cursor('C'),
        Key::ArrowLeft => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => "\x1b[2~".into(),
        Key::Delete => "\x1b[3~".into(),
        Key::PageUp => "\x1b[5~".into(),
        Key::PageDown => "\x1b[6~".into(),
        Key::Backspace => if mods.alt { "\x1b\x7f" } else { "\x7f" }.into(),
        Key::Tab => if mods.shift { "\x1b[Z" } else { "\t" }.into(),
        Key::Enter => "\r".into(),
        Key::Escape => "\x1b".into(),
        Key::F1 => "\x1bOP".into(),
        Key::F2 => "\x1bOQ".into(),
        Key::F3 => "\x1bOR".into(),
        Key::F4 => "\x1bOS".into(),
        Key::F5 => "\x1b[15~".into(),
        Key::F6 => "\x1b[17~".into(),
        Key::F7 => "\x1b[18~".into(),
        Key::F8 => "\x1b[19~".into(),
        Key::F9 => "\x1b[20~".into(),
        Key::F10 => "\x1b[21~".into(),
        Key::F11 => "\x1b[23~".into(),
        Key::F12 => "\x1b[24~".into(),
        _ => return None,
    })
}

fn paste(text: &str, bracketed: bool) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace(['\0', '\x1b'], "");
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text.replace('\n', "\r")
    }
}

impl Pane {
    fn create(height: u16, width: u16) -> Self {
        Self {
            state: Value::Null,
            parser: Parser::new(height, width, 4096),
            selection: None,
            preedit: String::new(),
            pixels: 0.,
            last_size: (height, width),
        }
    }

    fn ingest(&mut self, mut data: Value) {
        let width = data["cols"].as_u64().unwrap_or(80).clamp(1, 1000) as u16;
        let height = data["rows"].as_u64().unwrap_or(24).clamp(1, 500) as u16;
        if data["reset"] == true {
            *self = Self::create(height, width);
        } else if self.parser.screen().size() != (height, width) {
            self.parser.screen_mut().set_size(height, width);
            self.last_size = (height, width);
        }
        self.parser.process(s(&data, "delta").as_bytes());
        data["delta"] = Value::Null;
        self.state = data;
    }

    fn selected_text(&self) -> String {
        if let Some((start, end)) = self.selection {
            let (a, b) = start.min(end);
            let (c, d) = start.max(end);
            self.parser.screen().contents_between(a, b, c, d + 1)
        } else {
            self.parser.screen().contents()
        }
    }

    fn paint(
        &mut self,
        ui: &mut Ui,
        height: f32,
        autofocus: bool,
        font_size: f32,
        visit: Option<egui::Id>,
    ) -> Output {
        let mut out = Output::default();
        let running = self.state["status"] == "running";
        let font = FontId::monospace(font_size);
        let width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M')).ceil();
        let line = ui.fonts_mut(|fonts| fonts.row_height(&font)).ceil() + 2.;
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width().max(40.), height.max(60.)),
            Sense::click_and_drag(),
        );
        let canvas = rect.shrink(9.);
        let cols = (canvas.width() / width).floor().clamp(5., 400.) as u16;
        let rows = (canvas.height() / line).floor().clamp(2., 200.) as u16;
        if running && self.last_size != (rows, cols) {
            out.resize = Some((rows, cols));
            self.last_size = (rows, cols);
            self.parser.screen_mut().set_size(rows, cols);
        }
        let mut popup = egui::Popup::context_menu(&response);
        let captured = if let Some(visit) = visit {
            popup = popup.id(response.id.with(visit));
            context::captures(&response, popup.get_id())
        } else {
            false
        };
        if (!captured && response.clicked()) || response.drag_started() || autofocus {
            response.request_focus();
            self.selection = None;
            out.selected = true;
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            self.pixels += ui.input(|i| i.smooth_scroll_delta.y);
            let count = (self.pixels / line) as i32;
            if count != 0 {
                self.pixels -= count as f32 * line;
                let offset = self
                    .parser
                    .screen()
                    .scrollback()
                    .saturating_add_signed(count as isize);
                self.parser.screen_mut().set_scrollback(offset);
            }
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let to_index = |pos: egui::Pos2| {
                (
                    ((pos.y - canvas.top()) / line)
                        .max(0.)
                        .min((rows - 1) as f32) as u16,
                    ((pos.x - canvas.left()) / width)
                        .max(0.)
                        .min((cols - 1) as f32) as u16,
                )
            };
            let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
            self.selection = Some((to_index(start), to_index(pos)));
        }
        if response.has_focus() {
            out.focus = true;
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        tab: !captured,
                        horizontal_arrows: !captured,
                        vertical_arrows: !captured,
                        escape: !captured,
                    },
                )
            });
            let app_cursor = self.parser.screen().application_cursor();
            let bracketed = self.parser.screen().bracketed_paste();
            {
                let events = ui.input(|i| i.events.clone());
                for event in &events {
                    if captured {
                        if matches!(
                            event,
                            Event::Ime(egui::ImeEvent::Disabled | egui::ImeEvent::Commit(_))
                        ) {
                            self.preedit.clear();
                        }
                        continue;
                    }
                    match event {
                        Event::Copy => {
                            ui.ctx().copy_text(self.selected_text());
                        }
                        Event::Cut => out.write.push('\u{18}'),
                        Event::Paste(text) => out.write.push_str(&paste(text, bracketed)),
                        Event::Text(text) if self.preedit.is_empty() => out.write.push_str(text),
                        Event::Ime(egui::ImeEvent::Commit(text)) => {
                            self.preedit.clear();
                            out.write.push_str(text);
                        }
                        Event::Ime(egui::ImeEvent::Preedit(text)) => self.preedit.clone_from(text),
                        Event::Ime(egui::ImeEvent::Disabled) => self.preedit.clear(),
                        Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } if self.preedit.is_empty() => {
                            if let Some(encoded) = keystroke(*key, *modifiers, app_cursor) {
                                out.write.push_str(&encoded);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if !running {
                out.write.clear();
            }
            if !out.write.is_empty() {
                self.parser.screen_mut().set_scrollback(0);
                self.selection = None;
            }
        }
        let screen = self.parser.screen();
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        p.rect_filled(rect, 7, BG);
        if out.focus {
            p.rect_stroke(rect, 7, Stroke::new(1_f32, accent()), StrokeKind::Inside);
        }
        let pos = |y: u16, x: u16| canvas.min + vec2(f32::from(x) * width, f32::from(y) * line);
        let (cy, cx) = screen.cursor_position();
        for y in 0..rows {
            for x in 0..cols {
                let Some(cell) = screen.cell(y, x) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut color = ansi(cell.fgcolor(), FG);
                let mut bg = ansi(cell.bgcolor(), BG);
                if cell.inverse() {
                    std::mem::swap(&mut color, &mut bg);
                }
                if cell.dim() {
                    color = color.gamma_multiply(0.72);
                }
                if cell.bold() {
                    color = color.gamma_multiply(1.22);
                }
                if let Some((a, b)) = self.selection
                    && (a.min(b)..=a.max(b)).contains(&(y, x))
                {
                    bg = Color32::from_rgb(60, 81, 121);
                }
                let area = Rect::from_min_size(
                    pos(y, x),
                    vec2(width * if cell.is_wide() { 2. } else { 1. }, line),
                );
                if bg != BG {
                    p.rect_filled(area, 0, bg);
                }
                if !cell.contents().is_empty() {
                    p.text(
                        area.left_center(),
                        egui::Align2::LEFT_CENTER,
                        cell.contents(),
                        font.clone(),
                        color,
                    );
                }
                if cell.underline() {
                    p.line_segment(
                        [area.left_bottom(), area.right_bottom()],
                        Stroke::new(1_f32, color),
                    );
                }
            }
        }
        if running && screen.scrollback() == 0 && !screen.hide_cursor() {
            let cursor = Rect::from_min_size(pos(cy, cx.min(cols - 1)), vec2(width, line));
            if out.focus {
                ui.output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        rect,
                        cursor_rect: cursor,
                    })
                });
                if self.preedit.is_empty() {
                    p.rect_filled(cursor, 0, Color32::from_white_alpha(126));
                } else {
                    p.text(
                        cursor.min,
                        egui::Align2::LEFT_TOP,
                        &self.preedit,
                        font,
                        Color32::LIGHT_BLUE,
                    );
                }
            } else {
                p.rect_stroke(cursor, 0, Stroke::new(1_f32, FG), StrokeKind::Inside);
            }
        }
        popup.show(|ui| {
            if ui.button(tr("Copy", "복사")).clicked() {
                ui.ctx().copy_text(self.selected_text());
                ui.close();
            }
            if ui.button(tr("Paste", "붙여넣기")).clicked() {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.close();
            }
            if visit.is_some() && context::jump(ui) {
                if self.parser.screen().scrollback() > 0 {
                    self.parser.screen_mut().set_scrollback(0);
                    self.pixels = 0.;
                    self.selection = None;
                    ui.ctx().request_repaint();
                }
                ui.close();
            }
        });
        out
    }
}

impl App {
    pub(super) fn read_terminal(&mut self) {
        if self.jobs.busy(Job::PtyRead) {
            return;
        }
        let mut cursors = json!({});
        for (key, pane) in &self.tools.terminals.panes {
            cursors[key] =
                json!({"offset":pane.state["offset"],"generation":pane.state["generation"]});
        }
        self.load(
            Job::PtyRead,
            "desktop.terminals",
            json!({"threadId":self.thread,"cursors":cursors}),
        );
    }

    pub(super) fn terminal_received(&mut self, data: Value) {
        let list = rows(&data, "terminals");
        self.terminal_choices_received(list);
        let terms = &mut self.tools.terminals;
        terms
            .panes
            .retain(|key, _| list.iter().any(|entry| entry["terminalId"] == *key));
        for data in list {
            let key = s(data, "terminalId").to_owned();
            terms
                .panes
                .entry(key)
                .or_insert_with(|| Pane::create(24, 80))
                .ingest(data.clone());
        }
        if !terms.panes.contains_key(&terms.active) && !self.jobs.busy(Job::PtyOpen) {
            terms.active = terms.panes.keys().next().cloned().unwrap_or_default();
            terms.selection.chosen = false;
        }
        if terms
            .secondary
            .as_ref()
            .is_some_and(|key| !terms.panes.contains_key(key) || *key == terms.active)
        {
            terms.secondary = None;
        }
        if let Some((key, _)) = &terms.start_command
            && terms.panes.contains_key(key)
        {
            let (key, command) = terms.start_command.take().unwrap();
            self.terminal_write(&key, command);
        }
        if self.tools.terminals.panes.is_empty()
            && !self.tools.terminals.opened
            && self.tools.panel == Panel::Terminal
        {
            self.new_terminal(None, None);
            self.tools.terminals.selection.chosen = false;
        }
        self.tools.terminals.opened = true;
    }

    pub fn new_terminal(&mut self, split: Option<bool>, command: Option<String>) {
        if self.jobs.busy(Job::PtyOpen) {
            return;
        }
        let cwd = self.cwd();
        if cwd.is_empty() {
            return;
        }
        self.begin_terminal_visit(false);
        let terms = &mut self.tools.terminals;
        terms.selection.chosen = true;
        let key = if terms.active.is_empty() && terms.panes.is_empty() {
            "term-1".to_string()
        } else {
            format!("term-{}", id())
        };
        if let Some(horizontal) = split
            && !terms.active.is_empty()
        {
            terms.columns = horizontal;
            terms.secondary = Some(terms.active.clone());
        } else {
            terms.secondary = None;
        }
        terms.active = key.clone();
        terms.opened = true;
        terms.focus = true;
        terms.start_command = command.map(|cmd| (key.clone(), format!("{cmd}\r")));
        self.tools.panel = Panel::Terminal;
        self.load(
            Job::PtyOpen,
            "terminal.open",
            json!({"threadId":self.thread,"terminalId":key,
            "cwd":cwd,"worktreePath":self.detail["thread"]["worktreePath"],"cols":80,"rows":32}),
        );
    }

    pub fn terminal_cycle(&mut self, delta: isize) {
        let terms = &mut self.tools.terminals;
        let ids: Vec<_> = terms.panes.keys().cloned().collect();
        if ids.is_empty() {
            return;
        }
        let index = ids
            .iter()
            .position(|k| k == &terms.active)
            .unwrap_or_default() as isize;
        terms.active = ids[(index + delta).rem_euclid(ids.len() as isize) as usize].clone();
        terms.selection.chosen = true;
        terms.secondary = None;
        terms.focus = true;
    }

    pub fn close_terminal(&mut self) {
        let term = &self.tools.terminals.active;
        if !term.is_empty() {
            self.load(
                Job::PtyClose,
                "terminal.close",
                json!({"threadId":self.thread,"terminalId":term}),
            );
        }
    }

    fn terminal_write(&mut self, tid: &str, bytes: String) {
        if bytes.is_empty() {
            return;
        }
        let pid = self
            .tools
            .terminals
            .panes
            .get(tid)
            .and_then(|p| p.state["pid"].as_u64());
        let mut rest = bytes.as_str();
        while !rest.is_empty() {
            let chunk = rest.floor_char_boundary(rest.len().min(32768));
            self.load(Job::PtyWrite,"terminal.write",json!({"threadId":self.thread,"terminalId":tid,"data":&rest[..chunk],"expectedPid":pid}));
            rest = &rest[chunk..];
        }
    }

    fn tty_view(&mut self, ui: &mut Ui, key: &str, height: f32) {
        let terms = &mut self.tools.terminals;
        let Some(pane) = terms.panes.get_mut(key) else {
            ui.spinner();
            return;
        };
        let focus = terms.active == key && terms.focus;
        if focus {
            terms.focus = false;
        }
        let visit = egui::Id::new((
            "tty-menu",
            self.generation,
            &self.thread,
            key,
            &terms.active,
            &terms.secondary,
            s(&pane.state, "generation"),
        ));
        let result = ui
            .push_id(key, |ui| {
                pane.paint(
                    ui,
                    height,
                    focus,
                    self.settings.prefs.terminal_font,
                    Some(visit),
                )
            })
            .inner;
        terms.focused |= result.focus;
        if result.selected && terms.active != key {
            terms.selection.chosen = true;
            terms.secondary = Some(std::mem::replace(&mut terms.active, key.to_owned()));
        }
        if let Some((rows, cols)) = result.resize {
            self.load(
                Job::PtyResize,
                "terminal.resize",
                json!({"threadId":self.thread,"terminalId":key,"cols":cols,"rows":rows}),
            );
        }
        self.terminal_write(key, result.write);
    }

    pub(super) fn terminal(&mut self, ui: &mut Ui) {
        if !self.jobs.busy(Job::PtyRead) && self.jobs.terminal_changed() {
            self.read_terminal();
        }
        self.tools.terminals.focused = false;
        let mut active = self.tools.terminals.active.clone();
        let tabs: Vec<_> = self
            .tools
            .terminals
            .panes
            .iter()
            .enumerate()
            .map(|(i, (k, p))| (k.clone(), format!("{} {}", i + 1, s(&p.state, "label"))))
            .collect();
        if tabs.is_empty() {
            if self.jobs.busy(Job::PtyRead) || self.jobs.busy(Job::PtyOpen) {
                ui.spinner();
            } else if primary(ui, Icon::Terminal, tr("Start Terminal", "터미널 시작")).clicked()
            {
                self.new_terminal(None, None);
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("terminal-tabs")
                .width(105.)
                .selected_text(
                    tabs.iter()
                        .find(|(k, _)| k == &active)
                        .map(|(_, n)| n.as_str())
                        .unwrap_or(tr("Terminal", "터미널")),
                )
                .show_ui(ui, |ui| {
                    for (key, name) in &tabs {
                        ui.selectable_value(&mut active, key.clone(), name);
                    }
                });
            if active != self.tools.terminals.active {
                self.tools.terminals.active.clone_from(&active);
                self.tools.terminals.selection.chosen = true;
                self.tools.terminals.secondary = None;
                self.tools.terminals.focus = true;
            }
            if button(ui, Icon::Plus, "", false)
                .on_hover_text(tr("New Terminal", "새 터미널"))
                .clicked()
            {
                self.new_terminal(None, None);
            }
            if ui.small_button(tr("Split", "분할")).clicked() {
                if self.tools.terminals.secondary.is_some() {
                    self.tools.terminals.secondary = None;
                } else {
                    self.new_terminal(Some(ui.available_width() > 360.), None);
                }
            }
            ui.menu_button(tr("Tools", "도구"), |ui| {
                if ui.button(tr("Next Terminal", "다음 터미널")).clicked() {
                    self.terminal_cycle(1);
                    ui.close();
                }
                if ui
                    .button(tr("Split Terminal Horizontally", "좌우 분할"))
                    .clicked()
                {
                    self.new_terminal(Some(true), None);
                    ui.close();
                }
                if ui
                    .button(tr("Split Terminal Vertically", "상하 분할"))
                    .clicked()
                {
                    self.new_terminal(Some(false), None);
                    ui.close();
                }
                if ui.button("Ctrl+C").clicked() {
                    self.terminal_write(&active, "\u{03}".into());
                    ui.close();
                }
                if ui.button(tr("Clear Screen", "화면 지우기")).clicked() {
                    self.load(
                        Job::PtyResize,
                        "terminal.clear",
                        json!({"threadId":self.thread,"terminalId":active}),
                    );
                    ui.close();
                }
                if ui.button(tr("Copy Screen", "화면 복사")).clicked()
                    && let Some(pane) = self.tools.terminals.panes.get(&active)
                {
                    ui.ctx().copy_text(pane.selected_text());
                    ui.close();
                }
                if ui.button(tr("Close Terminal", "터미널 종료")).clicked() {
                    self.close_terminal();
                    ui.close();
                }
            });
        });
        if self
            .tools
            .terminals
            .panes
            .get(&active)
            .is_some_and(|p| p.state["status"] != "running")
        {
            ui.horizontal(|ui| {
                caption(
                    ui,
                    tr("The process has exited.", "프로세스가 종료됐습니다."),
                );
                if ui.small_button(tr("Restart", "다시 시작")).clicked() {
                    self.load(
                        Job::PtyOpen,
                        "terminal.open",
                        json!({"threadId":self.thread,"terminalId":active,"cwd":self.cwd()}),
                    );
                }
            });
        }
        let height = ui.available_height();
        if let Some(other) = self.tools.terminals.secondary.clone() {
            if self.tools.terminals.columns {
                ui.columns(2, |uis| {
                    self.tty_view(&mut uis[0], &active, height);
                    self.tty_view(&mut uis[1], &other, height);
                });
            } else {
                let half = (height - 8.) / 2.;
                self.tty_view(ui, &active, half);
                self.tty_view(ui, &other, half);
            }
        } else {
            self.tty_view(ui, &active, height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_and_replay() {
        assert_eq!(
            keystroke(Key::C, Modifiers::CTRL, false).as_deref(),
            Some("\u{3}")
        );
        assert_eq!(
            keystroke(Key::ArrowUp, Modifiers::NONE, true).as_deref(),
            Some("\x1bOA")
        );
        assert_eq!(paste("a\r\nb\x1b", true), "\x1b[200~a\nb\x1b[201~");
        let mut pane = Pane::create(20, 40);
        pane.ingest(json!({"reset":true,"delta":"\u{1b}[31m한글"}));
        pane.ingest(json!({"reset":false,"delta":" text"}));
        assert_eq!(pane.parser.screen().contents(), "한글 text");
        assert_eq!(
            pane.parser.screen().cell(0, 0).unwrap().fgcolor(),
            Color::Idx(1)
        );
        pane.ingest(json!({"reset":true,"delta":"new"}));
        assert_eq!(pane.parser.screen().contents(), "new");
    }
}

/// Sign-in terminals reuse the PTY renderer. ACP sends a rolling window whose
/// offsets count UTF-16 units, so split Unicode characters are never replayed.
#[derive(Default)]
pub(crate) struct LoginTerminal {
    pane: Option<Pane>,
    received: usize,
    input: String,
    size: Option<(u16, u16)>,
}
impl Drop for LoginTerminal {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.input.zeroize();
    }
}
impl LoginTerminal {
    pub(crate) fn show(&mut self, ui: &mut Ui, form: &Value, busy: bool) -> Option<Value> {
        let printed = s(form, "output");
        let start = form["outputOffset"].as_u64().unwrap_or_default() as usize;
        let end = start + printed.encode_utf16().count();
        let focus = self.pane.is_none();
        if self.received < start || self.received > end {
            self.pane = None;
            self.received = start;
        }
        let pane = self.pane.get_or_insert_with(|| Pane::create(24, 80));
        pane.state = json!({"status":"running"});
        if self.received < end {
            let new: Vec<_> = printed.encode_utf16().skip(self.received - start).collect();
            pane.parser
                .process(String::from_utf16_lossy(&new).as_bytes());
            self.received = end;
        }
        let output = pane.paint(ui, 234., focus, 12., None);
        self.size = output.resize.or(self.size);
        if self.input.len() + output.write.len() <= 65536 {
            self.input.push_str(&output.write);
        }
        if busy || self.input.is_empty() && self.size.is_none() {
            return None;
        }
        let chunk = self.input.floor_char_boundary(self.input.len().min(4096));
        let mut event =
            json!({"type":"terminal","data":self.input.drain(..chunk).collect::<String>()});
        if let Some((rows, cols)) = self.size.take() {
            event["size"] = json!({"cols":cols,"rows":rows});
        }
        Some(event)
    }
}
