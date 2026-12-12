//! History cursors describe a boundary in the projected sequence. Appends
//! preserve cursors while an unrelated thread or a rewind invalidates them.
use super::*;
use std::collections::HashSet;

const PAGE: usize = 100;
fn cursor(thread: &str, items: &[Value], before: usize) -> Option<String> {
    let row = items.get(before.checked_sub(1)?)?;
    let fingerprint =
        crate::digest(json!([thread, row["sourceThreadId"], row["item"]["id"]]).to_string());
    Some(format!("v1-{before}-{}", &fingerprint[..24]))
}
fn ids<'a>(items: &'a [Value], field: &str) -> HashSet<&'a str> {
    items
        .iter()
        .filter_map(|row| row["item"][field].as_str())
        .collect()
}
fn correlated<'a>(rows: &'a [Value], items: &[Value], field: &str) -> Vec<&'a Value> {
    let data = ids(items, field);
    rows.iter()
        .filter(|row| row["id"].as_str().is_some_and(|id| data.contains(id)))
        .collect()
}
fn page(thread: &str, projection: &Projection, seq: i64, token: &str) -> Result<Value> {
    let all = projection.rows("visibleTurnItems");
    let end = token
        .split('-')
        .nth(1)
        .and_then(|s| s.parse::<usize>().ok())
        .context("Invalid history cursor")?;
    ensure!(
        cursor(thread, all, end).as_deref() == Some(token),
        "Expired history cursor"
    );
    let start = end.saturating_sub(PAGE);
    let slice = &all[start..end];
    let mut result = json!({"snapshotSequence":seq,"items":slice,"nextCursor":cursor(thread,all,start),"hasMoreHistory":start>0,
        "messages":correlated(projection.rows("messages"),slice,"messageId"),
        "subagents":correlated(projection.rows("subagents"),slice,"subagentId")});
    if all[..start]
        .iter()
        .any(|row| row["item"]["type"] == "user_message" && row["item"]["createdBy"] == "user")
    {
        result["hasEarlierUserMessage"] = json!(true);
    }
    Ok(result)
}
impl Database {
    pub(crate) fn history_page(&self, thread: &str, token: &str) -> Result<Value> {
        self.read(|db| page(thread, &Projection::load(db, thread)?, sequence(db)?, token))
    }

    pub(crate) fn bounded(&self, thread: &str) -> Result<Value> {
        self.window(thread, PAGE, usize::MAX)
    }
    pub(crate) fn window(&self, thread: &str, limit: usize, turns: usize) -> Result<Value> {
        let mut detail = self.detail(thread)?;
        let projection = &mut detail["projection"];
        let last = projection["turnItems"]
            .as_array()
            .and_then(|a| a.last())
            .map(|r| r["ordinal"].clone());
        let visible = projection["visibleTurnItems"]
            .as_array_mut()
            .context("Invalid timeline")?;
        let mut start = visible.len().saturating_sub(limit);
        if turns != usize::MAX
            && let Some((idx, _)) = visible
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, row)| row["item"]["type"] == "user_message")
                .nth(turns.saturating_sub(1))
        {
            start = start.max(idx);
        }
        let token = cursor(thread, visible, start);
        if start > 0 {
            visible.drain(..start);
            let rows = projection["visibleTurnItems"].take();
            let kept = rows.as_array().unwrap();
            let turn_ids = ids(kept, "id");
            let messages = ids(kept, "messageId");
            let agents = ids(kept, "subagentId");
            for (name, set) in [
                ("turnItems", turn_ids),
                ("messages", messages),
                ("subagents", agents),
            ] {
                if let Some(items) = projection[name].as_array_mut() {
                    items.retain(|v| {
                        v["id"].as_str().is_some_and(|id| set.contains(id))
                            || v["streaming"] == true
                            || v.get("completedAt").is_some_and(Value::is_null)
                                && name != "turnItems"
                    });
                }
            }
            projection["visibleTurnItems"] = rows;
        }
        detail["historyCursor"] = json!(token);
        detail["hasMoreHistory"] = json!(start > 0);
        detail["latestLocalTurnOrdinal"] = json!(last);
        Ok(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursors_survive_appends_and_reject_foreign_or_stale_rows() {
        let rows = (0..209)
            .map(|n| json!({"position":n,"item":{"id":format!("t{n}"),"messageId":n.to_string()}}))
            .collect::<Vec<_>>();
        let token = cursor("thread", &rows, 105).unwrap();
        let mut p = Projection(
            json!({"visibleTurnItems":rows,"messages":[{"id":"4"},{"id":"5"},{"id":"105"}]}),
        );
        let first = page("thread", &p, 42, &token).unwrap();
        assert_eq!(first["items"][0]["position"], 5);
        assert_eq!(first["messages"], json!([{"id":"5"}]));
        let second = page("thread", &p, 42, first["nextCursor"].as_str().unwrap()).unwrap();
        assert_eq!(second["items"].as_array().unwrap().len(), 5);
        assert!(second["nextCursor"].is_null());
        assert!(page("another", &p, 42, &token).is_err());
        p.0["visibleTurnItems"][104]["item"]["id"] = json!("replaced");
        assert!(page("thread", &p, 43, &token).is_err());
    }
}
