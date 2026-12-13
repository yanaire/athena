//! A tool's recorded edit, not a Git diff or a request to open a path.
//! Only a transient selector survives; never cache the filename or content.
use super::*;
use crate::locale::tr;
use egui::{Event, Id, Key, PointerButton};

#[cfg(test)]
mod tests;
mod tint;

#[derive(Default)]
pub(super) struct Selection {
    visit: u64,
    selected: Option<Id>,
}
impl Tools {
    pub(crate) fn clear_recorded_change(&mut self) {
        self.recorded.visit = self.recorded.visit.wrapping_add(1);
        self.recorded.selected = None;
    }
}

fn value<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    let v = row[key].as_str()?;
    (!v.trim().is_empty() && v.trim() == v).then_some(v)
}

// Mirror the existing inline row, including diffStr taking precedence over
// oldStr/newStr. Never reveal a hidden alternative when a patch is empty.
#[derive(Clone, Copy)]
enum Body<'a> {
    Patch(&'a str),
    Pair(Option<&'a str>, Option<&'a str>),
}
fn body(item: &Value) -> Option<Body<'_>> {
    if item["type"] != "file_change"
        || item["status"] != "completed"
        || item["streaming"] == true
        || s(item, "fileName").trim().is_empty()
        || item["detailOmitted"] == true
    {
        return None;
    }
    if !item["diffStr"].is_null() {
        let patch = item["diffStr"].as_str()?;
        return (!patch.trim().is_empty()).then_some(Body::Patch(patch));
    }
    let (old, new) = (item["oldStr"].as_str(), item["newStr"].as_str());
    [old, new]
        .into_iter()
        .flatten()
        .any(|v| !v.is_empty())
        .then_some(Body::Pair(old, new))
}

struct Source<'a> {
    scope: Id,
    target: crate::app::ThreadTarget<'a>,
}

impl Source<'_> {
    fn owns(&self, row: &Value) -> bool {
        row["threadId"] == self.target.thread
            && row
                .get("projectId")
                .is_none_or(|v| v == self.target.project)
            && row
                .get("environmentId")
                .is_none_or(|v| v == self.target.env)
            && row
                .get("sourceThreadId")
                .is_none_or(|v| v == self.target.thread)
    }
    fn key(&self, item: &Value) -> Option<Id> {
        if item["type"] != "file_change" || !self.owns(item) {
            return None;
        }
        Some(self.scope.with((
            value(item, "id")?,
            value(item, "runId")?,
            value(item, "updatedAt")?,
        )))
    }
    fn resolve(&self, key: Id) -> Option<&Value> {
        let items = rows(self.target.detail, "turnItems");
        let item = items.iter().find(|i| self.key(i) == Some(key))?;
        if items.iter().filter(|i| i["id"] == item["id"]).count() != 1 {
            return None;
        }
        let mut runs = rows(self.target.detail, "runs")
            .iter()
            .filter(|r| r["id"] == item["runId"]);
        let run = runs.next()?;
        if runs.next().is_some()
            || !self.owns(run)
            || run["providerInstanceId"] != self.target.detail["thread"]["providerInstanceId"]
            || !matches!(s(run, "status"), "completed" | "running")
        {
            return None;
        }
        body(item)?;
        Some(item)
    }
}

impl App {
    fn change_source(&self) -> Option<Source<'_>> {
        let target = self.command_target()?;
        let project = self.settings.ready_checkout(&target)?;
        let current = &target.detail["thread"];
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock)
            || self.permission_pending()
            || self.tools.dirty()
            || !matches!(self.tools.panel, Panel::None | Panel::ToolDiff)
            || value(current, "providerInstanceId")? != self.provider
            || value(&current["modelSelection"], "instanceId")? != self.provider
            || target
                .row
                .get("providerInstanceId")
                .is_some_and(|v| v != &self.provider)
            || target
                .row
                .get("modelSelection")
                .is_some_and(|m| m["instanceId"] != self.provider)
            || [current, target.row]
                .into_iter()
                .any(|t| !t["guestShare"].is_null() || !t["handoff"].is_null())
            || [
                Job::Setup,
                Job::Access,
                Job::Open,
                Job::GrantFolder,
                Job::UpdateProject,
                Job::ApplyPermission,
            ]
            .into_iter()
            .any(|j| self.jobs.busy(j))
        {
            return None;
        }
        let scope = Id::new((
            "tool-call",
            self.tools.recorded.visit,
            target.env,
            target.generation,
            target.project,
            target.thread,
            &self.provider,
            clock,
            s(project, "updatedAt"),
        ));
        Some(Source { scope, target })
    }
    fn change_covered(&self, ctx: &Context) -> bool {
        self.composer_covered()
            || self.awaiting_composer_reply()
            || self.rename.is_some()
            || self.stash_open
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.find
            || self.forge.open()
            || egui::Popup::is_any_open(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some())
    }
    fn change_ready(&self, ctx: &Context) -> bool {
        !self.change_covered(ctx)
            && !self.commands.ime_active()
            && self.commands.scroll_to.is_none()
            && !self.pending_sync
            && ![
                Job::Read,
                Job::Save,
                Job::Thread,
                Job::Shell,
                Job::Create,
                Job::Focus,
                Job::Rewind,
                Job::Mutate,
                Job::Fork,
            ]
            .into_iter()
            .any(|j| self.jobs.busy(j))
    }
    pub(crate) fn recorded_change_link(&self, ui: &mut Ui, item: &Value) -> Option<Id> {
        body(item)?;
        let target = self.change_source().and_then(|source| {
            let key = source.key(item)?;
            source.resolve(key)?;
            self.change_ready(ui.ctx()).then_some(key)
        });
        click(ui, target)
    }
    pub(crate) fn open_recorded_change(&mut self, ctx: &Context, key: Id) {
        if self.change_ready(ctx)
            && self
                .change_source()
                .is_some_and(|s| s.resolve(key).is_some())
        {
            self.tools.recorded.selected = Some(key);
            self.tools.panel = Panel::ToolDiff;
        }
    }
    pub(super) fn recorded_change_panel(&mut self, ui: &mut Ui) {
        let key = self.tools.recorded.selected;
        if let Some(key) = key
            && let Some(source) = self.change_source()
            && let Some(item) = source.resolve(key)
            && let Some(content) = body(item)
        {
            if !self.change_covered(ui.ctx()) {
                preview(ui, key, item, content);
                return;
            }
        } else {
            self.tools.recorded.selected = None;
        }
        caption(
            ui,
            tr(
                "Recorded change is unavailable.",
                "기록된 변경 사항을 표시할 수 없습니다.",
            ),
        );
    }
}

// A held mouse button (or keyboard focus) cannot move to a new revision.
#[derive(Clone, Copy)]
struct Last {
    pass: u64,
    id: Id,
    rect: egui::Rect,
    pressed: Option<Id>,
    focus: bool,
}
fn click(ui: &mut Ui, target: Option<Id>) -> Option<Id> {
    let slot = ui.id().with("tool-call-press");
    let r = ui
        .push_id(("tool-call", target), |ui| {
            ui.add_enabled(
                target.is_some(),
                egui::Button::new(tr("Open diff", "변경 내역 보기")).small(),
            )
        })
        .inner;
    let key = target?;
    let pass = ui.ctx().cumulative_pass_nr();
    let prev = ui.data(|d| d.get_temp::<Last>(slot)).filter(|p| {
        p.id == r.id && p.rect == r.interact_rect && p.pass.checked_add(1) == Some(pass)
    });
    let valid = prev.is_some()
        && r.enabled()
        && r.interact_rect.contains(r.rect.center())
        && ui.input(|i| {
            i.focused
                && i.modifiers.is_none()
                && i.raw.dropped_files.is_empty()
                && single(&i.raw.events)
        });
    let focus = r.has_focus();
    let pointer = r.clicked_by(PointerButton::Primary);
    let intentional = if pointer {
        r.interact_pointer_pos()
            .is_some_and(|p| r.interact_rect.contains(p))
    } else {
        focus && prev.is_some_and(|p| p.focus)
    };
    let mut next = Last {
        pass,
        id: r.id,
        rect: r.interact_rect,
        pressed: prev.and_then(|p| p.pressed),
        focus,
    };
    let held = r.is_pointer_button_down_on();
    let clicked = valid && crate::settings::confirmation::clicked(r, &mut next.pressed);
    if !valid || !held {
        next.pressed = None;
    }
    ui.data_mut(|d| d.insert_temp(slot, next));
    (clicked && intentional).then_some(key)
}
fn single(events: &[Event]) -> bool {
    let (mut down, mut up, mut key, mut text) = (false, false, None, false);
    for event in events {
        match event {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed,
                modifiers,
                ..
            } if modifiers.is_none() && !up && (!*pressed || !down) => {
                if *pressed {
                    down = true;
                } else {
                    up = true;
                }
            }
            Event::Key {
                key: k @ (Key::Space | Key::Enter),
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if key.is_none() && modifiers.is_none() => key = Some(*k),
            Event::Text(t) if t == " " && !text => text = true,
            Event::PointerMoved(_) | Event::MouseMoved(_) | Event::Key { pressed: false, .. } => {}
            _ => return false,
        }
    }
    (!text || key == Some(Key::Space)) && (key.is_none() || (!down && !up))
}

fn preview(ui: &mut Ui, key: Id, item: &Value, content: Body<'_>) {
    let texts = match content {
        Body::Patch(p) => [Some(p), None],
        Body::Pair(old, new) => [old, new],
    };
    // worker::protocol::excerpt caps by Unicode scalars without marking exact
    // hits. Treat the boundary as possibly incomplete, not an exact file diff.
    let limited = item["truncated"] == true
        || texts.into_iter().flatten().any(|v| {
            v.ends_with("\n… output truncated for transport") || v.chars().nth(65535).is_some()
        });
    ui.add(
        egui::Label::new(RichText::new(s(item, "fileName")).monospace())
            .truncate()
            .selectable(false),
    );
    if limited {
        ui.colored_label(
            error_color(),
            tr(
                "This record may be incomplete.",
                "기록의 일부가 생략됐을 수 있습니다.",
            ),
        );
    }
    egui::ScrollArea::both()
        .id_salt(key)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, text) in texts.into_iter().enumerate() {
                let Some(text) = text else {
                    continue;
                };
                if matches!(content, Body::Pair(..)) {
                    caption(
                        ui,
                        if i == 0 {
                            tr("Recorded content before", "변경 전 기록")
                        } else {
                            tr("Recorded content after", "변경 후 기록")
                        },
                    );
                }
                ui.add(
                    egui::Label::new(tint::label(
                        ui,
                        item,
                        text,
                        !limited && matches!(content, Body::Patch(_)),
                    ))
                    .extend()
                    .selectable(false),
                );
            }
        });
}
