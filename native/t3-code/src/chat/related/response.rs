//! A ⋯ menu is not authority to fork whichever response occupies its slot later.
//! Bind only the direct, explicit response action. Header, slash and side chat
//! retain their independent semantics. No message text or credentials are kept.
use super::*;
use egui::{Id, PointerButton, Rect};

#[cfg(test)]
mod tests;

pub(super) struct Receipt {
    item: String,
    owner: Id,
    serial: u64,
}

fn key<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    let id = value[field].as_str()?;
    (!id.is_empty() && id.trim() == id).then_some(id)
}

fn unique<'a>(detail: &'a Value, field: &str, id: &str) -> Option<&'a Value> {
    let mut matching = rows(detail, field).iter().filter(|v| v["id"] == id);
    let row = matching.next()?;
    matching.next().is_none().then_some(row)
}

// Resolve the response's own provider thread, never the first session with the
// same driver. Historical, missing capabilities can use the portable fallback;
// an explicitly unsupported, contradictory or ambiguous session cannot.
fn support(detail: &Value, item: &Value, run: &Value, provider: &str, driver: &str) -> Option<Id> {
    let absent = Id::new("portable-history");
    if item["providerThreadId"].is_null() && run["providerThreadId"].is_null() {
        return Some(absent);
    }
    let id = key(item, "providerThreadId")?;
    if run["providerThreadId"] != id {
        return None;
    }
    let reference = unique(detail, "providerThreads", id)?;
    if reference["providerInstanceId"] != provider
        || reference["appThreadId"] != detail["thread"]["id"]
    {
        return None;
    }
    if reference["driver"] != driver {
        return None;
    }
    if reference["providerSessionId"].is_null() {
        return Some(absent.with((id, driver)));
    }
    let session_id = key(reference, "providerSessionId")?;
    let session = unique(detail, "providerSessions", session_id)?;
    if session["providerInstanceId"] != provider || session["driver"] != driver {
        return None;
    }
    let stamp = Id::new((id, driver, session_id, s(session, "updatedAt")));
    let Some(c) = session.get("capabilities") else {
        return Some(stamp.with("historical"));
    };
    let native = c["threads"]["canForkThread"] == true
        && c["threads"]["canForkFromTurn"] == true
        && c["identity"]["nativeThreadIds"] == "strong";
    let portable = c["context"]["supportsFullThreadHandoff"] == true;
    (native || portable).then(|| stamp.with((native, portable)))
}

fn point(detail: &Value, id: &str, provider: &str, driver: &str) -> Option<Id> {
    let item = unique(detail, "turnItems", id)?;
    let run_id = key(item, "runId")?;
    let run = unique(detail, "runs", run_id)?;
    let thread = key(&detail["thread"], "id")?;
    let message = key(item, "messageId")?;
    let ordinal = run["ordinal"].as_u64()?;
    if item["type"] != "assistant_message"
        || key(item, "id")? != id
        || item["threadId"] != thread
        || item["streaming"] != false
        || item["status"] != "completed"
        || item["delivery"] == "async"
        || s(item, "text").trim().is_empty()
        || run["threadId"] != thread
        || run["status"] != "completed"
        || run["providerInstanceId"] != provider
        || run["modelSelection"]["instanceId"] != provider
        || ordinal == 0
        || rows(detail, "runs")
            .iter()
            .filter(|r| r["ordinal"] == ordinal)
            .count()
            != 1
        || rows(detail, "turnItems")
            .iter()
            .filter(|t| t["type"] == "assistant_message" && t["messageId"] == message)
            .count()
            != 1
    {
        return None;
    }
    Some(Id::new((
        thread,
        id,
        message,
        key(item, "updatedAt")?,
        run_id,
        ordinal,
        key(run, "completedAt")?,
        support(detail, item, run, provider, driver)?,
    )))
}

impl App {
    pub(in crate::chat) fn reply_fork_owner(&self, id: &str) -> Option<Id> {
        if self.tools.dirty()
            || [
                Job::Fork,
                Job::SideSend,
                Job::Open,
                Job::Focus,
                Job::UpdateProject,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
            || self.related.has_local_input()
            || !self.permission_menu_ready()
            || self.settings.accounts.blocked(&self.runtime).is_some()
            || crate::settings::Policy::from_config(&self.config).mode_denied(&self.runtime)
        {
            return None;
        }
        let target = self.command_target()?;
        let project = self.settings.ready_checkout(&target)?;
        let current = &self.detail["thread"];
        // permission_menu_ready has checked uniqueness and the current project policy.
        let entry = rows(&self.config, "providers")
            .iter()
            .find(|p| p["instanceId"] == self.provider)?;
        let driver = key(entry, "driver")?;
        if !rows(entry, "supportedRuntimeModes")
            .iter()
            .any(|v| v.as_str() == Some(self.runtime.as_str()))
            || !forks::local(current, &target)
            || !forks::local(target.row, &target)
            || current["updatedAt"] != target.row["updatedAt"]
            || current["providerInstanceId"] != self.provider
        {
            return None;
        }
        Some(Id::new((
            target.env,
            target.generation,
            target.project,
            target.thread,
            s(project, "workspaceRoot"),
            s(current, "worktreePath"),
            s(current, "updatedAt"),
            (&self.provider, driver, &self.model, &self.runtime),
            self.jobs.provider_clock(),
            point(&self.detail, id, &self.provider, driver)?,
        )))
    }

    pub(in crate::chat) fn fork_response(&mut self, owner: Id, item: String) {
        if self.pending_sync
            || self.jobs.busy(Job::Thread)
            || self.jobs.busy(Job::Shell)
            || self.reply_fork_owner(&item) != Some(owner)
        {
            return;
        }
        let Some(row) = unique(&self.detail, "turnItems", &item) else {
            return;
        };
        self.request_fork(false, Some(s(row, "runId").to_owned()), None, false);
        if let Some(pending) = self.related.pending.as_mut() {
            pending.response = Some(Receipt {
                item,
                owner,
                serial: self.jobs.last_issued(),
            });
        }
    }
}

impl Receipt {
    // Jobs has already matched the live serial. A local receipt is only a
    // sequence; it must not navigate a changed visit, retry or clear a draft.
    pub(super) fn follow(self, app: &App, data: &Value) -> bool {
        data["sequence"].as_u64().is_some_and(|n| n > 0)
            && app.reply_fork_visit_active(self.serial)
            && app.reply_fork_owner(&self.item) == Some(self.owner)
    }
}

#[derive(Clone, Copy)]
struct Visit {
    pass: u64,
    owner: Option<Id>,
    held: Option<(Id, Rect)>,
    focus: Option<Id>,
}

pub(in crate::chat) fn pick(ui: &mut Ui, mut owner: Option<Id>) -> Option<Id> {
    let slot = ui.layer_id().id.with("response-fork");
    let pass = ui.ctx().cumulative_pass_nr();
    let previous = ui
        .data(|d| d.get_temp::<Visit>(slot))
        .filter(|last| last.pass.checked_add(1) == Some(pass));
    if previous.is_some_and(|last| last.owner != owner) {
        owner = None; // A retired popup must be reopened, even on A → B → A.
    }
    let valid = owner.is_some()
        && previous.is_some()
        && ui.input(forks::single)
        && ui.is_enabled()
        && !ui.should_close()
        && ui.memory(|m| m.top_modal_layer().is_none());
    let label = tr("Fork from here", "여기서 대화 분기");
    let r = ui
        .add_enabled(owner.is_some(), egui::Button::new(label))
        .on_disabled_hover_text(tr(
            "Reopen the menu on a completed response in the active thread.",
            "현재 대화의 완료된 답변에서 메뉴를 다시 열어 주세요.",
        ));
    let held = (r.id, r.interact_rect);
    let pressed = valid
        && (previous.is_some_and(|p| p.held == Some(held))
            || ui.input(|i| forks::started_on(i, r.interact_rect)));
    let next = Visit {
        pass,
        owner,
        held: (pressed && r.is_pointer_button_down_on()).then_some(held),
        focus: r.has_focus().then_some(r.id),
    };
    ui.data_mut(|d| d.insert_temp(slot, next));
    if valid
        && r.clicked()
        && if r.clicked_by(PointerButton::Primary) {
            pressed
                && r.interact_pointer_pos()
                    .is_some_and(|p| r.interact_rect.contains(p))
        } else {
            r.has_focus() && previous.is_some_and(|p| p.focus == Some(r.id))
        }
    {
        owner
    } else {
        None
    }
}
