//! Compact sidebar time is the last real activity, not when the thread was
//! renamed, pinned or otherwise edited. See client-runtime/state/threadSort.ts
//! and presentThreadShell in models.ts at v0.1.15.
use crate::{awareness::time, s};
use serde_json::Value;

pub fn timestamp(thread: &Value) -> Option<i64> {
    let user = time(thread, "latestUserMessageAt");
    let run = match thread.get("latestRunId") {
        Some(Value::String(id)) if !id.is_empty() => {
            // A missing field on a legacy terminal run meant it finished at
            // updatedAt. Explicit null is a known absence, not that fallback.
            let completion = if thread.get("latestRunCompletedAt").is_none()
                && matches!(
                    s(thread, "status"),
                    "idle" | "completed" | "interrupted" | "failed" | "cancelled" | "rolled_back"
                ) {
                time(thread, "updatedAt")
            } else {
                time(thread, "latestRunCompletedAt")
            };
            time(thread, "latestRunRequestedAt")
                .max(time(thread, "latestRunStartedAt"))
                .max(completion)
        }
        None => {
            let run = &thread["latestRun"];
            time(run, "requestedAt")
                .max(time(run, "startedAt"))
                .max(time(run, "completedAt"))
        }
        _ => None,
    };
    user.max(run).or_else(|| time(thread, "updatedAt"))
}

pub fn compact_label(at_ms: i64, now_ms: i64) -> String {
    // The original passes the start of the current minute as its clock.
    // Do not round the activity itself, or 12:00:59 becomes 1m at 12:01:00.
    let minute_start = now_ms.saturating_sub(now_ms.rem_euclid(60_000));
    let minutes = minute_start.saturating_sub(at_ms).max(0) / 60_000;
    match minutes {
        0 => "지금".into(),
        1..60 => format!("{minutes}분"),
        60..1440 => format!("{}시간", minutes / 60),
        _ => format!("{}일", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn title_edits_do_not_bump_the_last_message_or_run() {
        let mut thread = json!({
            "latestUserMessageAt": "1970-01-01T09:00:04+09:00",
            "latestRunId":"one",
            "latestRunRequestedAt": "1970-01-01T00:00:01Z",
            "latestRunStartedAt":"1970-01-01T00:00:02Z",
            "latestRunCompletedAt":"1970-01-01T00:00:03Z",
            "updatedAt": "1970-01-01T00:00:05Z",
        });
        for (key, expected) in [
            ("latestUserMessageAt", 4),
            ("latestRunCompletedAt", 3),
            ("latestRunStartedAt", 2),
            ("latestRunRequestedAt", 1),
            ("updatedAt", 5),
        ] {
            assert_eq!(timestamp(&thread), Some(expected * 1000));
            thread[key] = json!("not a date");
        }
        assert_eq!(timestamp(&thread), None);
    }

    #[test]
    fn legacy_terminal_completion_fallback_is_not_explicit_null() {
        let mut row = json!({"latestRunId":"one","status":"completed",
            "latestRunStartedAt":"1970-01-01T00:00:01Z","updatedAt":"1970-01-01T00:00:05Z"});
        for status in [
            "idle",
            "completed",
            "interrupted",
            "failed",
            "cancelled",
            "rolled_back",
        ] {
            row["status"] = json!(status);
            assert_eq!(timestamp(&row), Some(5000));
        }
        row["status"] = json!("running");
        assert_eq!(timestamp(&row), Some(1000));
        row["status"] = json!("completed");
        row["latestRunCompletedAt"] = Value::Null;
        assert_eq!(timestamp(&row), Some(1000));
        row["latestRunId"] = Value::Null;
        assert_eq!(timestamp(&row), Some(5000));
    }

    #[test]
    fn projected_run_objects_also_choose_the_latest_activity() {
        let row = json!({"latestUserMessageAt":"1970-01-01T00:00:04Z",
            "latestRun":{"requestedAt":"1970-01-01T00:00:05Z","startedAt":null,
            "completedAt":"1970-01-01T00:00:06Z"},"updatedAt":"1970-01-01T00:00:09Z"});
        assert_eq!(timestamp(&row), Some(6000));
        assert_eq!(timestamp(&Value::Null), None);
    }

    #[test]
    fn compact_time_follows_minute_ticks_and_clamps_future_clock_skew() {
        assert_eq!(compact_label(59_000, 119_999), "지금");
        assert_eq!(compact_label(59_000, 120_000), "1분");
        assert_eq!(compact_label(1, 0), "지금");
        for (minutes, label) in [
            (0, "지금"),
            (59, "59분"),
            (60, "1시간"),
            (1439, "23시간"),
            (1440, "1일"),
            (270 * 1440, "270일"),
        ] {
            assert_eq!(compact_label(0, minutes * 60_000), label);
        }
    }
}
