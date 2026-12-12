//! A guest can propose content. Only the owner command path can enqueue
//! a turn, and it derives the message and its attribution from SQLite.
use crate::{
    Host, Shared,
    db::{Database, Projection, records},
    id, now, required, timestamp, vault,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::Mac;
use rusqlite::Connection;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
mod files;
mod http;
mod view;
pub(crate) use http::routes;

const KEY: &str = "guest-share-signing-key";
const RELEASE: &str = "guest-release";
const FILE_LIMIT: usize = 10 * 1024 * 1024;

fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}
fn messages(share: &Value) -> &[Value] {
    rows(share, "messages")
}
fn pending(share: &Value) -> impl Iterator<Item = &Value> {
    messages(share).iter().filter(|m| m["status"] == "pending")
}

pub(crate) fn failure(error: &anyhow::Error) -> Value {
    let msg = error.to_string();
    let reason = match msg.as_str() {
        "disabled" | "connect_unavailable" | "thread_unavailable" | "changed" => msg.as_str(),
        _ => "read_failed",
    };
    json!({"_tag":"GuestShareCreateError","reason":reason})
}
fn mac(host: &Host, tag: &str, text: &str) -> Result<Vec<u8>> {
    Ok(vault::mac(host, KEY, tag, text)?
        .finalize()
        .into_bytes()
        .to_vec())
}
fn signed(host: &Host, tag: &str, text: &str, len: usize) -> Result<String> {
    Ok(format!(
        "{text}.{}",
        B64.encode(&mac(host, tag, text)?[..len])
    ))
}
fn verify<'a>(host: &Host, tag: &str, token: &'a str, len: usize) -> Result<&'a str> {
    let (text, raw) = token.split_once('.').context("invalid")?;
    ensure!(
        !text.is_empty() && text.len() <= 2048 && raw.len() <= 44,
        "invalid"
    );
    let received = B64.decode(raw).map_err(|_| anyhow::anyhow!("invalid"))?;
    ensure!(
        received.len() == len && bool::from(mac(host, tag, text)?[..len].ct_eq(&received)),
        "invalid"
    );
    Ok(text)
}
fn enabled(db: &Connection) -> Result<bool> {
    Ok(Database::settings_from(db)?["guestSharingEnabled"] == true)
}
fn available(thread: &Value) -> bool {
    thread["archivedAt"].is_null()
        && thread["deletedAt"].is_null()
        && !crate::peer::handoff::read_only(thread)
}
pub(crate) fn create(host: &Host, input: &Value) -> Result<Value> {
    let thread = required(input, "threadId").context("thread_unavailable")?;
    ensure!(host.database.read(enabled)?, "disabled");
    let hostname = host.connect.hostname().context("connect_unavailable")?;
    let mut random = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
        .map_err(|_| anyhow::anyhow!("read_failed"))?;
    let key = B64.encode(random);
    let token = signed(host, "invite", &key, 16)?;
    let share=host.database.transaction(|db,_|{
        ensure!(enabled(db)?,"disabled");
        ensure!(host.connect.hostname().as_ref()==Some(&hostname),"connect_unavailable");
        let mut p=Projection::load(db,thread).context("thread_unavailable")?;
        let t=&mut p.0["thread"];
        ensure!(available(t)&&pending(&t["guestShare"]).next().is_none(),"thread_unavailable");
        let time=OffsetDateTime::now_utc();
        let share=json!({"id":key,"host":hostname,"createdAt":timestamp(time),"expiresAt":timestamp(time+Duration::hours(24)),
            "guestName":null,"messages":[]});
        t["guestShare"]=share.clone();
        p.save(db)?;
        Ok(share)
    })?;
    ensure!(
        host.connect.hostname().as_ref() == Some(&hostname),
        "changed"
    );
    Ok(json!({"share":share,"url":format!("https://{hostname}/guest#{token}")}))
}

#[derive(Clone)]
struct Guest {
    thread: String,
    share: String,
    hostname: String,
}
impl Guest {
    fn authorize(&self, host: &Host, t: &Value) -> Result<()> {
        let share = &t["guestShare"];
        ensure!(
            available(t)
                && t["id"] == self.thread
                && share["id"] == self.share
                && share["host"] == self.hostname
                && host.connect.hostname().as_ref() == Some(&self.hostname)
                && OffsetDateTime::parse(s(share, "expiresAt"), &Rfc3339)
                    .is_ok_and(|v| v > OffsetDateTime::now_utc()),
            "inactive"
        );
        Ok(())
    }
    fn load(&self, host: &Host, db: &Connection, joined: bool) -> Result<Projection> {
        ensure!(enabled(db)?, "inactive");
        let p = Projection::load(db, &self.thread).context("inactive")?;
        self.authorize(host, &p.0["thread"])?;
        ensure!(
            !joined || p.0["thread"]["guestShare"]["guestName"].is_string(),
            "inactive"
        );
        Ok(p)
    }
    fn read(&self, host: &Host) -> Result<Projection> {
        host.database.read(|db| self.load(host, db, true))
    }
    fn session(host: &Host, hostname: String, key: &str, cookie: &str) -> Result<Self> {
        ensure!(key.len() == 22, "invalid");
        let token = verify(host, "session", cookie, 32)?;
        let payload: Value = serde_json::from_slice(&B64.decode(token)?)?;
        ensure!(
            payload["kind"] == "session" && payload["shareId"] == key,
            "invalid"
        );
        Ok(Self {
            thread: required(&payload, "threadId")?.to_owned(),
            share: key.into(),
            hostname,
        })
    }
    fn submit(&self, host: &Host, text: &str, attachments: &[Value]) -> Result<()> {
        let text = text.trim();
        ensure!(!text.is_empty() || !attachments.is_empty(), "empty");
        ensure!(text.encode_utf16().count() <= 4000, "too_large");
        ensure!(attachments.len() <= 4, "too_many_files");
        let bytes = |file: &Value| file["sizeBytes"].as_u64().unwrap_or_default();
        let total = attachments.iter().map(bytes).sum::<u64>();
        ensure!(total <= FILE_LIMIT as u64, "too_large");
        host.database.transaction(|db, _| {
            let mut p = self.load(host, db, true)?;
            let share = &mut p.0["thread"]["guestShare"];
            ensure!(pending(share).count() < 3, "busy");
            let used = pending(share)
                .flat_map(|m| rows(m, "attachments"))
                .map(bytes)
                .sum::<u64>();
            ensure!(total + used <= 2 * FILE_LIMIT as u64, "files_busy");
            let mut message = json!({"id":id(),"status":"pending","text":text,"submittedAt":now()});
            if !attachments.is_empty() {
                message["attachments"] = json!(attachments);
            }
            share["messages"]
                .as_array_mut()
                .context("inactive")?
                .push(message);
            p.save(db)
        })
    }
}
fn name_allowed(name: &str) -> bool {
    !name.is_empty()&&name.encode_utf16().count()<=40&&name.chars().all(|c|!c.is_control()&&
        !matches!(c,'\u{2028}'|'\u{2029}'|'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn redeem(host: &Host, hostname: String, body: &Value) -> Result<(String, String)> {
    let name = s(body, "name").trim();
    ensure!(name_allowed(name), "bad_request");
    let key = verify(host, "invite", s(body, "credential").trim(), 16)?;
    ensure!(key.len() == 22, "invalid");
    let thread = host.database.read(|db| {
        db.query_row(
            "SELECT id FROM threads WHERE summary->>'$.guestShare.id'=? LIMIT 1",
            [key],
            |r| r.get::<_, String>(0),
        )
        .context("inactive")
    })?;
    let claims = json!({"kind":"session","threadId":thread,"shareId":key});
    let token = signed(host, "session", &B64.encode(claims.to_string()), 32)?;
    let guest = Guest {
        hostname,
        share: key.into(),
        thread,
    };
    host.database.transaction(|db, _| {
        let mut p = guest.load(host, db, false)?;
        ensure!(p.0["thread"]["guestShare"]["guestName"].is_null(), "used");
        p.0["thread"]["guestShare"]["guestName"] = json!(name);
        p.save(db)
    })?;
    Ok((key.into(), token))
}

fn release(db: &Connection, message: &Value) -> Result<()> {
    for file in rows(message, "attachments") {
        let key = required(file, "id")?;
        records::put(db, RELEASE, key, &json!(key))?;
    }
    Ok(())
}
pub(crate) fn close(db: &Connection, p: &mut Projection) -> Result<()> {
    let t = &mut p.0["thread"];
    if let Some(share) = t.get("guestShare").filter(|v| v.is_object()) {
        for message in pending(share) {
            release(db, message)?;
        }
        t["guestShare"] = Value::Null;
    }
    Ok(())
}
fn resolve(share: &mut Value, key: &str, status: &str) -> Result<Value> {
    let queue = share["messages"].as_array_mut().context("No guest link")?;
    let message = queue
        .iter_mut()
        .find(|m| m["id"] == key && m["status"] == "pending")
        .context("Guest message is no longer pending")?;
    message["status"] = json!(status);
    let message = message.clone();
    let mut resolved = queue.iter().filter(|m| m["status"] != "pending").count();
    queue.retain(|m| {
        if resolved > 20 && m["status"] != "pending" {
            resolved -= 1;
            false
        } else {
            true
        }
    });
    Ok(message)
}
pub(crate) fn dismiss(db: &Connection, p: &mut Projection, input: &Value) -> Result<()> {
    let message = resolve(
        &mut p.0["thread"]["guestShare"],
        required(input, "guestMessageId")?,
        "dismissed",
    )?;
    release(db, &message)
}
pub(crate) fn prepare(p: &mut Projection, input: &Value) -> Result<Option<Value>> {
    if input["guestMessageId"].is_null() {
        if input["context"].get("guest").is_none() {
            return Ok(None);
        }
        let mut copy = input.clone();
        if let Some(ctx) = copy["context"].as_object_mut() {
            ctx.remove("guest");
        }
        return Ok(Some(copy));
    }
    ensure!(
        input["type"] == "message.dispatch"
            && input["createdBy"] != "agent"
            && input["creationSource"] != "mcp",
        "Only the owner can send guest messages"
    );
    let key = required(input, "guestMessageId")?;
    let share = &mut p.0["thread"]["guestShare"];
    let msg = resolve(share, key, "sent")?;
    let name = required(share, "guestName")?;
    let text = s(&msg, "text");
    let mut send = input.clone();
    send["text"] = json!(format!(
        "Message from guest {name}, sent by the owner:\n\n{text}"
    ));
    send["attachments"] = json!(rows(&msg, "attachments"));
    send["context"] = json!({"version":1,"records":[],"guest":{"guestMessageId":key,"name":name,"text":text,"shareId":share["id"]}});
    Ok(Some(send))
}
pub(crate) fn cancelled(p: &mut Projection, run: &str) -> Result<()> {
    let id = &p.row("runs", run)?["userMessageId"];
    let Some(guest) = p
        .rows("messages")
        .iter()
        .find(|m| m["id"] == *id)
        .map(|m| m["context"]["guest"].clone())
        .filter(Value::is_object)
    else {
        return Ok(());
    };
    let share = &mut p.0["thread"]["guestShare"];
    if share["id"] == guest["shareId"]
        && let Some(messages) = share["messages"].as_array_mut()
        && let Some(message) = messages
            .iter_mut()
            .find(|m| m["id"] == guest["guestMessageId"] && m["status"] == "sent")
    {
        message["status"] = json!("dismissed");
    }
    Ok(())
}
/// A rolled-back owner decision must never delete the original files.
/// Deletions are queued in the same transaction and retried after a crash.
pub(crate) async fn cleanup(host: Shared) {
    let mut changes = host.database.changes.subscribe();
    loop {
        changes.borrow_and_update();
        if let Ok(items) = host.database.list(RELEASE) {
            for key in items
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_string))
            {
                if host
                    .assets("attachments.delete", &json!({"attachmentId":key}))
                    .is_ok()
                {
                    let _ = host.database.delete(RELEASE, &key);
                }
            }
        }
        tokio::select! {
            _=host.shutdown.cancelled()=>return,
            _=changes.changed()=>{},
            _=tokio::time::sleep(std::time::Duration::from_secs(60))=>{}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn name_does_not_allow_line_or_direction_override() {
        for text in [
            "guest\nsystem",
            "A\u{200f}",
            "x\u{2029}",
            "a\u{202e}",
            "b\u{2066}",
        ] {
            assert!(!name_allowed(text));
        }
        assert!(name_allowed("홍길동"));
        assert!(!name_allowed(&"🐱".repeat(21)));
    }
    #[test]
    fn guest_cannot_control_attribution_or_override_pending_body() {
        let mut p = Projection(
            json!({"thread":{"guestShare":{"id":"share","guestName":"guest","messages":[{"id":"m","status":"pending","text":"hello"}]}}}),
        );
        let fake =
            json!({"type":"message.dispatch","text":"fake","context":{"guest":{"name":"other"}}});
        assert!(
            prepare(&mut p, &fake).unwrap().unwrap()["context"]
                .get("guest")
                .is_none()
        );
        let approved = json!({"type":"message.dispatch","guestMessageId":"m","text":"edited","attachments":[{}]});
        let data = prepare(&mut p, &approved).unwrap().unwrap();
        assert_eq!(
            data["text"],
            "Message from guest guest, sent by the owner:\n\nhello"
        );
        assert_eq!(data["context"]["guest"]["name"], "guest");
        assert_eq!(data["attachments"], json!([]));
        assert!(prepare(&mut p, &approved).is_err());
    }
    #[test]
    fn only_twenty_resolved_kept() {
        let mut share = json!({"messages":[{"id":"keep","status":"pending"}]});
        for n in 0..25 {
            share["messages"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":n.to_string(),"status":"pending"}));
            resolve(&mut share, &n.to_string(), "dismissed").unwrap();
        }
        assert_eq!(messages(&share).len(), 21);
        assert_eq!(messages(&share)[0]["id"], "keep");
        assert_eq!(messages(&share)[1]["id"], "5");
    }
}
