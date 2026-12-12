use super::*;
use std::collections::HashSet;

pub struct Journal<'a> {
    pub host: Option<&'a Host>,
    pub code_step: Option<String>,
    pub call_index: usize,
    pub doc: Value,
    pub store: Value,
    pub side_effects: Vec<Value>,
    pub runs: Vec<Value>,
    pub seen: HashSet<String>,
    pub operations: usize,
    pub in_code: bool,
    pub held: Vec<String>,
}

pub fn create(
    def: &Value,
    payload: &Value,
    parent: Option<(&str, &str)>,
    run_id: &str,
) -> Result<Value> {
    schema::check(&def["payload"], payload, "payload")?;
    let at = now();
    Ok(json!({
        "run":{"runId":run_id,"workflow":def["name"],"version":def["version"],"title":def["name"],"status":"running",
            "detail":null,"result":null,"pauses":0,"retired":false,"resumesAt":null,
            "parentRunId":parent.map(|v|v.0),"parentStep":parent.map(|v|v.1),
            "startedAt":at,"updatedAt":at,"endedAt":null},
        "steps":[],"references":[],"questions":[],"payload":payload,"returns":{},"states":{},"grants":{},
    }))
}
pub fn option(v: Option<&Value>) -> Value {
    match v {
        Some(v) => json!({"_tag":"Some","value":v}),
        None => json!({"_tag":"None"}),
    }
}
pub fn subject(value: &Value) -> Result<Value> {
    let address = value.get("address").or(value.get("ref")).unwrap_or(value);
    if address["repository"].is_string() || address["tracker"].is_string() {
        return super::forge::reference(address, value);
    }
    let key = address
        .as_str()
        .or(address["url"].as_str())
        .or(value["url"].as_str())
        .or(address["threadId"].as_str())
        .or(address["key"].as_str())
        .map(str::to_owned)
        .or_else(|| {
            Some(format!(
                "{}#{}",
                address["repository"].as_str()?,
                address["number"].as_u64()?
            ))
        })
        .context("Expected a thread, issue, pull request or URL")?;
    let kind = if address["threadId"].is_string() {
        "thread"
    } else if address["repository"].is_string() {
        "pullRequest"
    } else if address["tracker"].is_string() {
        "issue"
    } else {
        "url"
    };
    let address = if address.is_string() {
        json!({"url":address})
    } else {
        address.clone()
    };
    Ok(
        json!({"kind":kind,"key":key,"address":address,"title":value["title"].as_str().unwrap_or_default(),
        "url":value["url"].as_str().or(address["url"].as_str())}),
    )
}
pub fn reference(doc: &mut Value, subject: Value, name: &str) {
    if let Some(item) = doc["references"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["kind"] == subject["kind"] && r["key"] == subject["key"])
    {
        for k in ["title", "url", "state"] {
            if subject[k].as_str().is_some_and(|s| !s.is_empty()) {
                item[k] = subject[k].clone();
            }
        }
        if !name.is_empty() && !list(item, "steps").iter().any(|s| s == name) {
            item["steps"].as_array_mut().unwrap().push(json!(name));
        }
    } else {
        let mut entry = subject;
        if !entry["state"].is_string() {
            entry["state"] = Value::Null;
        }
        entry["origin"] = json!(if name.is_empty() { "trigger" } else { "step" });
        entry["steps"] = if name.is_empty() {
            json!([])
        } else {
            json!([name])
        };
        doc["references"].as_array_mut().unwrap().push(entry);
    }
}
pub fn progress(doc: &mut Value) {
    let steps = list(doc, "steps");
    let last = steps
        .iter()
        .rev()
        .find(|s| s["status"] == "running")
        .or_else(|| steps.last());
    doc["run"]["progress"] = json!({"done":steps.iter().filter(|s|s["status"]=="completed").count(),
        "failed":steps.iter().filter(|s|s["status"]=="failed").count(),
        "step":last.map(|s|json!({"name":s["name"],"kind":s["kind"],"status":s["status"],"startedAt":s["startedAt"]}))});
    doc["run"]["updatedAt"] = json!(now());
}
pub fn finish(doc: &mut Value, status: &str, result: Value, detail: Value) {
    doc["run"]["status"] = json!(status);
    doc["run"]["result"] = result;
    doc["run"]["endedAt"] = json!(now());
    doc["run"]["resumesAt"] = Value::Null;
    doc["run"]["detail"] = detail;
    doc["questions"] = json!([]);
    doc["grants"] = json!({});
    progress(doc);
}
pub fn resume(doc: &mut Value) {
    doc["run"]["status"] = json!("running");
    doc["run"]["detail"] = Value::Null;
    doc["run"]["resumesAt"] = Value::Null;
    doc["run"]["updatedAt"] = json!(now());
}
pub fn pause(doc: &mut Value, reason: &str, auto: bool, def: &Value) {
    let n = doc["run"]["pauses"].as_u64().unwrap_or_default();
    let delays = def
        .get("resumeAfter")
        .cloned()
        .unwrap_or_else(|| json!([300000, 1200000, 4800000]));
    let next = if auto {
        delays
            .get(n as usize)
            .and_then(|v| duration(v).ok())
            .map(|ms| crate::schedule::clock::iso(Utc::now() + chrono::Duration::milliseconds(ms)))
    } else {
        None
    };
    doc["run"]["pauses"] = json!(n + 1);
    doc["run"]["resumesAt"] = json!(next);
    if doc["grants"].as_object().is_some_and(|s| !s.is_empty()) {
        doc["suspended"] = doc["grants"].clone();
    }
    doc["run"]["status"] = json!("paused");
    doc["run"]["detail"] = json!(reason.chars().take(4096).collect::<String>());
    doc["grants"] = json!({});
    progress(doc);
}
pub fn step_mut<'a>(doc: &'a mut Value, name: &str) -> Result<&'a mut Value> {
    doc["steps"]
        .as_array_mut()
        .context("Malformed journal")?
        .iter_mut()
        .find(|s| s["name"] == name)
        .context("Step not found")
}
pub fn complete(doc: &mut Value, name: &str, value: Value, stored: Value) -> Result<()> {
    let step = step_mut(doc, name)?;
    step["status"] = json!("completed");
    step["result"] = stored;
    step["detail"] = Value::Null;
    step["endedAt"] = json!(now());
    doc["returns"][name] = value;
    doc["states"].as_object_mut().unwrap().remove(name);
    doc["questions"]
        .as_array_mut()
        .unwrap()
        .retain(|q| q["name"] != name);
    doc["run"]["pauses"] = json!(0);
    resume(doc);
    Ok(())
}
pub fn fail(doc: &mut Value, name: &str, message: &str) -> Result<()> {
    let step = step_mut(doc, name)?;
    step["status"] = json!("failed");
    step["detail"] = json!(message);
    step["endedAt"] = json!(now());
    doc["states"].as_object_mut().unwrap().remove(name);
    Ok(())
}
impl Journal<'_> {
    pub fn new(doc: Value, store: Value, runs: Vec<Value>) -> Self {
        Self {
            doc,
            store,
            runs,
            host: None,
            code_step: None,
            call_index: 0,
            seen: HashSet::new(),
            operations: 0,
            side_effects: vec![],
            in_code: false,
            held: vec![],
        }
    }
    pub fn register(&mut self, name: &str, kind: &str) -> Result<Option<Value>> {
        ensure!(!self.in_code, "Cannot use {kind} from inside a code step");
        ensure!(
            !name.trim().is_empty()
                && name.len() <= 512
                && !name.contains('\0')
                && (!name.starts_with("@pool:") || kind == "queue"),
            "Invalid step name"
        );
        ensure!(
            self.seen.insert(name.to_string()),
            "Duplicate step name {name}"
        );
        if let Some(row) = list(&self.doc, "steps").iter().find(|s| s["name"] == name) {
            ensure!(
                row["kind"] == kind,
                "{name} changed kind. Keep the old version until its runs finish."
            );
            if row["status"] == "completed" {
                return Ok(self.doc["returns"].get(name).cloned());
            }
            if row["status"] == "failed" {
                let row = step_mut(&mut self.doc, name)?;
                row["attempts"] = json!(row["attempts"].as_u64().unwrap_or(0) + 1);
                row["status"] = json!("running");
                row["detail"] = Value::Null;
                row["startedAt"] = json!(now());
                row["endedAt"] = Value::Null;
            }
        } else {
            ensure!(
                list(&self.doc, "steps").len() < 2000,
                "Workflow step limit reached"
            );
            self.doc["steps"].as_array_mut().unwrap().push(json!({"name":name,"kind":kind,"status":"running","attempts":1,"detail":null,
                "threadId":null,"environmentId":null,"result":null,"said":null,"startedAt":now(),"endedAt":null}));
        }
        Ok(None)
    }
    pub fn wait(&mut self, name: &str, mut state: Value) -> Result<()> {
        let kind = required(&state, "op")?.to_owned();
        if self.doc["states"].get(name).is_none() {
            if let Some(timeout) = state["options"].get("timeout") {
                let ms = duration(timeout)?;
                state["until"] = json!(crate::schedule::clock::iso(
                    Utc::now() + chrono::Duration::milliseconds(ms)
                ));
            }
            let step = step_mut(&mut self.doc, name)?;
            step["detail"] = if kind == "sleep" {
                state["until"].clone()
            } else {
                json!(kind)
            };
            self.doc["states"][name] = state;
        }
        self.doc["run"]["status"] = json!("waiting");
        self.doc["run"]["detail"] = json!(format!("{kind} {name}"));
        Ok(())
    }
}
