//! Only the shortcut and palette can mint this single-pass stop intent.
//! Never substitute the current run for the one the user actually saw.
use super::*;
use egui::Id;

fn owner(app: &App, ctx: &Context, palette: bool) -> Option<Id> {
    if app.config["environment"]["capabilities"]["threadStop"] != true
        || app.tools.panel == Panel::Side
        || app.commands.search_focus
        || (!palette && ctx.wants_keyboard_input() && !app.commands.composer_focus)
    {
        return None;
    }
    let target = app.command_target()?;
    let active = target.row["activeRunId"].as_str()?;
    let clock = app.jobs.provider_clock();
    // Reuse the catalog, policy, focus and synchronization gates but not
    // the settlement fingerprint. Token updates can advance the sequence
    // without changing the active run or the user's intended target.
    settle::scope(app, ctx, palette)?;
    let root = app.settings.ready_checkout(&target)?;
    let thread = &target.detail["thread"];
    if clock != app.jobs.provider_clock()
        || thread["providerInstanceId"] != app.provider
        || thread["modelSelection"]["instanceId"] != app.provider
        || thread["runtimeMode"] != app.runtime
        || thread["modelSelection"]["model"] != app.model
        || app.model.trim().is_empty()
        || !consistent(target.row, target.detail, active)
    {
        return None;
    }
    Some(Id::new((
        target.env,
        target.project,
        target.thread,
        target.generation,
        clock,
        s(root, "workspaceRoot"),
        s(thread, "worktreePath"),
        (&app.provider, s(thread, "activeProviderThreadId")),
        (&app.runtime, &app.model),
        active,
    )))
}

// Stop acts on a whole thread, not an expected run ID. Require one matching
// active run; a queued message or a background count alone is not evidence.
// The independent composer and pending-card buttons keep their own rules.
fn consistent(row: &Value, detail: &Value, active: &str) -> bool {
    let t = &detail["thread"];
    if active.trim().is_empty()
        || row["latestRunId"] != active
        || row["activeRunId"] != active
        || row["status"] != row["activityRunStatus"]
        || !matches!(
            s(row, "status"),
            "preparing" | "starting" | "running" | "waiting"
        )
        || !t["guestShare"].is_null()
        || !t["handoff"].is_null()
        || s(t, "updatedAt").trim().is_empty()
        || [
            "guestShare",
            "handoff",
            "modelSelection",
            "providerInstanceId",
            "runtimeMode",
            "updatedAt",
            "activeProviderThreadId",
        ]
        .iter()
        .any(|k| row[*k] != t[*k])
        || !(t["activeProviderThreadId"].is_null()
            || t["activeProviderThreadId"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty()))
    {
        return false;
    }
    let mut found = false;
    for r in rows(detail, "runs") {
        if r["id"] == active {
            if found
                || r["threadId"] != t["id"]
                || r["providerInstanceId"] != t["providerInstanceId"]
                || r["status"] != row["activityRunStatus"]
                || r.get("completedAt") != Some(&Value::Null)
            {
                return false;
            }
            found = true;
        } else if r["completedAt"].is_null() && r["status"] != "queued" {
            return false;
        }
    }
    found
}

pub(super) fn observe(app: &mut App, ctx: &Context) -> Option<Id> {
    let palette = app.commands.palette;
    let current = owner(app, ctx, palette);
    app.commands.stop.observe(ctx, palette, current)
}

pub(super) fn take(app: &mut App, ctx: &Context) -> bool {
    let Some((id, palette)) = app.commands.stop.consume(ctx) else {
        return false;
    };
    owner(app, ctx, palette) == Some(id)
}

#[cfg(test)]
mod tests;
