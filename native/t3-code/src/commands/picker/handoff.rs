//! Read only; not an authorization check. Pass the current thread projection,
//! not a shell row, and verify the surrounding visit and policy separately.
//! Reference: client-runtime/state/threadWorkflows.ts, threadSupportsProviderHandoff.
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Verdict {
    Allowed,
    /// The original returns false *for now*: no session for an active run.
    AwaitingSession,
    Denied,
    /// Incomplete or inconsistent local evidence. Do not invent a lock or permission.
    Unverified,
}

fn key(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty() && s.trim() == *s)
}

// Missing and explicitly null references carry different evidence.
fn reference<'a>(value: &'a Value, field: &str) -> Option<Option<&'a str>> {
    match value.get(field)? {
        Value::Null => Some(None),
        id => key(id).map(Some),
    }
}

fn unique(value: &Value) -> Option<&[Value]> {
    let rows = value.as_array()?;
    let mut seen = HashSet::new();
    rows.iter()
        .all(|row| key(&row["id"]).is_some_and(|id| seen.insert(id)))
        .then_some(rows)
}

pub(super) fn assess(projection: &Value, thread: &str, instance: &str) -> Verdict {
    resolve(projection, thread, instance).unwrap_or(Verdict::Unverified)
}

// This second question applies only to an independently verified activeRuntime.
// A held queue alone does not prove a runtime. An instance is not a driver,
// display name or continuation group. No model change is made here.
pub(super) fn started_change(
    projection: &Value,
    thread: &str,
    runtime_instance: &str,
    next: &str,
) -> Verdict {
    if next.is_empty() || next.trim() != next {
        return Verdict::Unverified;
    }
    match assess(projection, thread, runtime_instance) {
        Verdict::Unverified => Verdict::Unverified,
        _ if next == runtime_instance => Verdict::Allowed,
        transfer => transfer,
    }
}

fn resolve(p: &Value, thread: &str, instance: &str) -> Option<Verdict> {
    let t = &p["thread"];
    if key(&t["id"])? != thread
        || key(&t["providerInstanceId"])? != instance
        || key(&t["modelSelection"]["instanceId"])? != instance
    {
        return None;
    }
    let origin = match t.get("historyOrigin") {
        None => "native",
        Some(v) => key(v)?,
    };
    if !matches!(origin, "native" | "v1_import") {
        return None;
    }
    let runs = unique(&p["runs"])?;
    let threads = unique(&p["providerThreads"])?;
    let sessions = unique(&p["providerSessions"])?;
    let source_id = reference(t, "activeProviderThreadId")?;
    let mut active = None;
    for run in runs {
        if key(&run["threadId"])? != thread {
            return None;
        }
        match key(&run["status"])? {
            "preparing" | "starting" | "running" | "waiting" => active = Some(run),
            "queued" | "completed" | "interrupted" | "failed" | "cancelled" | "rolled_back" => {}
            _ => return None,
        }
    }
    let id = if let Some(run) = active {
        if key(&run["providerInstanceId"])? != instance {
            return None;
        }
        reference(run, "providerThreadId")?.or(source_id)
    } else {
        source_id
    };

    // Preserve the original order: active ID, first local attachment, then
    // last live session *only* when there is no explicit session reference.
    let mut attached = id.and_then(|id| threads.iter().find(|row| row["id"] == id));
    if attached.is_none() {
        for row in threads {
            if reference(row, "appThreadId")? == Some(thread)
                && reference(row, "providerSessionId")?.is_some()
            {
                attached = Some(row);
                break;
            }
        }
    }
    let session_id = if let Some(row) = attached {
        if key(&row["appThreadId"])? != thread || key(&row["providerInstanceId"])? != instance {
            return None;
        }
        reference(row, "providerSessionId")?
    } else {
        None
    };
    let mut session = None;
    for row in sessions {
        let live = match key(&row["status"])? {
            "stopped" | "error" => false,
            "starting" | "ready" | "running" | "waiting" => true,
            _ => return None,
        };
        // A directly linked stopped/error session still owns its capability.
        if session_id.map_or(live, |id| row["id"] == id) {
            session = Some(row);
        }
    }
    if let Some(row) = session {
        let driver = key(&row["driver"])?;
        if key(&row["providerInstanceId"])? != instance
            || attached.is_some_and(|source| source["driver"] != driver)
            || threads.iter().any(|other| {
                other["providerSessionId"] == row["id"]
                    && (other["appThreadId"] != thread || other["providerInstanceId"] != instance)
            })
        {
            return None;
        }
        return Some(
            if row["capabilities"]["sessions"]["supportsProviderSwitchingViaHandoff"].as_bool()? {
                Verdict::Allowed
            } else {
                Verdict::Denied
            },
        );
    }
    if active.is_some() {
        return Some(Verdict::AwaitingSession);
    }
    if origin == "v1_import"
        || runs.is_empty()
        || threads.iter().any(|row| {
            source_id.is_some_and(|id| row["id"] == id)
                && row["appThreadId"] == thread
                && row["providerInstanceId"] == instance
        })
    {
        Some(Verdict::Allowed)
    } else {
        Some(Verdict::Denied)
    }
}

#[cfg(test)]
mod tests;
