//! Read receipts do not reorder a conversation. Advance only the read
//! watermark, and coalesce repeated opens when ranking recent results.
use super::*;
use crate::schedule::clock::{date, iso};
use chrono::{DateTime, TimeDelta, Utc};

const DAY: i64 = 86_400_000;
fn picked(query: &str) -> String {
    let text = query.trim();
    let text = if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        &text[1..text.len() - 1]
    } else {
        text
    };
    let folded = text
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    let mut units = 0;
    folded
        .chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 32
        })
        .collect::<String>()
        .trim()
        .to_owned()
}
fn open_stats(previous: &Value, at: i64, query: &str) -> Value {
    let pick = picked(query);
    let mut picks = Vec::new();
    if !pick.is_empty() {
        picks.push(json!({"at":at,"query":pick}));
    }
    picks.extend(
        previous["picks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| {
                v["at"].as_i64().is_some_and(|ts| ts >= at - 21 * DAY) && v["query"] != pick
            })
            .take(3 - picks.len())
            .cloned(),
    );
    let opened = previous["openedAt"].as_i64().unwrap_or(at).max(at);
    let last = previous["scoredAt"]
        .as_i64()
        .or_else(|| previous["openedAt"].as_i64());
    let old = previous["score"].as_f64().unwrap_or_default();
    let (score, scored) = match last {
        Some(prev) if at.saturating_sub(prev) < 600_000 => (old, prev),
        Some(prev) => (
            1. + old * 2_f64.powf(-(at.saturating_sub(prev) as f64) / (14 * DAY) as f64),
            at,
        ),
        None => (1., at),
    };
    let mut result = json!({"openedAt":opened,"score":score,"picks":picks});
    if opened != scored {
        result["scoredAt"] = json!(scored);
    }
    result
}

pub(crate) fn visit(db: &Connection, thread: &str, input: &Value) -> Result<()> {
    let summary: String = db
        .query_row(
            "SELECT summary FROM threads t JOIN projects p ON t.project=p.id WHERE t.id=?
        AND summary->>'deletedAt' IS NULL AND p.data->>'deletedAt' IS NULL",
            [thread],
            |r| r.get(0),
        )
        .context("Unknown thread")?;
    let row: Value = serde_json::from_str(&summary)?;
    let mut patch = json!({});
    let at = Utc::now();
    if input["type"] == "thread.mark-unread" {
        let completed = date(
            required(&row, "latestRunCompletedAt").context("No completed run to mark unread")?,
        )?;
        patch["lastVisitedAt"] = json!(iso(completed
            .checked_sub_signed(TimeDelta::milliseconds(1))
            .context("Invalid completion date")?));
        if let Some(until) = row["snoozedUntil"]
            .as_str()
            .and_then(|v| v.parse::<DateTime<Utc>>().ok())
            && until <= at
        {
            patch["snoozedUntil"] = Value::Null;
            patch["snoozedAt"] = Value::Null;
            patch["lastSnoozeWakeAt"] = json!(iso(until));
        }
    } else {
        let visited = date(required(input, "visitedAt")?)?;
        if row["lastVisitedAt"]
            .as_str()
            .and_then(|s| date(s).ok())
            .is_none_or(|last| visited > last)
        {
            patch["lastVisitedAt"] = json!(visited);
        }
        if flag(input, "opened") {
            let query = input["searchQuery"].as_str().unwrap_or("");
            ensure!(query.encode_utf16().count() <= 200, "Search query too long");
            patch["opens"] = open_stats(&row["opens"], at.timestamp_millis(), query);
        }
    }
    if patch == json!({}) {
        return Ok(());
    }
    // json_patch removes nulls. Explicit nullable fields are part of the
    // shell contract, so use json_set instead.
    for (field, value) in patch.as_object().unwrap() {
        db.execute("UPDATE threads SET data=json_set(data,?1,json(?2)),summary=json_set(summary,?3,json(?2)) WHERE id=?4",
            params![format!("$.thread.{field}"),value.to_string(),format!("$.{field}"),thread])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_stats_decay_and_coalesce() {
        let now = 22 * DAY;
        let stats = open_stats(&Value::Null, now, "  Upl    🗂  ");
        assert_eq!(stats["picks"][0]["query"], "upl 🗂");
        let next = open_stats(&stats, now + 60_000, "UploadThing");
        assert_eq!(next["score"], json!(1.));
        assert_eq!(next["scoredAt"], now);
        assert_eq!(next["openedAt"], now + 60_000);
        let again = open_stats(&next, now + 14 * DAY, "uploadthing");
        assert_eq!(again["score"], json!(1.5));
        assert_eq!(again["picks"].as_array().unwrap().len(), 2);
        assert_eq!(open_stats(&again, now + 36 * DAY, "")["picks"], json!([]));
        assert_eq!(picked(&format!("{}🙂", "a".repeat(31))), "a".repeat(31));
    }
}
