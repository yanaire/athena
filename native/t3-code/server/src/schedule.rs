//! Durable tasks share the orchestration transaction with the turn they
//! dispatch. A missed acknowledgement or restart cannot launch it twice.
use crate::{
    Host, Shared,
    db::{self, Projection, records},
    flag, id, now, required,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) mod clock;
pub(crate) mod listener;
pub(crate) mod template;
pub(crate) mod webhook;
pub(crate) const TASKS: &str = "scheduled-tasks";

fn task(db: &Connection, key: &str) -> Result<Value> {
    records::read(db, TASKS, key)?.context("Scheduled task not found")
}

fn update_clock(t: &mut Value, at: DateTime<Utc>) -> Result<()> {
    let next = clock::next(&t["schedule"], at, clock::zone())?;
    t["nextRunAt"] = if t["enabled"] == true {
        json!(next.map(clock::iso))
    } else {
        Value::Null
    };
    Ok(())
}

fn check_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty()
            && key.len() <= 160
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "Invalid task ID"
    );
    Ok(())
}

impl Host {
    fn upsert_task(&self, db: &Connection, input: &Value) -> Result<Value> {
        let key = input["id"].as_str().map(str::to_owned).unwrap_or_else(id);
        check_key(&key)?;
        let previous = records::read(db, TASKS, &key)?.unwrap_or_default();
        ensure!(
            !flag(input, "requireExisting") || previous.is_object(),
            "Task was removed before saving"
        );
        let project = required(input, "projectId")?;
        self.project_root(&db::project(db, project)?)?;
        let title = required(input, "title")?.trim();
        let prompt = required(input, "prompt")?.trim();
        ensure!(
            title.chars().count() <= 256 && prompt.len() <= 1024 * 1024,
            "Task too large"
        );
        let at = Utc::now();
        let timestamp = clock::iso(at);
        let enabled = input["enabled"]
            .as_bool()
            .context("Missing enabled state")?;
        let mode = required(input, "runtimeMode")?;
        crate::policy::check_mode(mode)?;
        if input["schedule"]["type"] == "webhook" {
            crate::policy::require("webhookTasks")?;
        }
        let driver = crate::config::providers::driver(
            &crate::config::providers::stored(db)?,
            required(&input["modelSelection"], "instanceId")?,
        )?;
        required(&input["modelSelection"], "model")?;
        ensure!(
            crate::config::providers::modes(&driver).contains(&mode),
            "Requested mode is unavailable"
        );
        ensure!(
            matches!(required(input, "interactionMode")?, "default" | "plan"),
            "Invalid interaction mode"
        );
        let strategy = &input["workspaceStrategy"];
        match required(strategy, "type")? {
            "root" => {}
            "existing_worktree" => {
                self.roots
                    .resolve(std::path::Path::new(required(strategy, "worktreePath")?))?;
            }
            "worktree" => {
                required(strategy, "baseRef")?;
            }
            _ => bail!("Invalid task workspace"),
        }
        let mut bound = if flag(input, "unbindThread") {
            None
        } else {
            input["threadId"].as_str().or(previous["threadId"].as_str())
        };
        let thread_mode = input["threadMode"]
            .as_str()
            .or_else(|| {
                if input["threadId"].is_string() || flag(input, "unbindThread") {
                    None
                } else {
                    previous["threadMode"].as_str()
                }
            })
            .unwrap_or(if bound.is_some() {
                "continue"
            } else {
                "new_thread"
            });
        ensure!(
            matches!(thread_mode, "new_thread" | "continue" | "fresh_session"),
            "Invalid thread mode"
        );
        if thread_mode == "new_thread" {
            bound = None;
        }
        if let Some(thread) = bound {
            let p = Projection::load(db, thread)?;
            ensure!(
                p.0["thread"]["projectId"] == project,
                "Task thread belongs to a different project"
            );
            self.thread_cwd(db, &p)?;
        }
        let mut schedule = input["schedule"].clone();
        if schedule["type"] == "once" {
            schedule["runAt"] = json!(clock::iso(clock::date(required(&schedule, "runAt")?)?));
        }
        let mut record = json!({"id":key,"title":title,"prompt":prompt,"enabled":enabled,"schedule":schedule,
            "projectId":project,"threadId":bound,"threadMode":thread_mode,"workspaceStrategy":strategy,
            "modelSelection":input["modelSelection"],"runtimeMode":mode,"interactionMode":input["interactionMode"],
            "createdBy":previous["createdBy"].as_str().or(input["createdBy"].as_str()).unwrap_or("user"),
            "creationSource":input["creationSource"].as_str().unwrap_or("web"),
            "createdAt":previous.get("createdAt").cloned().unwrap_or_else(||json!(timestamp)),"updatedAt":timestamp,
            "lastRunAt":previous["lastRunAt"],"lastRunStatus":previous["lastRunStatus"].as_str().unwrap_or("never"),
            "lastRunError":previous["lastRunError"],"runCount":previous["runCount"].as_u64().unwrap_or(0)});
        if schedule["type"] == "webhook" {
            webhook::configure(self, db, &mut record, &previous)?;
        } else {
            webhook::remove(db, &key)?;
        }
        update_clock(&mut record, at)?;
        ensure!(
            !enabled || schedule["type"] != "once" || record["nextRunAt"].is_string(),
            "One-time schedules must be in the future"
        );
        if enabled
            && previous["enabled"] == true
            && previous["schedule"] == record["schedule"]
            && previous["nextRunAt"].is_string()
        {
            record["nextRunAt"] = previous["nextRunAt"].clone();
        }
        records::put(db, TASKS, &key, &record)?;
        Ok(json!({"task":record}))
    }

    pub(crate) fn schedule_api(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "scheduledTasks.subscribe" => {
                return self.database.read(|db| {
                    let mut tasks = records::list(db, TASKS)?;
                    for entry in &mut tasks {
                        webhook::decorate(self, db, entry)?;
                    }
                    Ok(json!({"tasks":tasks,"timeZone":clock::zone().name()}))
                });
            }
            "scheduledTasks.listWebhookDeliveries" | "scheduledTasks.getWebhookDelivery" => {
                return webhook::deliveries(self, method, input);
            }
            _ => {}
        }
        let mut request = input.clone();
        if request["commandId"].is_null() {
            request["commandId"] = json!(id());
        }
        let mut value = self.database.command(method, &request, |db, _| {
            if method == "scheduledTasks.upsert" {
                return self.upsert_task(db, input);
            }
            let key = required(input, "id")?;
            check_key(key)?;
            let mut t = task(db, key)?;
            match method {
                "scheduledTasks.delete" => {
                    webhook::remove(db, key)?;
                    records::delete(db, TASKS, key)?;
                    records::delete(db, "scheduled-active", key)?;
                    return Ok(json!({"id":key}));
                }
                "scheduledTasks.setEnabled" => {
                    if t["schedule"]["type"] == "webhook" && input["enabled"] == true {
                        crate::policy::require("webhookTasks")?;
                    }
                    t["enabled"] = json!(
                        input["enabled"]
                            .as_bool()
                            .context("Invalid enabled state")?
                    );
                    update_clock(&mut t, Utc::now())?;
                    ensure!(
                        t["enabled"] != true
                            || t["schedule"]["type"] != "once"
                            || !t["nextRunAt"].is_null(),
                        "This one-time task is in the past"
                    );
                }
                "scheduledTasks.rotateWebhookToken" => webhook::rotate(self, db, &mut t)?,
                "scheduledTasks.runNow" => {
                    ensure!(
                        t["schedule"]["type"] != "webhook",
                        "Send a webhook request to trigger this task"
                    );
                    self.launch_task(db, &mut t, None, false)?;
                }
                _ => bail!("Unknown scheduled task method"),
            }
            t["updatedAt"] = json!(now());
            records::put(db, TASKS, key, &t)?;
            Ok(json!({"task":t}))
        })?;
        self.jobs.notify_one();
        if value["task"].is_object() {
            self.database
                .read(|db| webhook::decorate(self, db, &mut value["task"]))?;
        }
        Ok(value)
    }

    fn launch_task(
        &self,
        db: &Connection,
        t: &mut Value,
        rendered: Option<&str>,
        due: bool,
    ) -> Result<()> {
        if t["schedule"]["type"] == "webhook" || rendered.is_some() {
            crate::policy::require("webhookTasks")?;
        }
        let key = required(t, "id")?.to_owned();
        ensure!(t["lastRunStatus"] != "running", "Task is already running");
        let project = required(t, "projectId")?;
        let bound = t["threadId"].as_str();
        let thread = bound.map(str::to_owned).unwrap_or_else(id);
        let mut p = if bound.is_some() {
            let mut p = Projection::load(db, &thread)?;
            ensure!(
                p.0["thread"]["projectId"] == project,
                "Task destination changed"
            );
            ensure!(
                p.0["thread"]["archivedAt"].is_null(),
                "Task destination is archived"
            );
            // A saved recurring task cannot silently raise a thread's permissions.
            ensure!(
                p.0["thread"]["runtimeMode"] == t["runtimeMode"],
                "The target thread's runtime mode changed. Review the schedule."
            );
            p.0["thread"]["interactionMode"] = t["interactionMode"].clone();
            p
        } else {
            let mut fields = json!({"title":t["title"],"createdBy":"system","creationSource":"server","modelSelection":t["modelSelection"],
                "runtimeMode":t["runtimeMode"],"interactionMode":t["interactionMode"],"branch":t["workspaceStrategy"]["branch"]});
            if t["workspaceStrategy"]["type"] == "existing_worktree" {
                fields["worktreePath"] = t["workspaceStrategy"]["worktreePath"].clone();
            }
            let p = Projection::new(&thread, project, &fields)?;
            p.insert(db)?;
            p
        };
        self.thread_cwd(db, &p)?;
        let prompt = rendered.unwrap_or(required(t, "prompt")?);
        let mut input = json!({"type":"message.dispatch","createdBy":"system","creationSource":"server","scheduledTaskId":key,"messageId":id(),
            "text":prompt,"attachments":[],"freshContext":t["threadMode"]=="fresh_session","modelSelection":t["modelSelection"],
            "dispatchMode":{"type":"queue_after_active"}});
        if rendered.is_some() {
            input["notification"] = json!({"type":"webhook"});
        }
        let strategy = if bound.is_none() {
            &t["workspaceStrategy"]
        } else {
            &Value::Null
        };
        let run = p.enqueue(db, &input, strategy)?;
        p.save(db)?;
        if t["threadMode"] != "new_thread" {
            t["threadId"] = json!(thread);
        }
        let at = Utc::now();
        t["runCount"] = json!(t["runCount"].as_u64().unwrap_or_default() + 1);
        t["lastRunAt"] = json!(clock::iso(at));
        t["lastRunStatus"] = json!("running");
        t["lastRunError"] = Value::Null;
        if due {
            update_clock(t, at)?;
            if t["schedule"]["type"] == "once" {
                t["enabled"] = json!(false);
            }
        }
        records::put(
            db,
            "scheduled-active",
            &key,
            &json!({"run":run,"thread":thread}),
        )?;
        Ok(())
    }

    pub(crate) fn poll_tasks(&self) -> Result<()> {
        let now = Utc::now();
        let stamp = clock::iso(now);
        let pending=self.database.read(|db|{
            let mut q=db.prepare_cached("SELECT key FROM records WHERE namespace='scheduled-tasks'
                AND value->>'enabled'=1 AND value->>'nextRunAt'<=? AND value->>'lastRunStatus'<>'running'
                ORDER BY value->>'nextRunAt' LIMIT 32")?;
            let list=q.query_map([&stamp],|r|r.get::<_,String>(0))?;
            Ok(list.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for key in pending {
            self.database.transaction(|db, _| {
                let Some(mut t) = records::read(db, TASKS, &key)? else {
                    return Ok(());
                };
                if !flag(&t, "enabled") || t["lastRunStatus"] == "running" {
                    return Ok(());
                }
                let Some(due) = t["nextRunAt"].as_str().map(clock::date).transpose()? else {
                    return Ok(());
                };
                if due > now {
                    return Ok(());
                }
                if t["schedule"]["type"] == "fixed_time" && (now - due).num_minutes() >= 10 {
                    update_clock(&mut t, now)?;
                } else {
                    db.execute_batch("SAVEPOINT launch_task")?;
                    let mut working = t.clone();
                    match self.launch_task(db, &mut working, None, true) {
                        Ok(()) => {
                            t = working;
                            db.execute_batch("RELEASE launch_task")?;
                        }
                        Err(e) => {
                            db.execute_batch("ROLLBACK TO launch_task; RELEASE launch_task")?;
                            t["lastRunError"] = json!(e.to_string());
                            t["lastRunStatus"] = json!("failed");
                            t["lastRunAt"] = json!(stamp);
                            update_clock(&mut t, now)?;
                            if t["schedule"]["type"] == "once" {
                                t["enabled"] = json!(false);
                            }
                        }
                    }
                }
                t["updatedAt"] = json!(stamp);
                records::put(db, TASKS, &key, &t)
            })?;
            self.jobs.notify_one();
        }
        webhook::flush(self, now)
    }
}

pub(crate) fn finish(
    db: &Connection,
    p: &Projection,
    run: &str,
    status: &str,
    reason: Option<&str>,
) -> Result<()> {
    let Some(key) = p
        .rows("messages")
        .iter()
        .find(|m| m["runId"] == run && m["scheduledTaskId"].is_string())
        .and_then(|v| v["scheduledTaskId"].as_str())
    else {
        return Ok(());
    };
    if records::read(db, "scheduled-active", key)?.is_none_or(|entry| entry["run"] != run) {
        return Ok(());
    }
    let Some(mut t) = records::read(db, TASKS, key)? else {
        return Ok(());
    };
    t["lastRunStatus"] = json!(if status == "completed" {
        "succeeded"
    } else {
        "failed"
    });
    t["lastRunError"] = if status == "completed" {
        Value::Null
    } else {
        json!(
            reason
                .unwrap_or(status)
                .chars()
                .take(1024)
                .collect::<String>()
        )
    };
    t["updatedAt"] = json!(now());
    records::put(db, TASKS, key, &t)?;
    records::delete(db, "scheduled-active", key)?;
    Ok(())
}

pub(crate) async fn service(host: Shared) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            _=interval.tick()=>{
                let host=host.clone();
                if !matches!(tokio::task::spawn_blocking(move||host.poll_tasks()).await,Ok(Ok(()))){
                    eprintln!("Scheduled task scan failed. Retrying.");
                }
            }
        }
    }
}
