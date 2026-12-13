//! Settlement is a reversible inbox action. Archiving, deletion and
//! removing a worktree are separate operations.
use crate::schedule::clock::{date, iso};
use crate::{
    Host, Shared,
    awareness::{self, time},
    db::Projection,
    id, required,
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) fn settle(row: &mut Value, at: Value) {
    if row["settledOverride"] != "settled"
        || row["settledAt"].is_null()
        || !row["pinnedAt"].is_null()
    {
        row["settledAt"] = at;
    }
    row["settledOverride"] = json!("settled");
    for k in [
        "pinnedAt",
        "pinOrderKey",
        "activeOrderAt",
        "activeOrderKey",
        "snoozedAt",
        "snoozedUntil",
        "unsettledAt",
    ] {
        row[k] = Value::Null;
    }
    if let Some(links) = row["pullRequests"].as_array_mut() {
        for link in links.iter_mut().filter_map(Value::as_object_mut) {
            link.remove("watch");
        }
    }
    if row["limitRecovery"].is_object() {
        row["limitRecovery"]["snooze"] = json!(false);
        row["limitRecovery"]["autoResume"] = json!(false);
    }
}
fn possible(row: &Value) -> bool {
    awareness::listed(row)
        && row["settledOverride"].is_null()
        && row["pinnedAt"].is_null()
        && row["autoSettleDisabledAt"].is_null()
        && row["activityRunStatus"].is_null()
        && row["pendingRuntimeRequest"].is_null()
        && row["status"] != "queued"
        && row["pendingGuestMessageCount"].as_u64().unwrap_or(0) == 0
        && !awareness::holding(row)
        && !row["pullRequests"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|l| l["watch"].is_object())
}

pub(crate) fn check(p: &Projection, kind: &str, input: &Value) -> Result<()> {
    let row = p.summary();
    match kind {
        "thread.settle" | "thread.auto-settle" => {
            ensure!(
                p.rows("runs")
                    .iter()
                    .all(|run| !run["completedAt"].is_null()),
                "Stop the active turn first"
            );
            if let Some(expected) = input.get("expectedLatestRunId") {
                ensure!(*expected == row["latestRunId"], "Another turn has started");
            }
            if kind == "thread.auto-settle" {
                let stamp = date(required(input, "snapshotAt")?)?;
                ensure!(
                    possible(&row) && date(required(&row, "updatedAt")?)? <= stamp,
                    "Conversation changed before automatic settlement"
                );
            }
        }
        "thread.snooze" => {
            let at = date(required(input, "snoozedUntil")?)?;
            ensure!(at > Utc::now(), "Choose a future time");
            ensure!(
                !p.rows("runtimeRequests")
                    .iter()
                    .any(|req| req["status"] == "pending" && req["kind"] != "user_input"),
                "Respond to the pending approval first"
            );
            ensure!(
                !p.rows("runs").iter().any(|run| run["status"] == "queued"
                    && !p
                        .rows("messages")
                        .iter()
                        .any(|m| m["id"] == run["userMessageId"] && m["notification"].is_object())),
                "A queued message is waiting"
            );
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn wake(row: &mut Value, now: &Value) {
    if !row["snoozedUntil"].is_null() {
        // A manual wake is activity only while a snooze is still stored.
        row["lastSnoozeWakeAt"] = now.clone();
        row["updatedAt"] = now.clone();
    }
    row["snoozedUntil"] = Value::Null;
    row["snoozedAt"] = Value::Null;
}
pub(crate) fn organize(t: &mut Value, kind: &str, input: &Value, now: Value) -> Result<()> {
    match kind {
        "thread.pin" => {
            if t["pinnedAt"].is_null() {
                t["pinnedAt"] = now.clone();
                t["pinOrderKey"] = input["orderKey"].clone();
            }
            if t["settledOverride"] == "settled" {
                t["settledOverride"] = json!("active");
                t["settledAt"] = Value::Null;
                t["unsettledAt"] = now.clone();
            }
            wake(t, &now);
        }
        "thread.unpin" => {
            t["pinnedAt"] = Value::Null;
            t["pinOrderKey"] = Value::Null;
        }
        "thread.pin.reorder" => {
            ensure!(
                !t["pinnedAt"].is_null(),
                "Pin the conversation before reordering it"
            );
            t["pinOrderKey"] = json!(required(input, "orderKey")?);
        }
        "thread.active.reorder" => {
            ensure!(
                t["archivedAt"].is_null(),
                "Cannot reorder an archived conversation"
            );
            ensure!(
                t["pinnedAt"].is_null() && t["settledOverride"] != "settled",
                "Reorder an active conversation"
            );
            t["activeOrderKey"] = json!(required(input, "orderKey")?);
            t["activeOrderAt"] = now;
        }
        "thread.settle" | "thread.auto-settle" => {
            let at = if let Some(v) = input["settledAt"].as_str() {
                json!(iso(date(v)?))
            } else {
                now
            };
            settle(t, at);
        }
        "thread.unsettle" => {
            if t["settledOverride"] != "active" {
                t["unsettledAt"] = match input.get("restoreUnsettledAt") {
                    Some(Value::Null) => Value::Null,
                    Some(_) => json!(iso(date(required(input, "restoreUnsettledAt")?)?)),
                    None => now,
                };
            }
            t["settledAt"] = Value::Null;
            t["settledOverride"] = json!("active");
        }
        "thread.auto-settle.set" => {
            ensure!(
                input["enabled"].is_boolean(),
                "Choose whether to settle automatically"
            );
            if input["enabled"] == true {
                t["autoSettleDisabledAt"] = Value::Null;
            } else if t["autoSettleDisabledAt"].is_null() {
                t["autoSettleDisabledAt"] = now;
            }
        }
        "thread.snooze" => {
            t["snoozedUntil"] = input["snoozedUntil"].clone();
            t["snoozedAt"] = now;
            if t["limitRecovery"].is_object() {
                t["limitRecovery"]["snooze"] = json!(false);
            }
        }
        "thread.unsnooze" => wake(t, &now),
        "thread.tag.set" => {
            // ThreadTag trims like JavaScript: include BOM, but not the NEL control.
            let tag = required(input, "tag")?
                .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
            ensure!(
                !tag.is_empty()
                    && tag.encode_utf16().count() <= 64
                    && !tag.chars().any(char::is_control)
                    && input["tagged"].is_boolean(),
                "Use a one-line tag of at most 64 characters"
            );
            let mut tags = t["tags"].as_array().cloned().unwrap_or_default();
            if input["tagged"] == true {
                if !tags.iter().any(|value| value == tag) {
                    tags.push(json!(tag));
                }
            } else {
                tags.retain(|value| value != tag);
            }
            t["tags"] = json!(tags);
        }
        _ => anyhow::bail!("Unknown inbox action"),
    }
    Ok(())
}

fn deadline(t: &Value, settings: &Value, now: i64) -> Option<i64> {
    if !possible(t) {
        return None;
    }
    let per = &settings["projectSettingsOverrides"][t["projectId"].as_str()?];
    let setting = |name: &str| per.get(name).or_else(|| settings.get(name));
    let activity = [
        "createdAt",
        "latestUserMessageAt",
        "latestRunRequestedAt",
        "latestRunStartedAt",
        "latestRunCompletedAt",
    ]
    .iter()
    .filter_map(|field| time(t, field))
    .max()?;
    let links = t["pullRequests"].as_array().map_or(&[][..], Vec::as_slice);
    if links.iter().any(|r| !r["snapshot"].is_object()) {
        return None;
    }
    let open = links.iter().any(|l| l["snapshot"]["state"] == "open");
    if !open {
        let merged = setting("sidebarAutoSettleOnMerge")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let anchor = time(t, "latestUserAuthoredMessageAt").max(time(t, "createdAt"))?;
        if let Some((when, state)) = links
            .iter()
            .filter_map(|l| {
                let v = &l["snapshot"];
                Some((
                    time(v, "mergedAt").or_else(|| time(v, "closedAt"))?,
                    v["state"].as_str()?,
                ))
            })
            .max_by_key(|pair| pair.0)
            && when >= anchor
            && (state == "closed" || state == "merged" && merged)
        {
            return Some(activity);
        }
    }
    if awareness::snoozed(t, now) {
        return None;
    }
    if (!links.is_empty() || !t["linkedPullRequest"].is_null() || !t["branchPullRequest"].is_null())
        && setting("sidebarAutoSettleKeepPullRequests").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let days = match setting("sidebarAutoSettleAfterDays") {
        None => 7.,
        Some(v) => v.as_f64()?.clamp(1., 90.),
    };
    let wake = time(t, "snoozedUntil")
        .filter(|until| *until <= now)
        .max(time(t, "lastSnoozeWakeAt"));
    let since = activity.max(wake.unwrap_or(activity));
    (since < now - (days * 86_400_000.) as i64).then_some(since)
}

fn sweep(host: &Host) -> Result<()> {
    let settings = host.database.settings()?;
    let snapshot = host.database.shell(false)?;
    let current = Utc::now().timestamp_millis();
    for t in snapshot["threads"].as_array().into_iter().flatten() {
        if host.shutdown.is_cancelled() {
            break;
        }
        let Some(at) =
            deadline(t, &settings, current).and_then(DateTime::<Utc>::from_timestamp_millis)
        else {
            continue;
        };
        let cmd = json!({"commandId":id(),"type":"thread.auto-settle","threadId":t["id"],"snapshotAt":t["updatedAt"],"settledAt":iso(at)});
        // The command rechecks the timestamp and eligibility under the write lock.
        let _ = host.command("orchestration.dispatchCommand", &cmd);
    }
    Ok(())
}

pub(crate) async fn service(host: Shared) {
    let mut settings = host.database.config_changes.subscribe();
    loop {
        let run = host.clone();
        let _ = tokio::task::spawn_blocking(move || sweep(&run)).await;
        tokio::select! {
            _=host.shutdown.cancelled()=>break,
            _=tokio::time::sleep(Duration::from_secs(60))=>{},
            _=settings.changed()=>{}
        }
    }
}

#[cfg(test)]
mod reorder_tests;
#[cfg(test)]
mod snooze_tests;
#[cfg(test)]
mod tag_tests;
