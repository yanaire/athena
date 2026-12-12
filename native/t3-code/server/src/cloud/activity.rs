//! Signed, opt-in activity. The relay receives only the explicit card
//! fields, never command output, approval arguments or failure messages.
use super::*;
use crate::awareness::{self, Phase};
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, HashMap};
use tokio::time::Instant;
type Rows = BTreeMap<String, Value>;
const CONFIRM: Duration = Duration::from_secs(5);

// Temporary triggers live only on this host connection while notifications
// are enabled. Streaming one response must not re-read every conversation.
fn sync_rows(host: &Host, rows: &mut Rows, initial: bool) -> Result<()> {
    host.database.read(|db|{
        if initial{
            db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS attention_changes(id TEXT PRIMARY KEY);
                CREATE TEMP TRIGGER IF NOT EXISTS attention_create AFTER INSERT ON main.threads BEGIN
                  INSERT INTO attention_changes VALUES(NEW.id) ON CONFLICT DO NOTHING; END;
                CREATE TEMP TRIGGER IF NOT EXISTS attention_update AFTER UPDATE OF summary ON main.threads BEGIN
                  INSERT INTO attention_changes VALUES(NEW.id) ON CONFLICT DO NOTHING; END;
                CREATE TEMP TRIGGER IF NOT EXISTS attention_delete AFTER DELETE ON main.threads BEGIN
                  INSERT INTO attention_changes VALUES(OLD.id) ON CONFLICT DO NOTHING; END;
                CREATE TEMP TRIGGER IF NOT EXISTS attention_project AFTER UPDATE OF data ON main.projects BEGIN
                  INSERT INTO attention_changes SELECT id FROM threads WHERE project=NEW.id ON CONFLICT DO NOTHING; END;
                INSERT OR IGNORE INTO attention_changes SELECT id FROM threads;")?;
            rows.clear();
        }
        let mut stmt=db.prepare("SELECT a.id,json_remove(t.summary,'$.latestVisibleMessage','$.guestShare'),p.data->>'title'
            FROM attention_changes a LEFT JOIN threads t ON a.id=t.id
            LEFT JOIN projects p ON t.project=p.id AND p.data->>'deletedAt' IS NULL")?;
        let mut changes=stmt.query([])?;
        while let Some(r)=changes.next()?{
            let id:String=r.get(0)?;
            let Some(title)=r.get::<_,Option<String>>(2)?else{rows.remove(&id);continue;};
            let mut summary:Value=serde_json::from_str(&r.get::<_,String>(1)?)?;
            if !summary["deletedAt"].is_null() || !summary["archivedAt"].is_null(){rows.remove(&id);continue;}
            summary["projectTitle"]=json!(title);
            rows.insert(id,summary);
        }
        db.execute("DELETE FROM attention_changes",[])?;
        Ok(())
    })
}

fn detach(host: &Host) {
    let _ = host.database.read(|db| {
        Ok(db.execute_batch(
            "
        DROP TRIGGER IF EXISTS temp.attention_project;
        DROP TRIGGER IF EXISTS temp.attention_delete;
        DROP TRIGGER IF EXISTS temp.attention_update;
        DROP TRIGGER IF EXISTS temp.attention_create;
        DROP TABLE IF EXISTS temp.attention_changes;",
        )?)
    });
}

fn stamp(v: &Value, key: &str) -> Option<DateTime<Utc>> {
    s(v, key).parse().ok()
}
pub(crate) fn snoozed(thread: &Value) -> bool {
    let Some(at) = stamp(thread, "latestRunCompletedAt") else {
        return false;
    };
    stamp(thread, "snoozedUntil").is_some_and(|until| at < until)
        && stamp(thread, "snoozedAt").is_none_or(|since| since <= at)
}

fn segment(id: &str) -> String {
    id.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

#[derive(Clone, Debug)]
struct Card {
    body: Value,
    identity: String,
}
impl Card {
    fn build(env: &str, row: &Value, child: Option<&Value>, phase: Phase) -> Self {
        let id = s(row, "id");
        let mut card = json!({"environmentId":env,"threadId":id,"projectTitle":row["projectTitle"],"threadTitle":row["title"],
            "modelTitle":row["modelSelection"]["model"],"phase":phase.key(),"headline":phase.headline(),
            "deepLink":format!("/threads/{}/{}",segment(env),segment(id))});
        match phase {
            Phase::Completed => card["detail"] = json!("Review the completed task."),
            Phase::Failed => card["detail"] = json!("The agent run failed."),
            _ => {}
        }
        let source = if phase.waiting() && row["pendingRuntimeRequest"].is_null() {
            child.unwrap_or(row)
        } else {
            row
        };
        let identity = format!(
            "{card}:{}:{}",
            s(row, "latestRunId"),
            s(&source["pendingRuntimeRequest"], "id")
        );
        let updated = stamp(row, "updatedAt")
            .max(stamp(source, "updatedAt"))
            .unwrap_or_else(Utc::now);
        card["updatedAt"] = json!(updated.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        Self {
            body: card,
            identity,
        }
    }
    fn clear() -> Self {
        Self {
            body: Value::Null,
            identity: String::new(),
        }
    }
}

struct Pending {
    card: Card,
    at: Instant,
    tries: u8,
}

#[derive(Default)]
struct Publication {
    sent: HashMap<String, String>,
    queued: BTreeMap<String, Pending>,
}
impl Publication {
    fn prepare(&mut self, env: &str, rows: &Rows, started: DateTime<Utc>, now: Instant) {
        let waits = awareness::child_waits(rows.values());
        let mut next = BTreeMap::new();
        for (id, row) in rows {
            let child = waits.get(id.as_str()).copied();
            let phase = awareness::phase(row, child);
            let live = self.sent.contains_key(id);
            if let Some(phase) = phase {
                if phase.finished()
                    && !live
                    && stamp(row, "latestRunCompletedAt").is_none_or(|time| time <= started)
                {
                    continue;
                }
                if phase == Phase::Completed && snoozed(row) {
                    continue;
                }
                next.insert(id.clone(), Card::build(env, row, child, phase));
            } else if row["settledOverride"] == "settled"
                && row["status"] == "completed"
                && let Some(pending) = self.queued.get(id)
                && pending.card.body["phase"] == "completed"
                && !snoozed(row)
            {
                // A just-settled completion is still confirmed once before
                // the subsequent clear, as long as no new turn superseded it.
                let card = Card::build(env, row, None, Phase::Completed);
                if pending.card.identity == card.identity {
                    next.insert(id.clone(), card);
                }
            }
        }
        for id in self.sent.keys() {
            next.entry(id.clone()).or_insert_with(Card::clear);
        }
        self.queued.retain(|id, _| next.contains_key(id));
        for (id, card) in next {
            if self.sent.get(&id) == Some(&card.identity) {
                self.queued.remove(&id);
                continue;
            }
            if self
                .queued
                .get(&id)
                .is_some_and(|item| item.card.identity == card.identity)
            {
                continue;
            }
            let confirm = card.body.is_null() || card.body["phase"] == "completed";
            self.queued.insert(
                id,
                Pending {
                    card,
                    at: if confirm { now + CONFIRM } else { now },
                    tries: 0,
                },
            );
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.queued.values().map(|p| p.at).min()
    }
    fn ready(&self) -> Option<String> {
        self.queued
            .iter()
            .filter(|(_, item)| item.at <= Instant::now())
            .min_by_key(|(_, item)| item.at)
            .map(|(id, _)| id.clone())
    }
    fn success(&mut self, id: &str) {
        let Some(entry) = self.queued.remove(id) else {
            return;
        };
        if entry.card.body.is_null() {
            self.sent.remove(id);
        } else {
            self.sent.insert(id.to_owned(), entry.card.identity);
        }
    }
    fn retry(&mut self, id: &str) {
        if let Some(item) = self.queued.get_mut(id) {
            let delay = if item.tries < 5 { 1 << item.tries } else { 60 };
            item.at = Instant::now() + Duration::from_secs(delay);
            item.tries = item.tries.saturating_add(1);
        }
    }
}

enum Outcome {
    Sent,
    Rejected,
    Pause(Duration),
}
async fn publish(
    host: &Host,
    client: &reqwest::Client,
    cfg: &Value,
    id: &str,
    card: &Card,
) -> Result<Outcome> {
    let path = format!(
        "{}/v1/environments/{}/threads/{}/agent-activity",
        required(cfg, "relayUrl")?,
        segment(&host.database.environment),
        segment(id)
    );
    let request = proof::activity(host, cfg, id, &card.body)?;
    let reply = client
        .post(path)
        .bearer_auth(required(cfg, "environmentCredential")?)
        .json(&request)
        .send()
        .await?;
    if matches!(reply.status().as_u16(), 401 | 403) {
        return Ok(Outcome::Rejected);
    }
    if reply.status().as_u16() == 429 {
        let header = reply
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok()?.parse::<u64>().ok());
        let payload = parse_body(reply, 8192).await.ok();
        let seconds = header
            .or_else(|| payload?["retryAfterSeconds"].as_u64())
            .unwrap_or(60)
            .clamp(1, 3600);
        return Ok(Outcome::Pause(Duration::from_secs(seconds)));
    }
    let value = body(reply).await?;
    ensure!(
        value["ok"] == true && value["deliveries"].is_array(),
        "Relay did not confirm notification"
    );
    Ok(Outcome::Sent)
}

async fn connected(host: &Host, started: DateTime<Utc>) -> Result<()> {
    if host
        .database
        .record(STATE, OPTIONS)?
        .is_none_or(|p| p["publishAgentActivity"] != true)
    {
        return Ok(());
    }
    let cfg = config(host)?;
    if cfg["revoked"] == true || !cfg.is_object() {
        return Ok(());
    }
    let client = http_client(12)?;
    let mut epoch = host.database.changes.subscribe();
    let mut rows = Rows::new();
    sync_rows(host, &mut rows, true)?;
    let mut publication = Publication::default();
    loop {
        if epoch.has_changed().unwrap_or(false) {
            epoch.borrow_and_update();
            sync_rows(host, &mut rows, false)?;
        }
        publication.prepare(&host.database.environment, &rows, started, Instant::now());
        if let Some(id) = publication.ready() {
            match publish(host, &client, &cfg, &id, &publication.queued[&id].card).await {
                Ok(Outcome::Sent) => publication.success(&id),
                Ok(Outcome::Rejected) => return Ok(()),
                Ok(Outcome::Pause(delay)) => tokio::time::sleep(delay).await,
                Err(_) => publication.retry(&id),
            }
            continue;
        }
        let delay = async {
            if let Some(at) = publication.deadline() {
                tokio::time::sleep_until(at).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            _=epoch.changed()=>{sync_rows(host,&mut rows,false)?;}
            _=delay=>{}
        }
    }
}

pub(super) async fn service(host: &Host) {
    let started = Utc::now();
    loop {
        let session = async {
            if connected(host, started).await.is_err() {
                tokio::time::sleep(Duration::from_secs(15)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>{detach(host);return;}
            _=host.connect.activity.notified()=>{}
            _=session=>{}
        }
        detach(host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Value {
        json!({"id":"a/b+","projectTitle":"Project","title":"Run","modelSelection":{"model":"model"},
            "status":"completed","latestRunId":"1","latestRunCompletedAt":"2026-12-12T03:30:05Z",
            "updatedAt":"2026-12-12T03:30:05Z","lastError":"do not publish this",
            "latestVisibleMessage":{"text":"private response"}})
    }
    #[test]
    fn terminal_state_is_confirmed_once_and_failure_detail_is_not_forwarded() {
        let start = "2026-12-12T03:30:00Z".parse().unwrap();
        let mut p = Publication::default();
        let now = Instant::now();
        let mut rows = Rows::from([("a/b+".to_owned(), row())]);
        p.prepare("a b", &rows, start, now);
        assert_eq!(p.deadline(), Some(now + CONFIRM));
        let pending = &p.queued["a/b+"].card;
        assert_eq!(pending.body["deepLink"], "/threads/a%20b/a%2Fb%2B");
        assert!(!pending.body.to_string().contains("private"));
        rows.get_mut("a/b+").unwrap()["status"] = json!("running");
        p.prepare("a b", &rows, start, now);
        assert_eq!(p.deadline(), Some(now));
        p.success("a/b+");
        rows.get_mut("a/b+").unwrap()["updatedAt"] = json!(crate::now());
        p.prepare("a b", &rows, start, now);
        assert!(p.queued.is_empty());
        rows.get_mut("a/b+").unwrap()["status"] = json!("failed");
        p.prepare("a b", &rows, start, now);
        assert_eq!(
            p.queued["a/b+"].card.body["detail"],
            "The agent run failed."
        );
        assert!(
            !p.queued["a/b+"]
                .card
                .body
                .to_string()
                .contains("do not publish")
        );
        p.success("a/b+");
        p.prepare("a b", &Rows::new(), start, now);
        assert_eq!(p.deadline(), Some(now + CONFIRM));
        assert!(p.queued["a/b+"].card.body.is_null());
    }
    #[test]
    fn suppresses_old_and_snoozed_completions() {
        let mut t = row();
        let mut p = Publication::default();
        let env = "local";
        p.prepare(
            env,
            &Rows::from([("t".into(), t.clone())]),
            "2026-12-12T03:31:00Z".parse().unwrap(),
            Instant::now(),
        );
        assert!(p.queued.is_empty());
        t["snoozedUntil"] = json!("2026-12-12T03:32:00Z");
        t["snoozedAt"] = json!("2026-12-12T03:30:00Z");
        assert!(snoozed(&t));
        t["snoozedAt"] = json!("2026-12-12T03:31:00Z");
        assert!(!snoozed(&t));
    }
}
