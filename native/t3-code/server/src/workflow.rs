//! Durable T3 workflow definitions. Only the user's own definition is a
//! script. Rust owns all effects, journal writes, timers and orchestration.
use crate::{
    Host, Shared,
    db::{self, Projection, records},
    digest, flag, id, now, required,
};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use chrono::Utc;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

mod globals;
mod journal;
mod runtime;
mod schema;

fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}
fn duration(input: &Value) -> Result<i64> {
    let ms = if let Some(n) = input.as_f64() {
        n
    } else if let Some(text) = input.as_str() {
        let text = text.trim();
        let i = text
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(text.len());
        let n = text[..i].parse::<f64>().context("Expected a duration")?;
        let multiplier = match text[i..].trim().to_ascii_lowercase().as_str() {
            "ms" | "millis" | "millisecond" | "milliseconds" | "" => 1.,
            "s" | "second" | "seconds" => 1000.,
            "m" | "minute" | "minutes" => 60_000.,
            "h" | "hour" | "hours" => 3_600_000.,
            "d" | "day" | "days" => 86_400_000.,
            "w" | "week" | "weeks" => 604_800_000.,
            _ => bail!("Invalid duration unit"),
        };
        n * multiplier
    } else {
        bail!("Expected a duration")
    };
    ensure!(
        ms.is_finite() && (0.0..=3_153_600_000_000.).contains(&ms),
        "Invalid duration"
    );
    Ok(ms.round() as i64)
}

mod agent;
#[cfg(test)]
mod cancel_tests;
pub(crate) mod catalog;
mod commands;
mod engine;
mod forge;
#[cfg(test)]
mod subject_tests;
pub(crate) mod triggers;

const RUNS: &str = "workflow-runs";
const STORE: &str = "workflow-store";
const STARTS: &str = "workflow-starts";
const SIGNALS: &str = "workflow-signals";

pub(crate) struct Workflows {
    catalog: std::sync::Mutex<catalog::Catalog>,
    trigger: tokio::sync::Notify,
}
impl Default for Workflows {
    fn default() -> Self {
        Self {
            catalog: Default::default(),
            trigger: tokio::sync::Notify::new(),
        }
    }
}

fn run(db: &Connection, key: &str) -> Result<Value> {
    records::read(db, RUNS, key)?.context("Workflow run not found")
}
fn save(db: &Connection, doc: &Value) -> Result<()> {
    records::put(db, RUNS, required(&doc["run"], "runId")?, doc)
}
fn start(
    db: &Connection,
    defs: &[Value],
    input: &Value,
    run_id: &str,
    parent: Option<(&str, &str)>,
) -> Result<String> {
    let workflow = &input["workflow"];
    let name = workflow
        .as_str()
        .or(workflow["name"].as_str())
        .context("Missing workflow name")?;
    let key = input["key"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(|k| digest(json!([name, k]).to_string()));
    if let Some(key) = &key
        && let Some(id) = records::read(db, STARTS, key)?
    {
        return Ok(id.as_str().context("Missing run ID")?.to_owned());
    }
    let def =
        catalog::find(defs, name, &workflow["version"]).context("Unknown workflow or version")?;
    let mut doc = journal::create(def, &input["payload"], parent, run_id)?;
    if !input["subject"].is_null() {
        let subject = journal::subject(&input["subject"])?;
        doc["run"]["subject"] = subject.clone();
        journal::reference(&mut doc, subject, "");
    }
    if def["concurrency"].is_number() {
        let queue = format!("@pool:{name}");
        doc["states"][&queue] =
            json!({"op":"queue","pool":name,"limit":def["concurrency"],"whole":true});
        doc["run"]["status"] = json!("waiting");
        doc["run"]["detail"] = json!(format!("queue {name}"));
        doc["steps"] = json!([{"name":queue,"kind":"queue","status":"running","attempts":1,"detail":name,"threadId":null,
            "environmentId":null,"result":null,"said":null,"startedAt":now(),"endedAt":null}]);
    }
    save(db, &doc)?;
    if let Some(key) = &key {
        records::put(db, STARTS, key, &json!(run_id))?;
    }
    Ok(run_id.into())
}

fn store(db: &Connection) -> Result<Value> {
    Ok(records::read(db, STORE, "values")?.unwrap_or_else(|| json!({})))
}

impl Host {
    fn workflow_catalog(&self) -> Result<std::sync::MutexGuard<'_, catalog::Catalog>> {
        self.workflows
            .catalog
            .lock()
            .map_err(|_| anyhow!("Workflow catalog unavailable"))
    }
    fn workflows_enabled(&self) -> Result<bool> {
        Ok(flag(&self.database.settings()?, "workflowsEnabled"))
    }
}

pub(crate) async fn service(host: Shared) {
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut settings = host.database.config_changes.subscribe();
    loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            _=host.workflows.trigger.notified()=>{},
            _=settings.changed()=>{},
            _=timer.tick()=>{}
        }
        let host = host.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || host.tick_workflows()).await,
            Ok(Ok(()))
        ) {
            eprintln!("Could not advance workflows. Retrying.");
        }
    }
}
