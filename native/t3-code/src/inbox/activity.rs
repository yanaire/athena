//! Keep display times independent of the sidebar's ordering and read receipts.
//! v0.1.15: client-runtime/state/{models,threadSort}.ts. Shell snapshots are
//! flat; search results can also carry a nested latestRun.
use super::{awareness::time, s, tr};
use serde_json::Value;

fn completed(t: &Value) -> Option<i64> {
    match t.get("latestRunId") {
        Some(Value::String(id)) if !id.is_empty() => {
            if t.get("latestRunCompletedAt").is_none()
                && matches!(
                    s(t, "status"),
                    "idle" | "completed" | "interrupted" | "failed" | "cancelled" | "rolled_back"
                )
            {
                // Only older snapshots *omitted* this field. Null means unknown.
                time(t, "updatedAt")
            } else {
                time(t, "latestRunCompletedAt")
            }
        }
        None => time(&t["latestRun"], "completedAt"),
        _ => None,
    }
}

pub(super) fn timestamp(t: &Value) -> Option<i64> {
    let run = match t.get("latestRunId") {
        Some(Value::String(id)) if !id.is_empty() => {
            time(t, "latestRunRequestedAt").max(time(t, "latestRunStartedAt"))
        }
        None => time(&t["latestRun"], "requestedAt").max(time(&t["latestRun"], "startedAt")),
        _ => None,
    };
    time(t, "latestUserMessageAt")
        .max(run)
        .max(completed(t))
        .or_else(|| time(t, "updatedAt"))
}

fn relative(at: i64, now: i64) -> String {
    // Only round the *clock*. 12:00:59 is still "now" at the 12:01 tick.
    let minute = now.saturating_sub(now.rem_euclid(60_000));
    let age = minute.saturating_sub(at).max(0) / 60_000;
    match age {
        0 => tr("now", "지금").to_owned(),
        1..60 => format!("{age}{}", tr("m", "분")),
        60..1440 => format!("{}{}", age / 60, tr("h", "시간")),
        _ => format!("{}{}", age / 1440, tr("d", "일")),
    }
}

pub(super) fn last(t: &Value, now: i64, settled: bool) -> (String, String) {
    let settled_at = if settled { time(t, "settledAt") } else { None };
    let Some(at) = settled_at.or_else(|| timestamp(t)) else {
        return Default::default();
    };
    let label = relative(at, now);
    let kind = if settled_at.is_some() {
        tr("Settled", "정리 시각")
    } else {
        tr("Last activity", "최근 활동")
    };
    let suffix = if label == tr("now", "지금") {
        ""
    } else {
        tr(" ago", " 전")
    };
    let detail = format!("{kind} {label}{suffix}");
    (label, detail)
}

fn working_start(t: &Value) -> Option<i64> {
    // A wake can continue earlier work. Explicit null must not restart the timer.
    if t.get("activityRunStartedAt").is_some() {
        return time(t, "activityRunStartedAt");
    }
    let latest = s(t, "latestRunId");
    if !latest.is_empty()
        && latest == s(t, "activeRunId")
        && t["latestRunCompletedAt"].is_null()
        && completed(t).is_none()
    {
        time(t, "latestRunStartedAt").or_else(|| time(t, "latestRunRequestedAt"))
    } else {
        None
    }
}

fn duration(at: i64, now: i64) -> String {
    let seconds = now.saturating_sub(at).max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds}{}", tr("s", "초")),
        60..3600 => format!("{}{}", seconds / 60, tr("m", "분")),
        _ => format!(
            "{}{} {}{}",
            seconds / 3600,
            tr("h", "시간"),
            seconds / 60 % 60,
            tr("m", "분")
        ),
    }
}

pub(super) fn elapsed(t: &Value, now: i64, waiting: bool) -> Option<String> {
    let start = if waiting {
        completed(t)
    } else {
        working_start(t)
    };
    start.map(|at| duration(at, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn activity_survives_title_edits_and_missing_or_invalid_timestamps() {
        crate::locale::activate(crate::locale::Language::Korean);
        let mut row = json!({
            "latestRunId":"run","latestUserMessageAt":"1970-01-01T09:04:00+09:00",
            "latestRunRequestedAt":"1970-01-01T00:01:00Z","latestRunStartedAt":"1970-01-01T00:02:00Z",
            "latestRunCompletedAt":"1970-01-01T00:03:00Z","updatedAt":"1970-01-01T00:05:00Z",
            "settledAt":"1970-01-01T00:06:00Z"
        });
        assert_eq!(last(&row, 420_000, true).0, "1분");
        row["settledAt"] = json!("bad");
        assert_eq!(last(&row, 420_000, true).0, "3분");
        for (field, minutes) in [
            ("latestUserMessageAt", 4),
            ("latestRunCompletedAt", 3),
            ("latestRunStartedAt", 2),
            ("latestRunRequestedAt", 1),
            ("updatedAt", 5),
        ] {
            assert_eq!(timestamp(&row), Some(minutes * 60_000));
            row[field] = json!("not a date");
        }
        assert_eq!(last(&row, 420_000, false), (String::new(), String::new()));
        let nested = json!({"latestRun":{"completedAt":"1970-01-01T00:03:00Z"},"updatedAt":"1970-01-01T00:06:00Z"});
        assert_eq!(timestamp(&nested), Some(180_000));
    }
    #[test]
    fn null_and_omitted_fields_are_not_the_same_legacy_run() {
        crate::locale::activate(crate::locale::Language::Korean);
        let mut row = json!({"status":"completed","latestRunId":"a","activeRunId":"a","latestRunRequestedAt":"1970-01-01T00:01:00Z","updatedAt":"1970-01-01T00:02:00Z"});
        assert_eq!(timestamp(&row), Some(120_000));
        assert_eq!(working_start(&row), None);
        row["latestRunCompletedAt"] = Value::Null;
        assert_eq!(timestamp(&row), Some(60_000));
        row["status"] = json!("running");
        assert_eq!(working_start(&row), Some(60_000));
        row["latestRunStartedAt"] = json!("1970-01-01T00:01:30Z");
        assert_eq!(working_start(&row), Some(90_000));
        row["activeRunId"] = json!("b");
        assert_eq!(working_start(&row), None);
        row["activityRunStartedAt"] = json!("1970-01-01T00:00:30Z");
        assert_eq!(working_start(&row), Some(30_000));
        row["activeRunId"] = json!("a");
        row["activityRunStartedAt"] = Value::Null;
        assert_eq!(working_start(&row), None);
        row["latestRunCompletedAt"] = json!("1970-01-01T00:00:40Z");
        assert_eq!(elapsed(&row, 42_000, true).as_deref(), Some("2초"));
        row["latestRunId"] = Value::Null;
        assert_eq!(timestamp(&row), Some(120_000));
    }
    #[test]
    fn minute_and_elapsed_boundaries_include_future_clock_skew() {
        crate::locale::activate(crate::locale::Language::Korean);
        assert_eq!(relative(59_000, 119_999), "지금");
        assert_eq!(relative(59_000, 120_000), "1분");
        for (minute, label) in [
            (-1, "지금"),
            (0, "지금"),
            (59, "59분"),
            (60, "1시간"),
            (1439, "23시간"),
            (1440, "1일"),
            (270 * 1440, "270일"),
        ] {
            assert_eq!(relative(0, minute * 60_000), label);
        }
        for (ms, label) in [
            (-1, "0초"),
            (0, "0초"),
            (59_999, "59초"),
            (60_000, "1분"),
            (3_599_999, "59분"),
            (3_600_000, "1시간 0분"),
            (7_260_000, "2시간 1분"),
        ] {
            assert_eq!(duration(0, ms), label);
        }
    }

    #[test]
    fn locale_changes_units_not_time_boundaries_or_settled_precedence() {
        crate::locale::activate(crate::locale::Language::English);
        for (minute, expected) in [
            (-1, "now"),
            (0, "now"),
            (1, "1m"),
            (59, "59m"),
            (60, "1h"),
            (1439, "23h"),
            (1440, "1d"),
            (270 * 1440, "270d"),
        ] {
            assert_eq!(relative(0, minute * 60_000), expected);
        }
        for (ms, expected) in [
            (-1, "0s"),
            (59_999, "59s"),
            (60_000, "1m"),
            (3_600_000, "1h 0m"),
            (7_260_000, "2h 1m"),
        ] {
            assert_eq!(duration(0, ms), expected);
        }
        let t = json!({"updatedAt":"1970-01-01T00:01:00Z","settledAt":"1970-01-01T00:02:00Z"});
        assert_eq!(last(&t, 120_000, false).1, "Last activity 1m ago");
        assert_eq!(last(&t, 120_000, true).1, "Settled now");
        crate::locale::activate(crate::locale::Language::Korean);
        assert_eq!(last(&t, 120_000, false).1, "최근 활동 1분 전");
        assert_eq!(last(&t, 120_000, true).1, "정리 시각 지금");
    }
}
