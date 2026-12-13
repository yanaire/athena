//! The native host shares the UI clock. Only show a timer for a proven
//! live question, not an optimistic send, a queued prompt, or an old visit.
//! There is deliberately no timer state, wakeup, or input target here.
use super::{App, Job, Ui, Value, border, heading, muted, pending_input, rows, s, user_message};
use crate::{
    app::ThreadTarget,
    locale::{message, tr},
};

pub(super) struct Working {
    after: usize,
    seconds: u64,
}

pub(super) fn current(app: &App) -> Option<Working> {
    let target = app.command_target()?;
    if target.row["status"] != "running" || app.jobs.busy(Job::Mutate) {
        return None;
    }
    // Also fence a profile change when native projections omit the environment.
    app.settings.ready_checkout(&target)?;
    resolve(
        &target,
        &app.provider,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn belongs(target: &ThreadTarget<'_>, row: &Value) -> bool {
    row["threadId"] == target.thread
        && row.get("projectId").is_none_or(|v| v == target.project)
        && row.get("environmentId").is_none_or(|v| v == target.env)
        && row.get("sourceThreadId").is_none_or(|v| v == target.thread)
}

fn one<'a>(items: &'a [Value], key: &str, id: &str) -> Option<&'a Value> {
    let mut found = items.iter().filter(|v| v[key] == id);
    let row = found.next()?;
    (!id.trim().is_empty() && found.next().is_none()).then_some(row)
}

// Match the active shell and the full projection. A later reply or ambiguous
// boundary should remove the indicator rather than move it to another row.
fn resolve(target: &ThreadTarget<'_>, provider: &str, now: i64) -> Option<Working> {
    let row = target.row;
    let detail = target.detail;
    let thread = &detail["thread"];
    let id = row["activeRunId"].as_str()?;
    if row["latestRunId"] != id
        || row["status"] != "running"
        || row["activityRunStatus"] != "running"
        || row.get("latestRunCompletedAt") != Some(&Value::Null)
        || row.get("pendingRuntimeRequest") != Some(&Value::Null)
        || row["updatedAt"].as_str()? != thread["updatedAt"].as_str()?
        || provider.trim().is_empty()
        || [row, thread].iter().any(|t| {
            t["providerInstanceId"] != provider
                || t["modelSelection"]["instanceId"] != provider
                || t["blockedOnThreadWait"] == true
                || !t["guestShare"].is_null()
                || !t["handoff"].is_null()
        })
        || !detail["runtimeRequests"].is_array()
        || pending_input(detail).blocks_send
    {
        return None;
    }
    let runs = rows(detail, "runs");
    let run = one(runs, "id", id)?;
    if !belongs(target, run)
        || run["providerInstanceId"] != provider
        || run["modelSelection"]["instanceId"] != provider
        || run["status"] != "running"
        || run.get("completedAt") != Some(&Value::Null)
        || run["queueHeld"] != false
        || !run["queuePosition"].is_null()
        || !run["workspacePreparation"].is_null()
        || row["activityRunStartedAt"] != run["startedAt"]
        || row["latestRunStartedAt"] != run["startedAt"]
        || runs
            .iter()
            .any(|r| r["id"] != id && r["completedAt"].is_null() && r["status"] != "queued")
    {
        return None;
    }
    let node_id = run["rootNodeId"].as_str()?;
    let node = one(rows(detail, "nodes"), "id", node_id)?;
    if !belongs(target, node)
        || node["runId"] != id
        || node["kind"] != "root_turn"
        || node["rootNodeId"] != node_id
        || !node["parentNodeId"].is_null()
        || node["status"] != "running"
        || node["startedAt"] != run["startedAt"]
        || node.get("completedAt") != Some(&Value::Null)
        || !node["runtimeRequestId"].is_null()
    {
        return None;
    }
    let mid = run["userMessageId"].as_str()?;
    let messages = detail["messages"].as_array()?;
    let author = one(messages, "id", mid)?;
    let items = detail["turnItems"].as_array()?;
    let item = one(items, "messageId", mid)?;
    if ![author, item].iter().all(|m| {
        belongs(target, m)
            && m["runId"] == id
            && m["nodeId"] == node_id
            && m["createdBy"] == "user"
            && m["creationSource"] == "web"
            && m["attachments"].as_array().is_some_and(Vec::is_empty)
            && m["context"]["guest"].is_null()
            && m["scheduledTaskId"].is_null()
            && m["linkedSender"].is_null()
            && m["senderThreadId"].is_null()
            && m["notification"].is_null()
            && m["delegatedCompletion"].is_null()
    }) || author["role"] != "user"
        || author["streaming"] != false
        || item["type"] != "user_message"
        || item["text"] != author["text"]
        || item["streaming"] == true
        || item["status"] != "completed"
        || !user_message::plain(item)
        || messages.iter().any(|m| m["runId"] == id && m["id"] != mid)
    {
        return None;
    }
    let key = item["id"].as_str()?;
    one(items, "id", key)?;
    let after = items.iter().position(|r| r["id"] == key)?;
    if items.iter().enumerate().any(|(index, r)| {
        if index == after {
            return false;
        }
        if r["runId"] == id {
            // Includes any assistant item, even the first streaming placeholder.
            return index < after
                || !belongs(target, r)
                || !matches!(
                    s(r, "type"),
                    "command_execution"
                        | "reasoning"
                        | "file_change"
                        | "todo_list"
                        | "dynamic_tool"
                )
                || !matches!(s(r, "status"), "running" | "completed" | "failed");
        }
        index > after
    }) {
        return None;
    }
    let at = chrono::DateTime::parse_from_rfc3339(run["startedAt"].as_str()?)
        .ok()?
        .timestamp_millis();
    let asked = chrono::DateTime::parse_from_rfc3339(run["requestedAt"].as_str()?)
        .ok()?
        .timestamp_millis();
    if at < asked {
        return None;
    }
    let millis = u64::try_from(now.checked_sub(at)?).ok()?;
    Some(Working {
        after,
        seconds: millis / 1_000,
    })
}

fn label(total: u64) -> String {
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    let time = match (hours, minutes, seconds) {
        (0, 0, _) => message!("{seconds}s", "{seconds}초"),
        (0, _, _) => message!("{minutes}m {seconds}s", "{minutes}분 {seconds}초"),
        (_, 0, 0) => message!("{hours}h", "{hours}시간"),
        (_, 0, _) => message!("{hours}h {seconds}s", "{hours}시간 {seconds}초"),
        _ => message!(
            "{hours}h {minutes}m {seconds}s",
            "{hours}시간 {minutes}분 {seconds}초"
        ),
    };
    message!("Working for {time}", "작업 중 {time}")
}

// Keep this outside the selectable prompt and its navigation bounds. Advance
// only the cursor: the controls on later rows must keep their automatic IDs.
pub(super) fn show(ui: &mut Ui, current: Option<&Working>, slot: usize) {
    let Some(state) = current.filter(|state| state.after == slot) else {
        return;
    };
    let space = ui.available_rect_before_wrap();
    let width = space.width() - 8.;
    if width <= 0. {
        return;
    }
    let mut font = egui::FontSelection::Default.resolve(ui.style());
    if font.family == egui::FontFamily::Proportional
        && ui.style().override_font_id.is_none()
        && ui.style().override_text_style.is_none()
    {
        font = heading::font(ui.painter(), font.size, false);
    }
    let lay = |text| ui.painter().layout_no_wrap(text, font.clone(), muted());
    let mut text = lay(label(state.seconds));
    if text.size().x > width {
        text = lay(tr("Working...", "작업 중...").to_owned());
        if text.size().x > width {
            return;
        }
    }
    let line = text.size().y.max(24.);
    let start = space.min + egui::vec2(4., 4. + (line - text.size().y) / 2.);
    let y = space.top() + line + 12.;
    ui.add_space(line + 13.);
    ui.painter().galley(start, text, muted());
    ui.painter().hline(
        space.x_range(),
        y,
        egui::Stroke::new(1_f32, border().gamma_multiply(0.6)),
    );
}

#[cfg(test)]
mod tests;
