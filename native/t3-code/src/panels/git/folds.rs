//! Presentation only. The native preview uses --no-renames and lists numstat
//! rows in patch order. Don't guess a path or silently hide an unmatched line.
use super::*;
use egui::{Button, Event, Id, Key, PointerButton, UiBuilder};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

#[derive(Default)]
pub(super) struct Folds(Vec<(Id, HashMap<Id, bool>)>);

struct File<'a> {
    path: &'a str,
    key: Id,
    lines: Range<usize>,
    added: u64,
    removed: u64,
}

pub(super) fn scope(app: &App) -> Option<Id> {
    let r = &app.tools.review;
    let data = &app.tools.diff;
    let [source] = rows(data, "sources") else {
        return None;
    };
    let env = s(&app.config["environment"], "environmentId");
    let cwd = s(data, "cwd");
    let kind = s(source, "kind");
    if !r.file.is_empty()
        || [env, &app.project, &app.thread, cwd]
            .iter()
            .any(|s| s.trim().is_empty())
        || cwd != app.diff_root()
        || data.get("incomplete").is_some_and(|v| v != false)
        || source["truncated"] != false
        || source["patchesDeferred"] != false
        || !s(source, "diff").ends_with('\n')
        || !match (r.tab, kind) {
            (0, "working-tree") | (1, "branch-range") => true,
            (2, "commit") => !r.selected_sha.is_empty() && source["headRef"] == r.selected_sha,
            _ => false,
        }
    {
        return None;
    }
    Some(Id::new((
        "change-folds",
        app.generation,
        env,
        &app.project,
        &app.thread,
        cwd,
        kind,
        s(source, "baseRef"),
        &r.selected_sha,
        r.whitespace,
    )))
}

fn sections<'a>(files: &'a [Value], lines: &[&str]) -> Option<Vec<File<'a>>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut start = 0;
    for f in files {
        let path = s(f, "path");
        if path.trim().is_empty()
            || path.contains(['\\', '"', '\u{fffd}'])
            || path.chars().any(char::is_control)
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            || path.contains(" b/")
            || !f["previousPath"].is_null()
            || !seen.insert(path)
        {
            return None;
        }
        let header = lines.get(start)?.strip_prefix("diff --git a/")?;
        if header.strip_prefix(path)?.strip_prefix(" b/")? != path {
            return None;
        }
        let rest = &lines[start + 1..];
        let n = rest
            .iter()
            .position(|s| s.starts_with("diff --git "))
            .unwrap_or(rest.len());
        let added = f["additions"].as_u64()?;
        let removed = f["deletions"].as_u64()?;
        if !patch::valid(&rest[..n], path, s(f, "changeType"), added, removed) {
            return None;
        }
        let end = start + 1 + n;
        out.push(File {
            path,
            key: Id::new(path),
            lines: start..end,
            added,
            removed,
        });
        start = end;
    }
    (start == lines.len() && !out.is_empty()).then_some(out)
}

mod filter;
pub(super) use filter::test_file;
pub(super) mod patch;

fn toggle(ui: &mut Ui, key: Id, button: Button<'_>, hint: &str) -> bool {
    let r = ui
        .scope_builder(UiBuilder::new().id(key), |ui| ui.add(button))
        .inner
        .on_hover_text(hint);
    if !r.clicked()
        || !r.enabled()
        || !ui.is_rect_visible(r.rect)
        || r.clicked_by(PointerButton::Primary)
            && !r
                .interact_pointer_pos()
                .is_some_and(|p| r.interact_rect.contains(p))
    {
        return false;
    }
    // One press/release or one keyboard activation, not a repeated or mixed gesture.
    ui.input(|i| {
        let mut activations = 0;
        let mut down = 0;
        for e in &i.raw.events {
            match e {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } => down += 1,
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                }
                | Event::Key {
                    key: Key::Enter | Key::Space,
                    pressed: true,
                    repeat: false,
                    ..
                } => activations += 1,
                Event::Key { pressed: true, .. }
                | Event::PointerButton { .. }
                | Event::MouseWheel { .. }
                | Event::Ime(_)
                | Event::WindowFocused(false) => return false,
                _ => {}
            }
        }
        down <= 1 && activations <= 1 && (down == 0 || r.clicked_by(PointerButton::Primary))
    })
}

impl Folds {
    // Record a snapshot only on a deliberate toggle. Seen but untouched scopes
    // follow Appearance. New paths also follow it until the next manual fold.
    // Never store, fingerprint or re-fetch file text.
    fn choices(&mut self, scope: Id, files: &[File<'_>]) -> &mut HashMap<Id, bool> {
        let index = self.0.iter().position(|e| e.0 == scope);
        let mut old = index.map(|i| self.0.remove(i).1).unwrap_or_default();
        if !old.is_empty() {
            let known: HashSet<_> = files.iter().map(|f| f.key).collect();
            old.retain(|id, _| known.contains(id));
        }
        // Recency is ascending. Make room by evicting the oldest view,
        // not the one the user just left.
        if self.0.len() >= 8 {
            self.0.remove(0);
        }
        self.0.push((scope, old));
        &mut self.0.last_mut().unwrap().1
    }

    fn expanded(choices: &HashMap<Id, bool>, files: &[File<'_>], collapsed: bool) -> HashSet<Id> {
        files
            .iter()
            .filter(|f| choices.get(&f.key).copied().unwrap_or(!collapsed))
            .map(|f| f.key)
            .collect()
    }

    fn remember(choices: &mut HashMap<Id, bool>, files: &[File<'_>], open: &HashSet<Id>) {
        // Keep prior choices for hidden tests. choices() already removes
        // paths no longer present in the full metadata.
        choices.extend(files.iter().map(|f| (f.key, open.contains(&f.key))));
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        scope: Id,
        metadata: &[Value],
        lines: &[&str],
        height: f32,
        prefs: &mut crate::settings::Preferences,
    ) -> bool {
        // egui's scroll viewport won't shrink below 64 pt. Keep the raw
        // view rather than pushing its last lines below the panel clip.
        let room = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let row = ui
            .text_style_height(&egui::TextStyle::Button)
            .max(ui.spacing().interact_size.y)
            .ceil();
        if room.height()
            < 64. + row + ui.spacing().item_spacing.y + ui.spacing().scroll.allocated_width()
        {
            return false;
        }
        let Some(mut files) = sections(metadata, lines) else {
            return false;
        };
        let tests = files.iter().filter(|f| test_file(f.path)).count();
        let hide = prefs.diff_hide_test_files;
        let reset_filter = if tests > 0 {
            // If the filter would obscure its own reset action, retain the
            // existing full raw view instead of concealing any file.
            if room.height()
                < 64.
                    + 2. * (row + ui.spacing().item_spacing.y)
                    + ui.spacing().scroll.allocated_width()
            {
                return false;
            }
            let label = if hide {
                message!("Show tests ({tests} hidden)", "숨긴 테스트 {tests}개 표시")
            } else {
                message!("Hide test files ({tests})", "테스트 파일 {tests}개 숨기기")
            };
            let tooltip = if hide {
                tr(
                    "Restore test files and mocks. Copy includes all files.",
                    "테스트와 모의 파일을 다시 표시합니다. 복사에는 모든 파일이 포함됩니다.",
                )
            } else {
                tr(
                    "Hide tests and mocks in this view only. Copy includes all files.",
                    "테스트와 모의 파일을 보기에서만 숨깁니다. 복사에는 모든 파일이 포함됩니다.",
                )
            };
            toggle(
                ui,
                scope.with(("test-filter", hide)),
                Button::new(label).small().truncate(),
                tooltip,
            )
        } else {
            false
        };
        let choices = self.choices(scope, &files);
        if hide && tests > 0 {
            files.retain(|f| !test_file(f.path));
        }
        if reset_filter {
            prefs.diff_hide_test_files = !hide;
            ui.ctx().request_repaint();
        }
        if files.is_empty() {
            return true;
        }
        let mut open = Self::expanded(choices, &files, prefs.diff_files_collapsed);
        let all = if open.is_empty() {
            tr("Expand all files", "모든 파일 펼치기")
        } else {
            tr("Collapse all files", "모든 파일 접기")
        };
        let change_all = toggle(
            ui,
            scope.with(("all", hide)),
            Button::new(all).small().truncate(),
            all,
        );
        let count = files.len()
            + files
                .iter()
                .filter(|f| open.contains(&f.key))
                .map(|f| f.lines.len())
                .sum::<usize>();
        let mut change = None;
        let viewport = egui::ScrollArea::both()
            .id_salt(("change-body", scope, hide))
            .auto_shrink([false, false])
            .show_rows(ui, height, count, |ui, range| {
                let mut row = 0;
                for f in &files {
                    if row >= range.end {
                        break;
                    }
                    let expanded = open.contains(&f.key);
                    if row >= range.start {
                        let path = f.path;
                        let hint = if expanded {
                            message!("Collapse {path}", "{path} 접기")
                        } else {
                            message!("Expand {path}", "{path} 펼치기")
                        };
                        let label = format!(
                            "{}  +{}  −{}  {path}",
                            if expanded { "▾" } else { "▸" },
                            f.added,
                            f.removed
                        );
                        let b = Button::new(RichText::new(label).monospace())
                            .small()
                            .truncate()
                            .min_size(vec2(0., height));
                        if toggle(ui, scope.with(f.key), b, &hint) {
                            change = Some(f.key);
                        }
                    }
                    row += 1;
                    if expanded {
                        let from = range.start.saturating_sub(row);
                        let to = range.end.saturating_sub(row).min(f.lines.len());
                        if from < to {
                            for &line in &lines[f.lines.start + from..f.lines.start + to] {
                                patch_line(ui, line);
                            }
                        }
                        row += f.lines.len();
                    }
                }
            });
        if reset_filter {
            egui::scroll_area::State::default().store(ui.ctx(), viewport.id);
            return true;
        }
        if change_all {
            // Only a bulk change discards this view's offset and momentum.
            egui::scroll_area::State::default().store(ui.ctx(), viewport.id);
            if open.is_empty() {
                open.extend(files.iter().map(|f| f.key))
            } else {
                open.clear()
            }
        } else if let Some(id) = change
            && !open.remove(&id)
        {
            open.insert(id);
        }
        if change_all || change.is_some() {
            Self::remember(choices, &files, &open);
            ui.ctx().request_repaint();
        }
        true
    }
}

#[cfg(test)]
mod tests;
