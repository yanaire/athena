//! Direct webhook ingress. The HTTP server binds to loopback. A hook's URL
//! token grants only the right to submit data to that one task.
use super::template::Captured;
use super::*;
use crate::{auth, vault};
use axum::{
    Json,
    body::to_bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderName, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

const PENDING: &str = "webhook-pending";
const CLAIMS: &str = "relay.webhook.claims";
const WINDOW: &str = "webhook-rate";
fn token_key(key: &str) -> String {
    format!("hook-token:{key}")
}
fn secret_key(key: &str) -> String {
    format!("hook-secret:{key}")
}
fn history(key: &str) -> String {
    format!("hook-delivery:{key}")
}
fn replay(key: &str) -> String {
    format!("hook-replay:{key}")
}

pub fn remove(db: &Connection, key: &str) -> Result<()> {
    vault::remove(db, &token_key(key))?;
    vault::remove(db, &secret_key(key))?;
    records::delete(db, WINDOW, key)?;
    db.execute(
        "DELETE FROM records WHERE namespace IN (?,?)",
        (history(key), replay(key)),
    )?;
    db.execute(
        "DELETE FROM records WHERE namespace=? AND value->>'taskId'=?",
        (PENDING, key),
    )?;
    Ok(())
}

pub fn rotate(host: &Host, db: &Connection, t: &mut Value) -> Result<()> {
    crate::policy::require("webhookTasks")?;
    ensure!(t["schedule"]["type"] == "webhook", "Task has no webhook");
    vault::set(host, db, &token_key(required(t, "id")?), &auth::secret())
}

pub fn decorate(host: &Host, db: &Connection, t: &mut Value) -> Result<()> {
    if t["schedule"]["type"] != "webhook" {
        return Ok(());
    }
    if !crate::policy::allowed("webhookTasks") {
        t["enabled"] = json!(false);
        return Ok(());
    }
    let key = required(t, "id")?;
    if let Some(token) = vault::get(host, db, &token_key(key))? {
        let path = format!("/api/hooks/{key}/{token}");
        let origin = if host.origin.is_empty() {
            host.hooks.origin()
        } else {
            Some(host.origin.clone())
        };
        let url = origin.map(|origin| format!("{origin}{path}"));
        t["webhook"] =
            json!({"path":path,"url":url,"hasSecret":!t["schedule"]["signature"].is_null()});
    }
    Ok(())
}

pub fn configure(host: &Host, db: &Connection, t: &mut Value, previous: &Value) -> Result<()> {
    let key = required(t, "id")?.to_owned();
    if previous["schedule"]["type"] != "webhook" {
        rotate(host, db, t)?;
    }
    let project = required(t, "projectId")?.to_owned();
    let s = &mut t["schedule"];
    for field in ["signature", "maxDeliveryAgeMinutes", "dedupe", "filters"] {
        if s.get(field).is_none() && previous["schedule"].get(field).is_some() {
            s[field] = previous["schedule"][field].clone();
        }
    }
    if s["signature"].is_null() {
        s["signature"] = Value::Null;
        vault::remove(db, &secret_key(&key))?;
    } else {
        let sig = &s["signature"];
        let header = HeaderName::from_bytes(required(sig, "header")?.as_bytes())?;
        let encoding = required(sig, "encoding")?;
        ensure!(
            matches!(encoding, "hex" | "base64"),
            "Expected hex or base64"
        );
        let prefix = sig["prefix"].as_str().context("Missing signature prefix")?;
        ensure!(
            prefix.len() <= 512 && !prefix.chars().any(char::is_control),
            "Invalid signature prefix"
        );
        ensure!(
            sig["secretRef"].is_null() || sig["secret"].is_null(),
            "Use only one secret"
        );
        let name = secret_key(&key);
        if let Some(reference) = sig["secretRef"].as_str() {
            let value = crate::secrets::consume(host, db, reference, &project)?;
            vault::set(host, db, &name, &value)?;
        } else if sig.get("secret").is_some() {
            let secret = required(sig, "secret")?;
            ensure!(secret.len() <= 16 * 1024, "Signing key too long");
            vault::set(host, db, &name, secret)?;
        } else {
            ensure!(
                vault::get(host, db, &name)?.is_some(),
                "Missing signing key"
            );
        }
        s["signature"] = json!({"header":header.as_str(),"encoding":encoding,"prefix":prefix});
    }
    template::validate(s)
}

pub fn deliveries(host: &Host, method: &str, input: &Value) -> Result<Value> {
    let key = required(input, "id")?;
    host.database.read(|db| {
        task(db, key)?;
        let group = history(key);
        if method == "scheduledTasks.getWebhookDelivery" {
            let delivery = records::read(db, &group, required(input, "deliveryId")?)?
                .context("Delivery not found")?;
            return Ok(json!({"delivery":delivery}));
        }
        let mut rows = records::list(db, &group)?;
        if !flag(input, "acceptAnyOutcome") {
            rows.retain(|r| {
                !matches!(
                    r["outcome"].as_str(),
                    Some("filtered" | "duplicate" | "coalesced" | "expired")
                )
            });
        }
        for item in &mut rows {
            let map = item.as_object_mut().context("Malformed delivery")?;
            for field in [
                "query",
                "headers",
                "body",
                "bodyTruncated",
                "renderedPrompt",
            ] {
                map.remove(field);
            }
        }
        rows.sort_by(|a, b| b["receivedAt"].as_str().cmp(&a["receivedAt"].as_str()));
        Ok(json!({"deliveries":rows}))
    })
}

fn verify(sig: &Value, key: &str, headers: &HeaderMap, body: &[u8]) -> bool {
    let Some(text) = sig["header"]
        .as_str()
        .and_then(|s| headers.get(s))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(sig["prefix"].as_str().unwrap_or("")))
    else {
        return false;
    };
    let bytes = if sig["encoding"] == "hex" {
        if text.len() != 64 || !text.is_ascii() {
            return false;
        }
        let Ok(bytes) = (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        bytes
    } else {
        let Ok(bytes) = STANDARD.decode(text) else {
            return false;
        };
        bytes
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&bytes).is_ok()
}

fn save(db: &Connection, key: &str, entry: &Value, outcome: &str) -> Result<()> {
    let group = history(key);
    let mut entry = entry.clone();
    entry["outcome"] = json!(outcome);
    records::put(db, &group, required(&entry, "id")?, &entry)?;
    db.execute(
        "DELETE FROM records WHERE rowid IN (SELECT rowid FROM records
        WHERE namespace=? AND key NOT IN (SELECT key FROM records WHERE namespace=?)
        ORDER BY value->>'receivedAt' DESC,rowid DESC LIMIT -1 OFFSET 50)",
        (&group, PENDING),
    )?;
    Ok(())
}

pub(crate) fn rate_limit(db: &Connection, key: &str, stamp: i64) -> Result<bool> {
    let mut v = records::read(db, WINDOW, key)?.unwrap_or(json!([]));
    let entries = v.as_array_mut().context("Invalid rate window")?;
    entries.retain(|n| n.as_i64().is_some_and(|n| n > stamp - 60_000));
    if entries.len() >= 60 {
        return Ok(true);
    }
    entries.push(json!(stamp));
    records::put(db, WINDOW, key, &v)?;
    Ok(false)
}

struct Input {
    key: String,
    token: String,
    method: String,
    headers: HeaderMap,
    query: String,
    body: axum::body::Bytes,
}

type Outcome = (&'static str, String);
fn dispatch(
    host: &Host,
    db: &Connection,
    t: &mut Value,
    delivery: &mut Value,
    prompt: &str,
) -> Result<&'static str> {
    let key = required(t, "id")?.to_owned();
    let mut updated = t.clone();
    db.execute_batch("SAVEPOINT webhook_turn")?;
    let outcome = match host.launch_task(db, &mut updated, Some(prompt), false) {
        Ok(()) => {
            db.execute_batch("RELEASE webhook_turn")?;
            *t = updated;
            "accepted"
        }
        Err(e) => {
            db.execute_batch("ROLLBACK TO webhook_turn; RELEASE webhook_turn")?;
            delivery["error"] = json!(e.to_string());
            t["lastRunAt"] = json!(now());
            t["lastRunStatus"] = json!("failed");
            t["lastRunError"] = delivery["error"].clone();
            "dispatch_failed"
        }
    };
    t["updatedAt"] = json!(now());
    records::put(db, TASKS, &key, t)?;
    Ok(outcome)
}

fn deliver(host: &Host, input: Input) -> Result<Outcome> {
    let Input {
        key,
        token,
        method,
        headers,
        query,
        body,
    } = input;
    if key.starts_with("wf-")
        && key.len() == 35
        && host.database.record("workflow-hooks", &key)?.is_some()
    {
        return crate::workflow::triggers::deliver(
            host, &key, &token, &method, &headers, &query, &body,
        );
    }
    let valid = |db: &Connection| -> Result<bool> {
        Ok(vault::get(host, db, &token_key(&key))?
            .is_some_and(|s| bool::from(s.as_bytes().ct_eq(token.as_bytes()))))
    };
    if check_key(&key).is_err() || !host.database.read(valid)? {
        return Ok(("not_found", String::new()));
    }
    let relay = crate::cloud::delivery(host, &key, &headers);
    let result=host.database.transaction(|db,_|{
        if !valid(db)?{return Ok(("not_found",String::new()));}
        let mut task=task(db,&key)?;
        let at=Utc::now();
        let ms=at.timestamp_millis();
        let received=relay.as_ref().map_or(at,|proof|proof.at);
        let id=if let Some(proof)=&relay{
            let id=format!("delivery:relay:{}",proof.id);
            db.execute("DELETE FROM records WHERE namespace=? AND CAST(value AS INTEGER)<?",(CLAIMS,ms-48*3600*1000))?;
            if records::read(db,CLAIMS,&proof.id)?.is_some(){return Ok(("duplicate",id));}
            id
        }else{format!("delivery:{}",id())};
        let schedule=task["schedule"].clone();
        let sig=&schedule["signature"];
        let mut entry=json!({"taskId":key,"id":id,"receivedAt":clock::iso(received),"method":method,
            "contentType":headers.get("content-type").and_then(|v|v.to_str().ok()),"bodyBytes":body.len(),
            "signatureVerified":false,"missingFields":[],"error":null,"query":"","headers":{},"body":"",
            "bodyTruncated":!body.is_empty(),"renderedPrompt":null});
        let outcome=(||->Result<&'static str>{
            if rate_limit(db,&key,ms)?{return Ok("rate_limited");}
            if task["enabled"]!=true{return Ok("disabled");}
            if !sig.is_null(){
                let secret=vault::get(host,db,&secret_key(&key))?.context("Missing webhook signing key")?;
                if !verify(sig,&secret,&headers,&body){return Ok("rejected_signature");}
                entry["signatureVerified"]=json!(true);
            }
            if let Some(minutes)=schedule["maxDeliveryAgeMinutes"].as_i64()
                && ms-received.timestamp_millis()>minutes.saturating_mul(60000){
                return Ok("expired");
            }
            let captured=Captured::new(&method,&key,&headers,&query,&body,sig);
            entry["headers"]=captured.headers.clone();entry["query"]=json!(captured.query);
            let truncated=captured.text.chars().take(65536).collect::<String>();
            entry["bodyTruncated"]=json!(truncated.len()!=captured.text.len());entry["body"]=json!(truncated);
            if let Some((i,filter))=schedule["filters"].as_array().into_iter().flatten().enumerate().find(|(_,f)|!captured.matches(f)){
                entry["error"]=json!(format!("Filter {} ({}) did not match.",i+1,filter["path"].as_str().unwrap_or("")));
                return Ok("filtered");
            }
            let (prompt,missing)=match captured.render(required(&task,"prompt")?,false){
                Ok(pair)=>pair,Err(e)=>{entry["error"]=json!(e.to_string());return Ok("dispatch_failed");}
            };
            entry["renderedPrompt"]=json!(prompt);entry["missingFields"]=json!(missing);
            let dedupe=&schedule["dedupe"];
            let replay_key=captured.dedupe_key(&dedupe["replayKey"])?;
            let group=replay(&key);
            db.execute("DELETE FROM records WHERE namespace=? AND value->>'expires'<=?",(&group,ms))?;
            if let Some(replay_key)=&replay_key&&records::read(db,&group,replay_key)?.is_some(){return Ok("duplicate");}
            let merge=captured.dedupe_key(&dedupe["coalesceKey"])?;
            let mut pending=records::list(db,PENDING)?;
            pending.retain(|p|p["taskId"]==key);
            let owner=pending.iter().find(|p|merge.is_some()&&p["merge"]==json!(merge)&&p["due"].as_i64().unwrap_or(0)>ms);
            if pending.len()>=20&&owner.is_none(){return Ok("rate_limited");}
            if let Some(k)=replay_key{records::put(db,&group,&k,&json!({"expires":ms+604_800_000}))?;}
            if let Some(p)=owner{
                let owner_id=required(p,"id")?;
                let mut row=p.clone();row["prompt"]=json!(prompt);
                records::put(db,PENDING,owner_id,&row)?;
                let mut latest=entry.clone();latest["id"]=json!(owner_id);latest["pendingWindow"]=json!(true);
                save(db,&key,&latest,"accepted")?;
                return Ok("coalesced");
            }
            if merge.is_some()||task["lastRunStatus"]=="running"||!pending.is_empty(){
                let delay=if merge.is_some(){dedupe["coalesceWindowSeconds"].as_i64().unwrap_or(120)*1000}else{0};
                entry["pendingWindow"]=json!(delay!=0);
                records::put(db,PENDING,&id,&json!({"id":id,"taskId":key,"due":ms+delay,"merge":merge,
                    "prompt":prompt,"taskRevision":task["createdAt"]}))?;
                return Ok("accepted");
            }
            dispatch(host,db,&mut task,&mut entry,&prompt)
        })()?;
        // Claims outlive the trimmed delivery log. Do not consume a retry
        // when the relay is asked to delay delivery under load.
        if outcome!="rate_limited"&&let Some(proof)=&relay{
            records::put(db,CLAIMS,&proof.id,&json!(ms))?;
        }
        save(db,&key,&entry,outcome)?;
        Ok((outcome,id))
    })?;
    host.jobs.notify_one();
    Ok(result)
}

pub fn flush(host: &Host, at: DateTime<Utc>) -> Result<()> {
    if !crate::policy::allowed("webhookTasks") {
        return Ok(());
    }
    let stamp = at.timestamp_millis();
    let due=host.database.read(|db|{
        let mut sql=db.prepare_cached("SELECT p.key FROM records p JOIN records t ON t.namespace=? AND t.key=p.value->>'taskId'
          WHERE p.namespace=? AND p.value->>'due'<=? AND t.value->>'lastRunStatus'<>'running'
          ORDER BY p.value->>'due',p.rowid LIMIT 20")?;
        let rows=sql.query_map((TASKS,PENDING,stamp),|r|r.get::<_,String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    for id in due {
        host.database.transaction(|db, _| {
            let Some(pending) = records::read(db, PENDING, &id)? else {
                return Ok(());
            };
            let key = required(&pending, "taskId")?;
            let mut t = task(db, key)?;
            if t["lastRunStatus"] == "running" {
                return Ok(());
            }
            let mut entry =
                records::read(db, &history(key), &id)?.context("Missing pending delivery")?;
            entry["pendingWindow"] = json!(false);
            let outcome = if t["enabled"] != true || t["createdAt"] != pending["taskRevision"] {
                "disabled"
            } else {
                dispatch(host, db, &mut t, &mut entry, required(&pending, "prompt")?)?
            };
            records::delete(db, PENDING, &id)?;
            save(db, key, &entry, outcome)
        })?;
        host.jobs.notify_one();
    }
    Ok(())
}

fn response(status: StatusCode, outcome: &'static str, body: Value) -> Response {
    (status, [("x-t3-hook-outcome", outcome)], Json(body)).into_response()
}

pub async fn receive(
    State(host): State<Shared>,
    Path((key, token)): Path<(String, String)>,
    req: Request,
) -> Response {
    use StatusCode as Code;
    if !crate::policy::allowed("webhookTasks") {
        return response(Code::NOT_FOUND, "not_found", json!({"error":"not_found"}));
    }
    if !matches!(req.method().as_str(), "GET" | "POST" | "PUT" | "PATCH") {
        let mut out = response(
            Code::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            json!({"error":"method_not_allowed"}),
        );
        out.headers_mut().insert(
            "allow",
            axum::http::HeaderValue::from_static("GET, POST, PUT, PATCH"),
        );
        return out;
    }
    let (parts, body) = req.into_parts();
    let Ok(body) = to_bytes(body, 1_048_576).await else {
        return response(
            Code::PAYLOAD_TOO_LARGE,
            "body_too_large",
            json!({"error":"body_too_large"}),
        );
    };
    let input = Input {
        key,
        token,
        method: parts.method.to_string(),
        headers: parts.headers,
        query: parts.uri.query().unwrap_or_default().into(),
        body,
    };
    let Ok(Ok((outcome, id))) = tokio::task::spawn_blocking(move || deliver(&host, input)).await
    else {
        return response(
            Code::INTERNAL_SERVER_ERROR,
            "error",
            json!({"error":"internal_error"}),
        );
    };
    let (code, error) = match outcome {
        "not_found" => (Code::NOT_FOUND, "hook_not_found"),
        "disabled" => (Code::CONFLICT, "hook_disabled"),
        "expired" => (Code::GONE, "delivery_too_old"),
        "rejected_signature" => (Code::UNAUTHORIZED, "invalid_signature"),
        "rate_limited" => (Code::TOO_MANY_REQUESTS, "rate_limited"),
        _ => return response(Code::ACCEPTED, outcome, json!({"deliveryId":id})),
    };
    response(code, outcome, json!({"error":error}))
}
