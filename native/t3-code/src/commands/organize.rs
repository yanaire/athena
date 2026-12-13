//! Pin and archive are separate one-shot commands. Never infer an action
//! from a missing projection or re-target a stale palette choice.
use super::*;
use egui::Id;

#[derive(Default)]
struct Choices {
    pin: Option<Id>,
    archive: Option<Id>,
}

fn stamp(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| !s.trim().is_empty())
}

// Both switches default to false in the original client. There is no
// confirmation dialog on this path: never treat a required check as granted.
fn no_prompt(settings: &Value, preferences: &Value, field: &str) -> bool {
    [settings, preferences]
        .iter()
        .all(|v| v.get(field).is_none_or(|flag| flag == false))
}

fn selected(app: &App) -> Option<&Value> {
    if !app.archived {
        let target = app.command_target()?;
        app.settings.ready_checkout(&target)?;
        return Some(target.row);
    }
    // The editor rightly refuses archived rows. Only the dedicated
    // archive list can provide a candidate for a restore.
    if !app.settings.thread_snapshot_ready() || app.thread.trim().is_empty() {
        return None;
    }
    let mut rows = rows(&app.shell, "threads")
        .iter()
        .filter(|t| t["id"] == app.thread);
    let row = rows.next()?;
    let target = crate::app::ThreadTarget {
        env: s(&app.config["environment"], "environmentId"),
        project: &app.project,
        thread: &app.thread,
        generation: app.generation,
        shell: &app.shell,
        detail: &app.detail,
        row,
    };
    target.resolve_project()?;
    let t = &app.detail["thread"];
    if rows.next().is_some()
        || t["id"] != app.thread
        || row["projectId"] != app.project
        || t["projectId"] != app.project
        || !app.detail["archivedAt"].is_null()
        || [row, t, &app.detail].iter().any(|r| {
            !r["deletedAt"].is_null() || r.get("environmentId").is_some_and(|id| id != target.env)
        })
        || !row["archivedAt"].is_string()
        || !stamp(&row["worktreePath"])
    {
        return None;
    }
    Some(row)
}

fn choices(app: &App, ctx: &Context, palette: bool) -> Option<Choices> {
    let scope = settle::scope(app, ctx, palette)?;
    let row = selected(app)?;
    let t = &app.detail["thread"];
    if !matches!(row.get("archivedAt"), Some(v) if stamp(v))
        || row.get("archivedAt") != t.get("archivedAt")
        || !stamp(&row["pinnedAt"])
        || !stamp(&row["activeRunId"])
        || s(t, "updatedAt").trim().is_empty()
        || row["providerInstanceId"] != app.provider
        || row["modelSelection"]["instanceId"] != app.provider
        || row["modelSelection"]["model"] != app.model
        || app.model.trim().is_empty()
        || row["runtimeMode"] != app.runtime
        || [
            "archivedAt",
            "pinnedAt",
            "updatedAt",
            "worktreePath",
            "modelSelection",
            "providerInstanceId",
            "runtimeMode",
            "settledOverride",
            "snoozedUntil",
        ]
        .iter()
        .any(|k| row[*k] != t[*k])
        || [row, t]
            .iter()
            .any(|r| !r["guestShare"].is_null() || !r["handoff"].is_null())
        || crate::chat::prompt_pending(row, &app.detail)
    {
        return None;
    }
    let runs = app.detail["runs"].as_array()?;
    let active = runs.iter().rev().find(|r| {
        matches!(
            r["status"].as_str(),
            Some("preparing" | "starting" | "running" | "waiting")
        )
    });
    let latest = active.or_else(|| runs.last());
    if latest.is_some_and(|r| s(r, "id").trim().is_empty() || s(r, "status").trim().is_empty())
        || row.get("activeRunId") != Some(active.map_or(&Value::Null, |r| &r["id"]))
        || row.get("latestRunId") != Some(latest.map_or(&Value::Null, |r| &r["id"]))
        || row["status"] != latest.map_or("idle", |r| s(r, "status"))
        || row["latestRunCompletedAt"] != *latest.map_or(&Value::Null, |r| &r["completedAt"])
    {
        return None;
    }
    let allowed = |key| no_prompt(&app.config["settings"], &app.saved["preferences"], key);
    let mark = |action: &'static str| {
        Id::new((
            scope,
            action,
            app.archived,
            row["archivedAt"].as_str(),
            row["pinnedAt"].as_str(),
            row["activeRunId"].as_str(),
            row["snoozedUntil"].as_str(),
            row["status"].as_str(),
            row["latestRunCompletedAt"].as_str(),
        ))
    };
    let pin = if app.archived || app.config["environment"]["capabilities"]["threadPinning"] != true
    {
        None
    } else if row["pinnedAt"].is_null() {
        Some(mark("thread.pin"))
    } else {
        allowed("confirmThreadUnpin").then(|| mark("thread.unpin"))
    };
    let archive = if active.is_some()
        || runs.iter().any(|r| !r["completedAt"].is_string())
        || app.tools.dirty()
    {
        None
    } else if app.archived {
        Some(mark("thread.unarchive"))
    } else {
        allowed("confirmThreadArchive").then(|| mark("thread.archive"))
    };
    Some(Choices { pin, archive })
}

pub(super) fn observe(app: &mut App, ctx: &Context) -> (Option<Id>, Option<Id>) {
    let palette = app.commands.palette;
    let current = choices(app, ctx, palette).unwrap_or_default();
    (
        app.commands.pin.observe(ctx, palette, current.pin),
        app.commands.archive.observe(ctx, palette, current.archive),
    )
}

pub(super) fn claim(app: &mut App, ctx: &Context, command: &str) -> bool {
    let intent = match command {
        "thread.pin" => app.commands.pin.consume(ctx),
        "thread.archive" => app.commands.archive.consume(ctx),
        _ => return false,
    };
    let Some((id, palette)) = intent else {
        return false;
    };
    let Some(current) = choices(app, ctx, palette) else {
        return false;
    };
    let owner = if command == "thread.pin" {
        current.pin
    } else {
        current.archive
    };
    owner == Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_and_archive_never_bypass_a_required_confirmation() {
        for key in ["confirmThreadArchive", "confirmThreadUnpin"] {
            assert!(no_prompt(&json!({}), &json!({key:false}), key));
            for v in [json!(true), json!(null), json!("false"), json!(1)] {
                assert!(!no_prompt(&json!({key:v}), &json!({}), key));
                assert!(!no_prompt(&json!({key:false}), &json!({key:v}), key));
            }
        }
    }
}
