use super::*;
use axum::response::{
    IntoResponse, Response, Sse,
    sse::{Event, KeepAlive},
};
use std::{convert::Infallible, time::Duration as StdDuration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
pub(super) fn item<'a>(p: &'a Projection, id: &str) -> Result<&'a Value> {
    p.rows("visibleTurnItems")
        .iter()
        .map(|row| &row["item"])
        .find(|v| v["id"] == id)
        .context("unavailable")
}
pub(super) fn hide_body(row: &mut Value) {
    if row["type"] == "file_change"
        && let Some(data) = row.as_object_mut()
    {
        for key in ["diffStr", "newStr", "oldStr", "patch", "diff"] {
            data.remove(key);
        }
    }
    if row["type"] == "dynamic_tool"
        && let Some(name) = row["toolName"].as_str()
        && (name.ends_with("request_secret") || name.ends_with("request_input"))
        && let Some(data) = row.as_object_mut()
    {
        data.remove("input");
        data.remove("output");
    }
}
fn hide_rows(items: &mut Value) {
    if let Some(items) = items.as_array_mut() {
        for row in items {
            hide_body(&mut row["item"]);
        }
    }
}
pub(super) fn history(host: &Host, guest: &Guest, cursor: &str) -> Result<Value> {
    let mut data = host
        .database
        .history_page(&guest.thread, cursor)
        .context("unavailable")?;
    guest.read(host)?;
    hide_rows(&mut data["items"]);
    Ok(data)
}
fn model(host: &Host, t: &Value) -> Value {
    let selection = &t["modelSelection"];
    let mut label = json!({"name":selection["model"],"driver":null});
    if let Some(provider) = host
        .providers()
        .unwrap_or_default()
        .iter()
        .find(|v| v["instanceId"] == selection["instanceId"])
    {
        label["driver"] = provider["driver"].clone();
        if let Some(model) = rows(provider, "models")
            .iter()
            .find(|m| m["slug"] == selection["model"])
        {
            for field in ["name", "shortName", "subProvider"] {
                if !s(model, field).is_empty() {
                    label[field] = model[field].clone();
                }
            }
        }
    }
    label
}
// Match T3's omitLocalVisibleTurnItems on the wire only. After a SQLite
// round trip there is no shared object identity: require the same local
// source, ID and entire redacted value, in order, or keep the full snapshot.
fn compact_snapshot(snapshot: &mut Value) {
    let p = &snapshot["projection"];
    let thread = s(&p["thread"], "id");
    let turns = rows(p, "turnItems");
    let mut omitted = 0;
    for row in rows(p, "visibleTurnItems") {
        if row["visibility"] != "local" && row["sourceThreadId"] != thread {
            continue;
        }
        let item = &row["item"];
        if thread.is_empty()
            || row["sourceThreadId"] != thread
            || item["threadId"] != thread
            || s(item, "id").is_empty()
            || row["sourceItemId"] != item["id"]
            || turns.get(omitted) != Some(item)
        {
            return;
        }
        omitted += 1;
    }
    if omitted > 0
        && let Some(items) = snapshot["projection"]["turnItems"].as_array_mut()
    {
        items.drain(..omitted);
        snapshot["turnItemsOmitLocalVisible"] = json!(true);
    }
}

const BUFFERED_FRAMES: usize = 4;

struct Feed {
    host: Shared,
    guest: Guest,
    stop: CancellationToken,
    command: Option<String>,
    compact_turn_items: bool,
    last_view: Value,
    last_hash: String,
    selection: Value,
    label: Value,
    until: OffsetDateTime,
}
impl Feed {
    fn frames(&mut self) -> Result<Vec<Value>> {
        let Self { host, guest, .. } = self;
        if let Some(key) = self.command.as_deref() {
            let p = guest.read(host)?;
            let item = item(&p, key)?;
            ensure!(item["type"] == "command_execution", "unavailable");
            let frame = json!({"kind":"replace","text":s(item,"output"),"truncated":item["truncated"]==true,
                "running":item["completedAt"].is_null()});
            if self.last_view == frame {
                return Ok(vec![]);
            }
            self.last_view = frame.clone();
            return Ok(vec![frame]);
        }
        let mut window = host.database.window(&guest.thread, 600, 20)?;
        let projection = &mut window["projection"];
        let thread = &projection["thread"];
        let share = &thread["guestShare"];
        ensure!(
            host.database.read(enabled)? && share["guestName"].is_string(),
            "inactive"
        );
        guest.authorize(host, thread)?;
        let mut frames = Vec::new();
        if self.selection != thread["modelSelection"] {
            self.selection = thread["modelSelection"].clone();
            self.label = model(host, thread);
        }
        let view = json!({"shareId":guest.share,"guestName":share["guestName"],"messages":share["messages"],
            "title":thread["title"],"expiresAt":share["expiresAt"],"model":self.label});
        if self.last_view != view {
            self.last_view = view.clone();
            frames.push(json!({"type":"view","view":view}));
        }
        if let Some(items) = projection["turnItems"].as_array_mut() {
            for row in items {
                hide_body(row);
            }
        }
        hide_rows(&mut projection["visibleTurnItems"]);
        let hash = crate::digest(projection.to_string());
        if self.last_hash != hash {
            self.last_hash = hash;
            if self.compact_turn_items {
                compact_snapshot(&mut window);
            }
            frames.push(json!({"type":"thread","item":window}));
        }
        Ok(frames)
    }
    // A failed read, disabled sharing, or interrupted tunnel ends the HTTP
    // response quietly so the client can try again. Only a confirmed loss of
    // this link (including archive/delete, which clear guestShare) or expiry
    // ends the guest session. Never send this sentinel on command streams.
    fn ended(&self) -> bool {
        if self.command.is_some()
            || self.stop.is_cancelled()
            || self.host.shutdown.is_cancelled()
            || self.host.connect.hostname().as_ref() != Some(&self.guest.hostname)
        {
            return false;
        }
        self.host.database.read(|db| {
            if !enabled(db)? {
                return Ok(false);
            }
            // Unlike the normal window query this also sees a soft-deleted
            // thread. Do not fetch any message bodies after revocation.
            let (share, expiry): (Option<String>, Option<String>) = db.query_row(
                "SELECT summary->>'$.guestShare.id', summary->>'$.guestShare.expiresAt' FROM threads WHERE id=?",
                [&self.guest.thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok(share.as_ref() != Some(&self.guest.share)
                || expiry.as_deref().is_some_and(|v| OffsetDateTime::parse(v, &Rfc3339)
                    .is_ok_and(|until| until <= OffsetDateTime::now_utc())))
        }).unwrap_or(false)
    }

    // A stalled consumer must not delay revocation or host shutdown. Keep
    // the normal send deadline and recheck access before resuming a write.
    async fn send(&self, tx: &mpsc::Sender<Event>, frame: Event) -> bool {
        if self.stop.is_cancelled() || self.host.shutdown.is_cancelled() {
            return false;
        }
        let frame = match tx.try_send(frame) {
            Ok(()) => return true,
            Err(mpsc::error::TrySendError::Closed(_)) => return false,
            Err(mpsc::error::TrySendError::Full(frame)) => frame,
        };
        let mut changes = self.host.database.changes.subscribe();
        let mut settings = self.host.database.config_changes.subscribe();
        let mut facts = self.host.connect.facts();
        let remaining = (self.until - OffsetDateTime::now_utc())
            .as_seconds_f64()
            .clamp(0., 10.);
        let deadline = tokio::time::sleep(StdDuration::from_secs_f64(remaining));
        tokio::pin!(deadline);
        loop {
            if self.guest.read(&self.host).is_err() {
                return false;
            }
            tokio::select! {
                biased;
                _ = self.stop.cancelled() => return false,
                _ = self.host.shutdown.cancelled() => return false,
                _ = &mut deadline => return false,
                permit = tx.reserve() => {
                    let Ok(permit) = permit else { return false; };
                    if self.guest.read(&self.host).is_err() {
                        return false;
                    }
                    permit.send(frame);
                    return true;
                }
                _ = changes.changed() => {},
                _ = settings.changed() => {},
                _ = facts.changed() => {},
            }
        }
    }

    async fn run(
        mut self,
        tx: mpsc::Sender<Event>,
        mut changes: tokio::sync::watch::Receiver<i64>,
        initial: Vec<Value>,
    ) {
        let mut settings = self.host.database.config_changes.subscribe();
        let mut facts = self.host.connect.facts();
        // Reserve exactly one non-data slot before the first snapshot: the
        // producer can finish even if all four data slots are occupied.
        let Ok(terminal) = tx.try_reserve() else {
            return;
        };
        if self.host.connect.hostname().as_ref() != Some(&self.guest.hostname)
            || !self.host.database.read(enabled).unwrap_or(false)
        {
            return;
        }
        let mut opening = Some(initial);
        'feed: loop {
            let frames = if let Some(data) = opening.take() {
                data
            } else {
                let remaining = (self.until - OffsetDateTime::now_utc())
                    .as_seconds_f64()
                    .clamp(0., 30.);
                tokio::select! {
                    _=tx.closed()=>return,
                    _=self.host.shutdown.cancelled()=>return,
                    _=self.stop.cancelled()=>return,
                    _=changes.changed()=>{},
                    _=settings.changed()=>{},
                    _=facts.changed()=>{},
                    _=tokio::time::sleep(StdDuration::from_secs_f64(remaining))=>{}
                }
                let Ok(data) = self.frames() else {
                    break;
                };
                data
            };
            for item in frames {
                let Ok(data) = Event::default().json_data(item) else {
                    return;
                };
                if !self.send(&tx, data).await {
                    break 'feed;
                }
            }
            if self.command.is_some() && self.last_view["running"] == false {
                return;
            }
        }
        if self.ended() {
            terminal.send(Event::default().data(r#"{"type":"ended"}"#));
        }
    }
}
pub(super) fn stream(
    host: Shared,
    guest: Guest,
    stop: CancellationToken,
    p: &Projection,
    command: Option<String>,
    compact_turn_items: bool,
) -> Result<Response> {
    let changes = host.database.changes.subscribe();
    let until = OffsetDateTime::parse(
        required(&p.0["thread"]["guestShare"], "expiresAt")?,
        &Rfc3339,
    )?;
    let mut feed = Feed {
        host,
        guest,
        command,
        compact_turn_items,
        stop,
        until,
        last_hash: String::new(),
        last_view: Value::Null,
        selection: Value::Null,
        label: Value::Null,
    };
    let initial = feed.frames()?;
    let (tx, rx) = mpsc::channel(BUFFERED_FRAMES + 1);
    tokio::spawn(feed.run(tx, changes, initial));
    let output = futures_util::stream::unfold(rx, |mut rx| async move {
        let frame = rx.recv().await?;
        Some((Ok::<_, Infallible>(frame), rx))
    });
    Ok(Sse::new(output)
        .keep_alive(
            KeepAlive::new()
                .interval(StdDuration::from_secs(15))
                .text("ping"),
        )
        .into_response())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_only_exact_local_prefix_and_preserve_the_suffix() {
        let local = json!({"id":"a","threadId":"child","text":"hello"});
        let suffix = json!({"id":"b","threadId":"child","text":"pending"});
        let mut snapshot = json!({"kind":"snapshot","historyCursor":"older","projection":{
            "thread":{"id":"child"},"turnItems":[local,suffix],"visibleTurnItems":[
                {"sourceThreadId":"parent","sourceItemId":"p","visibility":"inherited","item":{"id":"p","threadId":"parent"}},
                {"sourceThreadId":"child","sourceItemId":"a","visibility":"local","item":local}
            ]
        }});
        let before = snapshot.clone();
        compact_snapshot(&mut snapshot);
        assert_eq!(snapshot["turnItemsOmitLocalVisible"], true);
        assert_eq!(snapshot["projection"]["turnItems"], json!([suffix]));
        assert_eq!(
            snapshot["projection"]["visibleTurnItems"],
            before["projection"]["visibleTurnItems"]
        );
        assert_eq!(snapshot["historyCursor"], "older");

        // Same ID alone is insufficient. Even a late mismatch must leave
        // the first (matching) item in the full, unmarked snapshot.
        let mut mismatch = before.clone();
        mismatch["projection"]["visibleTurnItems"]
            .as_array_mut()
            .unwrap()
            .push(
                json!({"sourceThreadId":"child","sourceItemId":"b","visibility":"local",
                "item":{"id":"b","threadId":"child","text":"different"}}),
            );
        let mut inherited = before.clone();
        inherited["projection"]["visibleTurnItems"]
            .as_array_mut()
            .unwrap()
            .truncate(1);
        let mut wrong_source = before;
        wrong_source["projection"]["visibleTurnItems"][1]["sourceThreadId"] = json!("parent");
        for mut candidate in [mismatch, inherited, wrong_source] {
            let original = candidate.clone();
            compact_snapshot(&mut candidate);
            assert_eq!(candidate, original);
        }
    }

    #[test]
    fn diffs_excluded_from_both_item_forms() {
        let mut item = json!({"type":"file_change","diffStr":"text","oldStr":"secret","newStr":"after","fileName":"src/main.rs"});
        let mut visible = json!([{"item":item}]);
        hide_body(&mut item);
        hide_rows(&mut visible);
        assert_eq!(item, json!({"type":"file_change","fileName":"src/main.rs"}));
        assert_eq!(visible[0]["item"], item);
    }
}
