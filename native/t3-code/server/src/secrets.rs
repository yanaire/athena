//! Private answers have a separate request path. Only the question and its
//! status go in the thread. Answers never go in a command, receipt or queue.
use crate::{
    Host, Shared, auth,
    db::{Projection, records},
    digest, required, vault,
    worker::Turn,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::BTreeSet, io::Write, time::Duration};
use tempfile::NamedTempFile;

pub(crate) mod source;
const MAX_SECRET: usize = 64 * 1024;
const REF: &str = "private-refs";
const ANSWERS: &str = "private-answers";
const TTL: i64 = 24 * 60 * 60;
fn clock() -> i64 {
    chrono::Utc::now().timestamp()
}
fn keys(item: &Value) -> impl Iterator<Item = &Value> {
    item["fields"].as_array().into_iter().flatten()
}
fn checked(value: &Value) -> Result<&str> {
    let text = value.as_str().context("Enter the requested value")?;
    ensure!(
        !text.trim().is_empty() && text.len() <= MAX_SECRET && !text.contains(['\n', '\r', '\0']),
        "Enter one non-empty line per field"
    );
    Ok(text)
}
fn card(input: &Value) -> Result<Value> {
    let label = required(input, "label")?;
    let reason = required(input, "reason")?;
    ensure!(
        label.len() <= 320 && reason.len() <= 2048,
        "Shorten the request"
    );
    let mut item =
        json!({"type":"secret_request","label":label,"reason":reason,"secretStatus":"pending"});
    if let Some(url) = input["url"].as_str() {
        crate::mcp::settings::address(url)?;
        item["url"] = json!(url);
    }
    if let Some(hint) = input["placeholder"].as_str() {
        ensure!(hint.len() <= 512, "Shorten the hint");
        item["placeholder"] = json!(hint);
    }
    if input["delivery"] == "file" {
        item["delivery"] = json!("file");
    }
    if let Some(fields) = input["fields"].as_array() {
        ensure!(
            item["delivery"] == "file" && (1..=8).contains(&fields.len()),
            "Multiple fields require file delivery"
        );
        let mut used = BTreeSet::new();
        let mut clean = vec![];
        for f in fields {
            let name = required(f, "name")?;
            let label = required(f, "label")?;
            ensure!(
                name.len() <= 64
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                    && label.len() <= 256
                    && used.insert(name),
                "Use unique short field names"
            );
            let mut v = json!({"name":name,"label":label,"secret":f["secret"]!=false});
            if let Some(hint) = f["placeholder"].as_str() {
                v["placeholder"] = json!(hint.chars().take(256).collect::<String>());
            }
            clean.push(v);
        }
        item["fields"] = Value::Array(clean);
    }
    Ok(item)
}
fn create_file(host: &Host, value: &str) -> Result<NamedTempFile> {
    let root = host.state.join("private-inputs");
    let meta = std::fs::symlink_metadata(&root)?;
    ensure!(meta.is_dir(), "Invalid private file directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "Private input directory must be owner-only"
        );
    }
    let mut file = tempfile::Builder::new()
        .prefix("input-")
        .rand_bytes(24)
        .tempfile_in(root)?;
    file.write_all(value.as_bytes())?;
    file.as_file().sync_all()?;
    Ok(file)
}
fn save_file(host: &Host, answer: &Value, item: &Value) -> Result<Value> {
    let mut files = Vec::new();
    let mut output = json!({"status":"saved"});
    if item["fields"].is_array() {
        ensure!(
            answer["values"]
                .as_object()
                .is_some_and(|v| v.len() == keys(item).count()),
            "Complete each requested field"
        );
        for field in keys(item) {
            let name = required(field, "name")?;
            let file = create_file(host, checked(&answer["values"][name])?)?;
            output["files"][name] = json!(file.path());
            files.push(file);
        }
    } else {
        let file = create_file(host, checked(&answer["secret"])?)?;
        output["file"] = json!(file.path());
        files.push(file);
    }
    for file in files {
        file.keep()
            .map_err(|_| anyhow!("Unable to persist private input"))?;
    }
    Ok(output)
}

pub(crate) fn consume(
    host: &Host,
    db: &Connection,
    reference: &str,
    project: &str,
) -> Result<String> {
    let key = digest(reference);
    let meta = records::read(db, REF, &key)?.context("Unknown or already used secret reference")?;
    ensure!(
        meta["projectId"] == project && meta["expires"].as_i64().unwrap_or(0) > clock(),
        "Reference expired or belongs to another project"
    );
    let name = format!("request-secret:{key}");
    let text = vault::get(host, db, &name)?.context("Missing private input")?;
    vault::remove(db, &name)?;
    records::delete(db, REF, &key)?;
    Ok(text)
}
fn result_key(key: &str) -> String {
    format!("private-answer:{key}")
}
fn store_answer(host: &Host, db: &Connection, key: &str, result: &Value) -> Result<()> {
    vault::set(host, db, &result_key(key), &result.to_string())?;
    records::put(db, ANSWERS, key, &json!({"key":key,"expires":clock()+TTL}))
}
fn read_answer(host: &Host, db: &Connection, key: &str) -> Result<Option<Value>> {
    let Some(meta) = records::read(db, ANSWERS, key)? else {
        return Ok(None);
    };
    ensure!(
        meta["expires"].as_i64().unwrap_or(0) > clock(),
        "This request expired"
    );
    let raw = vault::get(host, db, &result_key(key))?.context("Missing answer")?;
    Ok(Some(serde_json::from_str(&raw)?))
}
fn active<'a>(p: &'a Projection, key: &str) -> Result<&'a Value> {
    let item = p.row("turnItems", key)?;
    ensure!(
        item["type"] == "secret_request"
            && item["secretStatus"] == "pending"
            && item["completedAt"].is_null(),
        "This request already closed"
    );
    let run = p.row("runs", required(item, "runId")?)?;
    ensure!(run["completedAt"].is_null(), "This turn has ended");
    Ok(item)
}
impl Host {
    pub(crate) fn answer_secret(&self, input: &Value) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let key = required(input, "turnItemId")?;
        let mut answer = input["answer"].clone();
        if answer["type"] == "reference" {
            self.database.read(|db| {
                let p = Projection::load(db, thread)?;
                let item = active(&p, key)?;
                ensure!(!item["fields"].is_array(), "Provide all values separately");
                Ok(())
            })?;
            let secret = source::resolve(self, &answer["reference"])?;
            answer = json!({"type":"save","secret":secret});
        }
        self.database.transaction(|db,_|{
            let mut p=Projection::load(db,thread)?;
            let item=active(&p,key)?;
            let run=required(item,"runId")?.to_string();
            let result=match required(&answer,"type")?{
                "decline"=>json!({"status":"declined","note":"The user declined. Do not ask for it in chat."}),
                "save" if item["delivery"]=="file"=>save_file(self,&answer,item)?,
                "save"=>{
                    let value=checked(&answer["secret"])?;
                    let reference=auth::secret();
                    let name=digest(&reference);
                    vault::set(self,db,&format!("request-secret:{name}"),value)?;
                    records::put(db,REF,&name,&json!({"key":name,"projectId":p.0["thread"]["projectId"],"expires":clock()+TTL}))?;
                    json!({"status":"saved","secretRef":reference})
                }
                _=>bail!("Unexpected answer"),
            };
            store_answer(self,db,key,&result)?;
            p.item(&run,key,"completed",json!({"secretStatus":result["status"]}))?;
            p.save(db)?;
            Ok(Value::Null)
        })
    }
}

struct Pending<'a> {
    turn: &'a Turn,
    key: String,
    open: bool,
}
impl Pending<'_> {
    fn cancel(&mut self, reason: &str) -> Result<Value> {
        let host = &self.turn.host;
        self.open = false;
        host.database.transaction(|db, _| {
            if let Some(result) = read_answer(host, db, &self.key)? {
                return Ok(result);
            }
            let result = json!({"status":reason});
            let mut p = Projection::load(db, &self.turn.thread)?;
            if active(&p, &self.key).is_ok() {
                p.item(
                    &self.turn.run,
                    &self.key,
                    "cancelled",
                    json!({"secretStatus":"cancelled"}),
                )?;
                p.save(db)?;
                store_answer(host, db, &self.key, &result)?;
            }
            Ok(result)
        })
    }
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.cancel("cancelled");
        }
    }
}
pub(crate) async fn request(turn: &Turn, input: &Value, nonce: &str) -> Result<Value> {
    let host = &turn.host;
    let spec = card(input)?;
    let key = format!(
        "turn-item:secret-request:{}",
        digest(json!([turn.thread, turn.run, nonce]).to_string())
    );
    let mut events = host.database.changes.subscribe();
    let previous = host.database.transaction(|db, _| {
        let mut p = Projection::load(db, &turn.thread)?;
        ensure!(
            p.row("runs", &turn.run)?["completedAt"].is_null(),
            "Turn ended"
        );
        if let Some(previous) = read_answer(host, db, &key)? {
            return Ok(Some(previous));
        }
        ensure!(
            p.row("turnItems", &key).is_err(),
            "Request already open or cancelled"
        );
        if input["value"].is_string() {
            let value = checked(&input["value"])?;
            ensure!(
                input["fields"].is_null()
                    && turn.message["createdBy"] == "user"
                    && turn.message["text"]
                        .as_str()
                        .is_some_and(|t| t.contains(value)),
                "Only a value supplied by the user in this turn may be saved without a card"
            );
            let delivered = save_file(host, &json!({"secret":value}), &Value::Null)?;
            store_answer(host, db, &key, &delivered)?;
            return Ok(Some(delivered));
        }
        ensure!(
            p.rows("turnItems")
                .iter()
                .filter(|i| i["type"] == "secret_request" && i["runId"] == turn.run)
                .count()
                < 16,
            "Too many requests in this turn"
        );
        p.item(&turn.run, &key, "waiting", spec.clone())?;
        p.save(db)?;
        Ok(None)
    })?;
    if let Some(value) = previous {
        return Ok(value);
    }
    let mut pending = Pending {
        turn,
        key,
        open: true,
    };
    let duration = Duration::from_millis(
        input["timeoutMs"]
            .as_u64()
            .unwrap_or(600_000)
            .clamp(1000, 3_600_000),
    );
    let until = tokio::time::Instant::now() + duration;
    loop {
        if tokio::time::timeout_at(until, events.changed())
            .await
            .is_err()
        {
            return pending.cancel("timed_out");
        }
        match host.database.read(|db| {
            if let Some(answer) = read_answer(host, db, &pending.key)? {
                return Ok(Some(answer));
            }
            let p = Projection::load(db, &turn.thread)?;
            active(&p, &pending.key)?;
            Ok(None)
        }) {
            Ok(Some(answer)) => {
                pending.open = false;
                return Ok(answer);
            }
            Ok(None) => {}
            Err(_) => return pending.cancel("cancelled"),
        }
    }
}

fn expire(host: &Host) -> Result<()> {
    let today = clock();
    for group in [REF, ANSWERS] {
        let expired = host
            .database
            .list(group)?
            .into_iter()
            .filter(|v| v["expires"].as_i64().unwrap_or(0) <= today)
            .collect::<Vec<_>>();
        if !expired.is_empty() {
            host.database.edit_records(|db| {
                for value in expired {
                    let key = required(&value, "key")?;
                    if records::read(db, group, key)?.as_ref() != Some(&value) {
                        continue;
                    }
                    let name = if group == REF {
                        format!("request-secret:{key}")
                    } else {
                        result_key(key)
                    };
                    vault::remove(db, &name)?;
                    records::delete(db, group, key)?;
                }
                Ok(())
            })?;
        }
    }
    let dir = host.state.join("private-inputs");
    if !std::fs::symlink_metadata(&dir)?.is_dir() {
        return Ok(());
    }
    for file in std::fs::read_dir(dir)?.flatten() {
        if file.file_name().to_string_lossy().starts_with("input-")
            && file.file_type().is_ok_and(|t| t.is_file())
            && file
                .metadata()?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age.as_secs() >= TTL as u64)
        {
            let _ = std::fs::remove_file(file.path());
        }
    }
    Ok(())
}
pub(crate) async fn service(host: Shared) {
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            _=host.shutdown.cancelled()=>return,
            _=timer.tick()=>{
                let current=host.clone();
                let _=tokio::task::spawn_blocking(move||expire(&current)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;
    use tokio_util::sync::CancellationToken;
    #[test]
    fn refs_move_into_the_right_project_exactly_once() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let host = crate::server::open_host(
            Options::new(workspace, temp.path().join("profile")),
            String::new(),
            "test",
            0,
            CancellationToken::new(),
        )
        .unwrap();
        let reference = auth::secret();
        let key = digest(&reference);
        host.database
            .edit_records(|db| {
                vault::set(
                    &host,
                    db,
                    &format!("request-secret:{key}"),
                    "test-credential",
                )?;
                records::put(
                    db,
                    REF,
                    &key,
                    &json!({"key":key,"projectId":"p1","expires":clock()+100}),
                )
            })
            .unwrap();
        let entry = json!({"name":"Authorization","sensitive":true,"secretRef":reference,"prefix":"Bearer "});
        let patch = json!({"mcpServers":{"peer":{"enabled":true,"transport":{"type":"http","url":"https://example.org","headers":[entry]}}}});
        let mut invalid = patch.clone();
        invalid["mcpServers"]["peer"]["transport"]["headers"]
            .as_array_mut()
            .unwrap()
            .push(entry);
        for (project, request) in [(None, &patch), (Some("p2"), &patch), (Some("p1"), &invalid)] {
            assert!(
                host.database
                    .update_settings(&host, request, project)
                    .is_err()
            );
        }
        let stored = host
            .database
            .update_settings(&host, &patch, Some("p1"))
            .unwrap();
        assert_eq!(
            stored["mcpServers"]["peer"]["transport"]["headers"][0]["valueRedacted"],
            true
        );
        assert!(
            !stored.to_string().contains(&reference)
                && !stored.to_string().contains("test-credential")
        );
        assert!(
            host.database
                .update_settings(&host, &patch, Some("p1"))
                .is_err()
        );
        let file = create_file(&host, "test").unwrap().keep().unwrap().1;
        // Windows requires write-attributes access to change timestamps.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        expire(&host).unwrap();
        assert!(!file.exists());
    }
}
