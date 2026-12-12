use super::*;
use journal::{Journal, complete, option, pause, progress, resume};
use std::collections::BTreeMap;

fn due(v: &Value) -> bool {
    v.as_str()
        .and_then(|s| crate::schedule::clock::date(s).ok())
        .is_some_and(|t| t <= Utc::now())
}
fn signal_fit(signal: &Value, doc: &Value, name: &str, state: &Value) -> bool {
    if signal["expires"]
        .as_i64()
        .is_none_or(|at| at < Utc::now().timestamp_millis())
    {
        return false;
    }
    if signal["runId"].is_string() {
        return signal["runId"] == doc["run"]["runId"] && signal["wait"] == name;
    }
    let workflow = signal["workflow"]
        .as_str()
        .or(signal["workflow"]["name"].as_str());
    workflow == doc["run"]["workflow"].as_str()
        && signal["channel"].is_string()
        && signal["channel"] == state["options"]["channel"]
}
fn ready(db: &Connection, doc: &Value, signals: &[Value]) -> Result<bool> {
    let run = &doc["run"];
    if run["endedAt"].is_string() {
        return Ok(doc["cleaned"] != true);
    }
    if run["status"] == "paused" {
        return Ok(due(&run["resumesAt"]));
    }
    if run["status"] == "running" {
        return Ok(true);
    }
    for (name, state) in doc["states"].as_object().into_iter().flatten() {
        if due(&state["until"]) {
            return Ok(true);
        }
        match state["op"].as_str() {
            Some("ask" | "wait") => {
                if signals.iter().any(|s| signal_fit(s, doc, name, state)) {
                    return Ok(true);
                }
            }
            Some("agent" | "agent.try") => {
                let Some(thread) = state["threadId"].as_str() else {
                    return Ok(true);
                };
                let turn = required(state, "turnId")?;
                if !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox WHERE thread=? AND run=?)",
                    (thread, turn),
                    |r| r.get::<_, bool>(0),
                )? {
                    return Ok(true);
                }
            }
            Some("invoke") => {
                let Some(child) = state["child"].as_str() else {
                    return Ok(true);
                };
                if super::run(db, child)?["run"]["endedAt"].is_string() {
                    return Ok(true);
                }
            }
            Some("pullRequests.wait") if !state["pollAt"].is_string() || due(&state["pollAt"]) => {
                return Ok(true);
            }
            Some("queue") => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

fn pending(db: &Connection) -> Result<Vec<Value>> {
    let mut q = db.prepare_cached(
        "SELECT value FROM records WHERE namespace='workflow-runs' AND
        (value->'run'->>'endedAt' IS NULL OR coalesce(value->>'cleaned',0)=0) ORDER BY rowid",
    )?;
    let rows = q.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}
fn run_rows(db: &Connection) -> Result<Vec<Value>> {
    let mut q=db.prepare_cached("SELECT value->'run' FROM records WHERE namespace='workflow-runs' ORDER BY rowid DESC LIMIT 500")?;
    let rows = q.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

fn advance_waits(
    host: &Host,
    db: &Connection,
    doc: &mut Value,
    defs: &[Value],
    def: &Value,
) -> Result<()> {
    let states = doc["states"]
        .as_object()
        .context("Missing workflow state")?
        .clone();
    for (name, state) in states {
        if doc["run"]["status"] == "paused" {
            break;
        }
        let name = name.as_str();
        let timeout = due(&state["until"]);
        match required(&state, "op")? {
            "sleep" if timeout => complete(doc, name, Value::Null, Value::Null)?,
            "ask" | "wait" => {
                let mut signals = records::list(db, SIGNALS)?;
                signals.reverse();
                if let Some(signal) = signals
                    .iter()
                    .find(|signal| signal_fit(signal, doc, name, &state))
                {
                    commands::answer(doc, name, &signal["value"])?;
                    records::delete(db, SIGNALS, required(signal, "id")?)?;
                } else if timeout {
                    complete(doc, name, option(None), Value::Null)?;
                }
            }
            "agent" | "agent.try" => {
                if !agent::poll(host, db, doc, name, def)? && timeout {
                    agent::interrupt(db, &state, "Workflow step timed out")?;
                    agent::failed(doc, name, def, "Agent timed out")?;
                }
            }
            "invoke" => {
                let parent = required(&doc["run"], "runId")?;
                if let Some(key) = state["child"].as_str() {
                    let child = run(db, key)?;
                    let r = &child["run"];
                    if r["endedAt"].is_string() {
                        let value = json!({"id":key,"runId":key,"outcome":r["status"],"value":r["result"],"reason":r["detail"]});
                        complete(doc, name, value.clone(), value)?;
                    }
                } else {
                    let params = json!({"workflow":state["workflow"],"payload":state["payload"],
                        "key":state["options"]["key"],"subject":state["options"]["subject"]});
                    let child = start(db, defs, &params, &id(), Some((parent, name)))?;
                    ensure!(parent != child, "A workflow cannot wait for itself");
                    doc["states"][name]["child"] = json!(child);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn grants(doc: &mut Value, occupied: &mut BTreeMap<String, usize>) -> Result<bool> {
    let requests = doc["states"]
        .as_object()
        .context("Missing workflow states")?
        .iter()
        .filter(|(_, v)| v["op"] == "queue")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect::<Vec<_>>();
    if requests.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    for (key, v) in requests {
        let pool = required(&v, "pool")?.to_owned();
        let used = occupied.entry(pool.clone()).or_default();
        let limit = v["limit"].as_u64().context("Missing pool size")? as usize;
        if *used >= limit {
            continue;
        }
        *used += 1;
        doc["grants"][&key] = v.clone();
        if flag(&v, "whole") {
            complete(doc, &key, Value::Null, Value::Null)?;
        } else {
            doc["states"].as_object_mut().unwrap().remove(&key);
            resume(doc);
        }
        changed = true;
    }
    Ok(changed)
}

fn recover_grants(doc: &mut Value) -> bool {
    let Some(requests) = doc.as_object_mut().unwrap().remove("suspended") else {
        return false;
    };
    let Some(map) = requests.as_object() else {
        return false;
    };
    if map.is_empty() {
        return false;
    }
    for (key, v) in map {
        doc["states"][key] = v.clone();
        if let Ok(row) = journal::step_mut(doc, key) {
            row["status"] = json!("running");
            row["endedAt"] = Value::Null;
        }
    }
    doc["run"]["status"] = json!("waiting");
    doc["run"]["detail"] = json!("queue");
    true
}

impl Host {
    pub(super) fn tick_workflows(&self) -> Result<()> {
        if !self.workflows_enabled()? {
            return Ok(());
        }
        let mut catalog = self.workflow_catalog()?;
        catalog.refresh(self)?;
        let defs = &catalog.definitions;
        triggers::schedule(self, defs)?;
        let candidates = self.database.read(pending)?;
        if candidates.is_empty() {
            return Ok(());
        }
        let mut occupied = BTreeMap::<String, usize>::new();
        for doc in &candidates {
            for grant in doc["grants"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(_, v)| v)
            {
                *occupied
                    .entry(required(grant, "pool")?.to_owned())
                    .or_default() += 1;
            }
        }
        let signals = self.database.list(SIGNALS)?;
        let mut advanced = 0;
        for entry in candidates {
            if advanced >= 48 || self.shutdown.is_cancelled() {
                break;
            }
            let key = required(&entry["run"], "runId")?;
            let mut doc = self.database.read(|db| run(db, key))?;
            let Some(def) = catalog::find(
                defs,
                required(&doc["run"], "workflow")?,
                &doc["run"]["version"],
            ) else {
                continue;
            };
            if !self.database.read(|db| ready(db, &doc, &signals))? {
                continue;
            }
            let original = doc.clone();
            let result = (|| -> Result<()> {
                if doc["run"]["status"] == "paused" {
                    resume(&mut doc);
                }
                if doc["run"]["status"] == "running" {
                    recover_grants(&mut doc);
                }
                let granted = grants(&mut doc, &mut occupied)?;
                if !granted
                    && doc["run"]["status"] == "waiting"
                    && doc["states"]
                        .as_object()
                        .is_some_and(|s| s.values().all(|v| v["op"] == "queue"))
                {
                    return Ok(());
                }
                if doc["run"]["endedAt"].is_null()
                    && doc["states"].as_object().is_some_and(|s| !s.is_empty())
                {
                    let mut next = doc.clone();
                    forge::poll(self, &mut next)?;
                    self.database.transaction(|db, _| {
                        advance_waits(self, db, &mut next, defs, def)?;
                        if next != original {
                            progress(&mut next);
                            save(db, &next)?;
                        }
                        Ok(())
                    })?;
                    doc = next;
                }
                if doc["run"]["endedAt"].is_null() && doc["run"]["status"] != "running" {
                    if doc != original {
                        self.workflows.trigger.notify_one();
                    }
                    return Ok(());
                }
                let (values, runs) = self.database.read(|db| Ok((store(db)?, run_rows(db)?)))?;
                let mut j = Journal::new(doc.clone(), values.clone(), runs);
                j.host = Some(self);
                let script = required(def, "program")?;
                let result =
                    runtime::Runtime::load(script).and_then(|mut runtime| runtime.execute(&mut j));
                if let Err(e) = result {
                    if j.doc["run"]["endedAt"].is_string() {
                        j.doc["cleanupError"] = json!(e.to_string());
                        j.doc["cleaned"] = json!(true);
                    } else {
                        pause(&mut j.doc, &e.to_string(), true, def);
                    }
                }
                let mut next = j.doc;
                self.database.transaction(|db, _| {
                    if values != j.store {
                        records::put(db, STORE, "values", &j.store)?;
                    }
                    if next["run"]["status"] != "paused" {
                        let names = next["states"]
                            .as_object()
                            .context("Malformed workflow states")?
                            .iter()
                            .filter_map(|(name, s)| {
                                (matches!(s["op"].as_str(), Some("agent" | "agent.try"))
                                    && s["turnId"].is_null())
                                .then_some(name.clone())
                            })
                            .collect::<Vec<_>>();
                        for name in names {
                            agent::launch(self, db, &mut next, &name, def, None)?;
                            if next["run"]["status"] == "paused" {
                                break;
                            }
                        }
                    }
                    progress(&mut next);
                    save(db, &next)?;
                    for effect in &j.side_effects {
                        commands::side_effect(db, defs, effect)?;
                    }
                    Ok(())
                })?;
                advanced += 1;
                self.jobs.notify_one();
                self.workflows.trigger.notify_one();
                Ok(())
            })();
            if let Err(e) = result {
                pause(&mut doc, &e.to_string(), true, def);
                self.database.edit_records(|db| save(db, &doc))?;
            }
        }
        Ok(())
    }
}
