use super::*;

// Only a successful invocation writes these times. Older runs, missing
// callbacks and failed cleanups can all have cleaned=true as well.
fn end_times(doc: &Value) -> Option<(&str, &str)> {
    use crate::schedule::clock::date;
    let receipt = doc.get("endReceipt")?;
    let run = &doc["run"];
    if doc["cleaned"] != true
        || doc.get("cleanupError").is_some()
        || !matches!(
            run["status"].as_str(),
            Some("completed" | "stopped" | "skipped" | "cancelled")
        )
        || doc["steps"]
            .as_array()?
            .iter()
            .any(|s| s["name"] == "onEnd")
    {
        return None;
    }
    let start = receipt["startedAt"].as_str()?;
    let end = receipt["endedAt"].as_str()?;
    let from = date(start).ok()?;
    let to = date(end).ok()?;
    (date(run["endedAt"].as_str()?).ok()? <= from
        && from <= to
        && to <= date(run["updatedAt"].as_str()?).ok()?)
    .then_some((start, end))
}

// WorkflowStore.subjectMatch considers only issue and pull-request touches
// beyond the declared subject. Compare the existing identities verbatim.
fn touched_subject(doc: &Value, subject: &Value) -> bool {
    subject.is_string()
        && list(doc, "references").iter().any(|r| {
            matches!(r["kind"].as_str(), Some("issue" | "pullRequest"))
                && (&r["key"] == subject || &r["url"] == subject)
        })
}

fn snapshot(
    db: &Connection,
    catalog: &catalog::Catalog,
    method: &str,
    input: &Value,
) -> Result<Value> {
    let mut docs = records::list(db, RUNS)?;
    docs.sort_by(|a, b| {
        b["run"]["startedAt"]
            .as_str()
            .cmp(&a["run"]["startedAt"].as_str())
    });
    for doc in &mut docs {
        if doc["run"]["endedAt"].is_null() {
            doc["run"]["retired"] = json!(
                catalog::find(
                    &catalog.definitions,
                    required(&doc["run"], "workflow")?,
                    &doc["run"]["version"]
                )
                .is_none()
            );
        }
    }
    if method == "workflows.counts" {
        return Ok(
            json!({"needsYou":docs.iter().map(|d|list(d,"questions").len()+usize::from(d["run"]["status"]=="paused")).sum::<usize>(),
            "active":docs.iter().filter(|d|d["run"]["endedAt"].is_null()).count(),"total":docs.len()}),
        );
    }
    if method == "workflows.get" {
        let key = required(input, "runId")?;
        let doc = docs
            .iter()
            .find(|d| d["run"]["runId"] == key)
            .context("Workflow run not found")?;
        let children = docs
            .iter()
            .filter(|d| d["run"]["parentRunId"] == key)
            .map(|d| &d["run"])
            .collect::<Vec<_>>();
        let mut steps = doc["steps"].clone();
        if let Some((start, end)) = end_times(doc)
            && let Some(rows) = steps.as_array_mut()
        {
            rows.push(
                json!({"name":"onEnd","kind":"step","status":"completed","attempts":1,
                "detail":null,"threadId":null,"environmentId":null,"result":null,"said":null,
                "startedAt":start,"endedAt":end}),
            );
        }
        return Ok(
            json!({"run":doc["run"],"steps":steps,"references":doc["references"],"questions":doc["questions"],"children":children}),
        );
    }
    if method == "workflows.about" {
        let subject = required(input, "subject")?;
        docs.retain(|d| {
            std::iter::once(&d["run"]["subject"])
                .chain(list(d, "references"))
                .any(|r| {
                    r["key"] == subject
                        || r["url"] == subject
                        || ["issue", "pullRequest"]
                            .iter()
                            .any(|&k| input[k].is_object() && input[k] == r["address"])
                })
        });
    }
    if method == "workflows.list" {
        docs.retain(|d| {
            let r = &d["run"];
            (input["status"].is_null() || r["status"] == input["status"])
                && (input["workflow"].is_null() || r["workflow"] == input["workflow"])
                && (input["tag"].is_null() || list(r, "tags").contains(&input["tag"]))
                && (input["subject"].is_null()
                    || r["subject"]["key"] == input["subject"]
                    || r["subject"]["url"] == input["subject"]
                    || touched_subject(d, &input["subject"]))
        });
    } else {
        docs.retain(|d| d["run"]["status"] != "skipped");
    }
    let mut displayed = vec![];
    let mut questions = vec![];
    let mut excluded = (0, 0);
    for (i, d) in docs.iter().enumerate() {
        let needs = d["run"]["status"] == "paused" || !list(d, "questions").is_empty();
        if method == "workflows.subscribe" && i >= 100 && (!needs || displayed.len() >= 500)
            || method == "workflows.about" && i >= 500
        {
            if needs {
                excluded.0 += 1;
                excluded.1 += list(d, "questions").len();
            }
            continue;
        }
        let mut r = d["run"].clone();
        // The upstream watcher counts cleanup but not queue entries. Raw
        // journal and runs() data are also used by scripts: don't alter them.
        if method == "workflows.subscribe"
            && let Some((start, _)) = end_times(d)
        {
            let steps = list(d, "steps").iter().filter(|row| row["kind"] != "queue");
            let running = steps
                .clone()
                .filter(|row| row["status"] == "running")
                .max_by(|a, b| a["startedAt"].as_str().cmp(&b["startedAt"].as_str()));
            let step = match running {
                Some(row) => {
                    json!({"name":row["name"],"kind":row["kind"],"status":"running","startedAt":row["startedAt"]})
                }
                None => {
                    json!({"name":"onEnd","kind":"step","status":"completed","startedAt":start})
                }
            };
            r["progress"] = json!({"step":step,
                "done":1+steps.clone().filter(|row|row["status"]=="completed").count(),
                "failed":steps.filter(|row|row["status"]=="failed").count()});
        }
        if let Some(text) = r["result"].as_str()
            && text.len() > 4096
        {
            r["result"] = json!(
                text.lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(256)
                    .collect::<String>()
            );
        }
        displayed.push(r);
        questions.extend(list(d, "questions"));
    }
    questions.sort_by_key(|q| q["askedAt"].as_str());
    let summaries = catalog::latest(&catalog.definitions)
        .into_iter()
        .map(catalog::summary)
        .collect::<Vec<_>>();
    let mut out = json!({"workflows":summaries,"runs":displayed,"questions":questions,"definition":catalog.revision()});
    if excluded.0 > 0 {
        out["unlisted"] = json!({"runs":excluded.0,"questions":excluded.1});
    }
    Ok(out)
}

pub fn answer(doc: &mut Value, name: &str, answer: &Value) -> Result<()> {
    let state = &doc["states"][name];
    ensure!(
        matches!(state["op"].as_str(), Some("ask" | "wait")),
        "No open question or wait"
    );
    let mut result = answer.clone();
    if state["op"] == "ask" {
        let choice = required(&result, "choice")?;
        let item = list(&state["options"], "choices")
            .iter()
            .find(|v| *v == choice || v["value"] == choice)
            .context("Unknown choice")?;
        if item["requireReason"] == true {
            required(&result, "reason")?;
        }
        result["answeredAt"] = json!(now());
        result["answeredBy"] = json!("user");
    } else {
        schema::check(&state["options"]["returns"], answer, "signal")?;
    }
    journal::complete(doc, name, journal::option(Some(&result)), result)?;
    journal::progress(doc);
    Ok(())
}

pub fn cancel(db: &Connection, doc: &mut Value, reason: Option<&str>, depth: u16) -> Result<()> {
    ensure!(depth <= 64, "Too many nested workflows");
    if doc["run"]["endedAt"].is_string() {
        return Ok(());
    }
    let key = required(&doc["run"], "runId")?.to_owned();
    for mut child in records::list(db, RUNS)?
        .into_iter()
        .filter(|d| d["run"]["parentRunId"] == key && d["run"]["endedAt"].is_null())
    {
        cancel(db, &mut child, reason, depth + 1)?;
        save(db, &child)?;
    }
    for state in doc["states"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, v)| v)
    {
        agent::interrupt(db, state, reason.unwrap_or("cancelled"))?;
    }
    for step in doc["steps"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter(|v| v["status"] == "running")
    {
        step["status"] = json!("failed");
        // The optional explanation belongs to the run, not to each interrupted step.
        step["detail"] = json!("cancelled");
        step["endedAt"] = json!(now());
    }
    doc["states"] = json!({});
    journal::finish(doc, "cancelled", Value::Null, json!(reason));
    Ok(())
}
pub fn signal(db: &Connection, input: &Value, broadcast: bool) -> Result<usize> {
    let key = input["id"].as_str().map(str::to_owned).unwrap_or_else(id);
    if records::read(db, SIGNALS, &key)?.is_some() {
        return Ok(0);
    }
    let mut count = 0;
    let channel = input["channel"].as_str();
    let name = input["workflow"]
        .as_str()
        .or(input["workflow"]["name"].as_str());
    ensure!(
        channel.is_some() && (name.is_some() || broadcast)
            || input["runId"].is_string() && input["wait"].is_string(),
        "Missing signal address"
    );
    let mut all = records::list(db, RUNS)?;
    all.sort_by(|a, b| {
        a["run"]["startedAt"]
            .as_str()
            .cmp(&b["run"]["startedAt"].as_str())
    });
    for mut doc in all {
        if doc["run"]["endedAt"].is_string() || name.is_some_and(|n| doc["run"]["workflow"] != n) {
            continue;
        }
        if let Some(run_id) = input["runId"].as_str()
            && doc["run"]["runId"] != run_id
        {
            continue;
        }
        let matches = doc["states"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, state)| {
                matches!(state["op"].as_str(), Some("ask" | "wait"))
                    && match channel {
                        Some(channel) => state["options"]["channel"] == channel,
                        None => input["wait"] == k.as_str(),
                    }
            })
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        for name in matches {
            answer(&mut doc, &name, &input["value"])?;
            save(db, &doc)?;
            count += 1;
            if !broadcast {
                return Ok(count);
            }
        }
    }
    if count == 0 && !broadcast {
        let ttl = input
            .get("ttl")
            .filter(|v| !v.is_null())
            .map(duration)
            .transpose()?
            .unwrap_or(604_800_000);
        if ttl > 0 {
            let mut pending = input.clone();
            pending["id"] = json!(key);
            pending["expires"] = json!(Utc::now().timestamp_millis() + ttl);
            records::put(db, SIGNALS, &key, &pending)?;
        }
    }
    Ok(count)
}

pub fn side_effect(db: &Connection, defs: &[Value], event: &Value) -> Result<()> {
    let args = &event["args"];
    let input = &args[0];
    match required(event, "op")? {
        "start" => {
            let mut params = if args[2].is_object() {
                args[2].clone()
            } else {
                json!({})
            };
            params["workflow"] = input.clone();
            params["payload"] = args[1].clone();
            start(db, defs, &params, required(event, "id")?, None)?;
        }
        "signal" | "signalAll" => {
            let mut address = input.clone();
            ensure!(address.is_object(), "Missing signal address");
            address["value"] = args[1].clone();
            if let Some(opts) = args[2].as_object() {
                address.as_object_mut().unwrap().extend(opts.clone());
            }
            signal(db, &address, event["op"] == "signalAll")?;
        }
        "cancel" => {
            let mut target = run(db, input.as_str().context("Missing run ID")?)?;
            cancel(db, &mut target, args[1].as_str(), 0)?;
            save(db, &target)?;
        }
        "withdraw" => {
            let mut target = run(db, required(input, "runId")?)?;
            let name = required(input, "wait")?;
            ensure!(
                matches!(target["states"][name]["op"].as_str(), Some("wait" | "ask")),
                "No open wait"
            );
            journal::complete(&mut target, name, journal::option(None), Value::Null)?;
            save(db, &target)?;
        }
        _ => bail!("Unsupported workflow command"),
    }
    Ok(())
}

impl Host {
    pub(crate) fn workflow_api(&self, method: &str, input: &Value) -> Result<Value> {
        let mut catalog = self.workflow_catalog()?;
        let enabled = self.workflows_enabled()?;
        if matches!(
            method,
            "workflows.saveDefinition" | "workflows.deleteDefinition"
        ) {
            let value = catalog.change(self, input, method == "workflows.deleteDefinition")?;
            self.workflows.trigger.notify_one();
            return Ok(value);
        }
        if enabled || method == "workflows.getDefinition" {
            catalog.refresh(self)?;
        }
        let defs = &catalog.definitions;
        match method {
            "workflows.subscribe"
            | "workflows.counts"
            | "workflows.get"
            | "workflows.about"
            | "workflows.list" => {
                return self
                    .database
                    .read(|db| snapshot(db, &catalog, method, input));
            }
            "workflows.getDefinition" => return Ok(catalog.state.clone()),
            "workflows.hooks" => return self.database.read(|db| triggers::hooks(self, db)),
            "workflows.storeList" => return self.database.read(store),
            _ => {}
        }
        let result = self.database.transaction(|db, _| {
            match method {
                "workflows.start" => {
                    ensure!(enabled, "Enable workflows before starting a run");
                    let run_id = start(db, defs, input, &id(), None)?;
                    return Ok(json!({"runId":run_id}));
                }
                "workflows.storeSet" | "workflows.storeDelete" => {
                    let mut values = store(db)?;
                    let key = required(input, "key")?;
                    if method == "workflows.storeSet" {
                        values[key] = input["value"].clone();
                    } else {
                        values.as_object_mut().unwrap().remove(key);
                    }
                    records::put(db, STORE, "values", &values)?;
                    return Ok(values);
                }
                "workflows.signal" | "workflows.signalAll" => {
                    return Ok(json!({"count":signal(db,input,method=="workflows.signalAll")?}));
                }
                _ => {}
            }
            let mut doc = run(db, required(input, "runId")?)?;
            ensure!(doc["run"]["endedAt"].is_null(), "Workflow already ended");
            match method {
                "workflows.resume" => {
                    ensure!(
                        doc["run"]["status"] == "paused",
                        "Only paused runs can resume"
                    );
                    ensure!(
                        catalog::find(
                            defs,
                            required(&doc["run"], "workflow")?,
                            &doc["run"]["version"]
                        )
                        .is_some(),
                        "Workflow version is missing"
                    );
                    journal::resume(&mut doc);
                }
                "workflows.answer" => {
                    let mut choice = json!({"choice":input["choice"]});
                    if let Some(reason) = input["reason"].as_str() {
                        choice["reason"] = json!(reason);
                    }
                    answer(&mut doc, required(input, "name")?, &choice)?;
                }
                "workflows.withdraw" => {
                    let name = required(input, "name")?;
                    ensure!(
                        matches!(doc["states"][name]["op"].as_str(), Some("wait" | "ask")),
                        "No open wait"
                    );
                    journal::complete(&mut doc, name, journal::option(None), Value::Null)?;
                }
                "workflows.cancel" => cancel(db, &mut doc, input["reason"].as_str(), 0)?,
                _ => bail!("Unknown workflow action"),
            }
            save(db, &doc)?;
            Ok(Value::Null)
        })?;
        self.workflows.trigger.notify_one();
        Ok(result)
    }
}
