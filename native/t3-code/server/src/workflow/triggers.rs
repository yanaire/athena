use super::*;
use crate::{
    auth,
    schedule::{clock, template::Captured, webhook},
    vault,
};
use subtle::ConstantTimeEq;
const HOOKS: &str = "workflow-hooks";
const TIMERS: &str = "workflow-schedules";
fn credential(key: &str) -> String {
    format!("workflow-hook:{key}")
}

pub(super) fn reconcile(host: &Host, db: &Connection, defs: &[Value]) -> Result<()> {
    let mut keep = std::collections::HashSet::new();
    for def in catalog::latest(defs) {
        for trigger in list(def, "triggers") {
            let workflow = required(def, "name")?;
            let tag = if trigger["kind"] == "webhook" {
                trigger["name"].clone()
            } else {
                trigger.clone()
            };
            let hash = digest(json!([workflow, tag]).to_string());
            let key = format!("wf-{}", &hash[..32]);
            keep.insert(key.clone());
            let mut value =
                json!({"id":key,"workflow":workflow,"version":def["version"],"trigger":trigger});
            if trigger["kind"] == "webhook" {
                if !crate::policy::allowed("webhookTasks") {
                    continue;
                }
                if records::read(db, HOOKS, &key)?.is_none() {
                    vault::set(host, db, &credential(&key), &auth::secret())?;
                }
                records::put(db, HOOKS, &key, &value)?;
            } else {
                let previous = records::read(db, TIMERS, &key)?.unwrap_or_default();
                if trigger["kind"] == "schedule" {
                    let scheduled = clock::next(&trigger["schedule"], Utc::now(), clock::zone())?
                        .map(clock::iso);
                    value["next"] = previous
                        .get("next")
                        .cloned()
                        .unwrap_or_else(|| json!(scheduled));
                } else {
                    value["since"] = previous
                        .get("since")
                        .cloned()
                        .unwrap_or_else(|| json!(now()));
                    value["next"] = previous.get("next").cloned().unwrap_or_else(|| {
                        json!(clock::iso(Utc::now() + chrono::Duration::minutes(1)))
                    });
                }
                records::put(db, TIMERS, &key, &value)?;
            }
        }
    }
    for group in [HOOKS, TIMERS] {
        for entry in records::list(db, group)? {
            let key = required(&entry, "id")?;
            if !keep.contains(key) {
                records::delete(db, group, key)?;
                if group == HOOKS {
                    vault::remove(db, &credential(key))?;
                }
            }
        }
    }
    Ok(())
}
pub fn hooks(host: &Host, db: &Connection) -> Result<Value> {
    if !crate::policy::allowed("webhookTasks") {
        return Ok(json!({"hooks":[]}));
    }
    let mut hooks = vec![];
    for item in records::list(db, HOOKS)? {
        let key = required(&item, "id")?;
        let Some(token) = vault::get(host, db, &credential(key))? else {
            continue;
        };
        let path = format!("/api/hooks/{key}/{token}");
        let base = if host.origin.is_empty() {
            host.hooks.origin()
        } else {
            Some(host.origin.clone())
        };
        hooks.push(
            json!({"name":item["trigger"]["name"],"workflow":item["workflow"],"path":path,
            "url":base.map(|base|format!("{base}{path}"))}),
        );
    }
    Ok(json!({"hooks":hooks}))
}
pub fn schedule(host: &Host, defs: &[Value]) -> Result<()> {
    let now = Utc::now();
    let mut listings = std::collections::HashMap::new();
    for mut timer in host.database.list(TIMERS)? {
        let Some(next) = timer["next"].as_str() else {
            continue;
        };
        let due = clock::date(next)?;
        if now < due {
            continue;
        }
        if timer["trigger"]["kind"] != "schedule" {
            let key = required(&timer, "id")?.to_owned();
            let cache_key = json!([timer["trigger"], timer["since"]]).to_string();
            let result = listings
                .entry(cache_key)
                .or_insert_with(|| forge::opened(host, &timer));
            timer["next"] = json!(clock::iso(now + chrono::Duration::minutes(1)));
            timer["error"] = Value::Null;
            host.database.edit_records(|db| {
                match result {
                    Ok(items) => forge::start_opened(db, defs, &mut timer, items)?,
                    Err(e) => timer["error"] = json!(e.to_string()),
                }
                records::put(db, TIMERS, &key, &timer)
            })?;
            continue;
        }
        let schedule = &timer["trigger"]["schedule"];
        let skip = schedule["type"] == "fixed_time" && (now - due).num_minutes() >= 10;
        let next = clock::next(schedule, now, clock::zone())?.map(clock::iso);
        let key = required(&timer, "id")?.to_string();
        let input = json!({"workflow":timer["workflow"],"key":format!("timer:{key}:{}",due.timestamp_millis()),
            "payload":{"scheduledAt":timer["next"]}});
        timer["next"] = json!(next);
        host.database.edit_records(|db| {
            if !skip && let Err(e) = start(db, defs, &input, &id(), None) {
                timer["error"] = json!(e.to_string());
            }
            records::put(db, TIMERS, &key, &timer)
        })?;
    }
    Ok(())
}
pub(crate) fn deliver(
    host: &Host,
    key: &str,
    token: &str,
    method: &str,
    headers: &axum::http::HeaderMap,
    query: &str,
    body: &[u8],
) -> Result<(&'static str, String)> {
    let missing = ("not_found", String::new());
    if !crate::policy::allowed("webhookTasks") || !host.workflows_enabled()? {
        return Ok(missing);
    }
    let catalog = host.workflow_catalog()?;
    let Some(hook) = host.database.record(HOOKS, key)? else {
        return Ok(missing);
    };
    let valid = host.database.read(|db| {
        Ok(vault::get(host, db, &credential(key))?
            .is_some_and(|secret| bool::from(secret.as_bytes().ct_eq(token.as_bytes()))))
    })?;
    if !valid {
        return Ok(missing);
    }
    if host
        .database
        .edit_records(|db| webhook::rate_limit(db, key, Utc::now().timestamp_millis()))?
    {
        return Ok(("rate_limited", String::new()));
    }
    let request = Captured::new(method, key, headers, query, body, &Value::Null);
    let payload = json!({"method":method,"headers":request.headers,"query":request.query,"body":request.text});
    let name = required(&hook, "workflow")?;
    let Some(def) = catalog::find(&catalog.definitions, name, &hook["version"]) else {
        return Ok(missing);
    };
    let mut runtime = runtime::Runtime::load(required(def, "program")?)?;
    let custom = runtime.hook_key(
        name,
        &hook["version"],
        required(&hook["trigger"], "name")?,
        &payload,
    )?;
    let delivery = custom
        .or_else(|| {
            crate::cloud::delivery(host, key, headers).map(|proof| format!("relay:{}", proof.id))
        })
        .or_else(|| {
            [
                "x-github-delivery",
                "x-gitlab-event-uuid",
                "x-gitea-delivery",
                "x-forgejo-delivery",
                "webhook-id",
                "idempotency-key",
            ]
            .iter()
            .find_map(|k| headers.get(*k)?.to_str().ok().map(str::to_owned))
        });
    let input =
        json!({"workflow":name,"payload":payload,"key":delivery.map(|v|format!("hook:{key}:{v}"))});
    let new = id();
    let run = host
        .database
        .transaction(|db, _| start(db, &catalog.definitions, &input, &new, None))?;
    host.workflows.trigger.notify_one();
    Ok((if run == new { "accepted" } else { "duplicate" }, run))
}
