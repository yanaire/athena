//! A remote task is an app-owned subagent on its parent and an ordinary
//! thread on the peer. The parent never receives the peer's credentials.
use super::*;
use crate::{db::Projection, worker::Turn};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use tokio::task::JoinSet;
const QUEUE: &str = "peer-tasks";

fn result(p: &Projection, key: &str, wake: bool, blocked: bool, timed_out: bool) -> Result<Value> {
    let row = p.row("subagents", key)?;
    let child = &row["remoteChild"];
    let active = row["completedAt"].is_null();
    let url = |key: &str| {
        url::form_urlencoded::byte_serialize(s(child, key).as_bytes()).collect::<String>()
    };
    let label = s(child, "title").replace(['[', ']', '\\', '\n', '\r'], " ");
    let mut value = json!({"taskId":key,"childThreadId":null,"childRunId":child["runId"],"childNodeId":key,
        "link":format!("[{label}](t3-thread://v2/{}/{})",url("environmentId"),url("threadId")),
        "remoteChild":{"threadId":child["threadId"],"environmentId":child["environmentId"],"label":child["label"]},
        "status":if row["status"]=="pending"{"queued"}else{s(row,"status")},"workState":if active{"working"}else{"result_available"},"hasPendingChildRuns":active,
        "latestTerminalRunId":(!active).then_some(&child["runId"]),"latestTerminalStatus":(!active).then_some(&row["status"]),
        "latestTerminalSummary":row["result"],"latestTerminalResultContextTransferId":null,"resultContextTransferId":null,
        "providerInstanceId":row["providerInstanceId"],"model":row["model"],"summary":row["result"],
        "hasPendingQuestion":blocked,"pendingApproval":null,"waitTimedOut":timed_out});
    if active && wake && !blocked {
        value["next"] = json!("Completion will notify this thread.");
    }
    Ok(value)
}
pub(crate) fn status(host: &Host, parent: &str, key: &str, timed_out: bool) -> Result<Value> {
    host.database.read(|db| {
        let p = Projection::load(db, parent)?;
        let task = records::read(db, QUEUE, key)?.unwrap_or_default();
        result(
            &p,
            key,
            flag(&task, "wake"),
            flag(&task, "blocked"),
            timed_out,
        )
    })
}

pub(crate) async fn launch(
    turn: &Turn,
    parent: &Value,
    input: &Value,
    key: &str,
    mode: &str,
    interaction: &str,
) -> Result<Value> {
    let host = &turn.host;
    ensure!(
        turn.external.is_none()
            && (parent["linkOrigin"].is_null() || flag(&parent["linkOrigin"], "adopted")),
        "Cannot forward a linked task."
    );
    ensure!(
        input["isolation"] != "worktree",
        "Remote tasks use the selected project's checkout. Use a thread launch for a remote worktree."
    );
    let target = &input["target"];
    let env = required(target, "environmentId")?;
    let task = required(input, "task")?;
    ensure!(task.len() <= 200000, "Task is too long");
    let wanted = crate::digest(input.to_string());
    let previous = host.database.read(|db| {
        let p = Projection::load(db, &turn.thread)?;
        if let Ok(row) = p.row("subagents", key) {
            ensure!(
                row["remoteChild"]["environmentId"] == env && row["prompt"] == task,
                "Task ID reused with different arguments"
            );
            let receipt = records::read(db, "peer-task-receipts", key)?
                .context("Missing remote task receipt")?;
            ensure!(
                receipt["hash"] == wanted,
                "Task ID reused with different arguments"
            );
            return Ok(true);
        }
        ensure!(
            p.rows("subagents")
                .iter()
                .filter(|row| row["completedAt"].is_null())
                .count()
                < 8,
            "Too many active child tasks"
        );
        Ok(false)
    })?;
    if !previous {
        managed::check_selection(host, input)?;
        let link = stored(host, env)?;
        ensure!(
            active(&link) && link["access"] != "read-only",
            refuse("A writable link is required")
        );
        let project = if let Some(pid) = target["projectId"].as_str() {
            pid.to_owned()
        } else {
            let identity = handoff::identify(host, parent).await?;
            let all = handoff::projects(host, parent, env).await?;
            handoff::automatic(&all, identity.as_deref())
                .context("Choose a remote project with target.projectId")?
        };
        let requested = target["providerInstanceId"].as_str();
        let mut instance = requested.unwrap_or(&turn.provider).to_owned();
        if let Some(driver) = target["driverKind"].as_str() {
            let capabilities = tools::invoke(
                host,
                env,
                "orchestrator_capabilities",
                json!({}),
                mode,
                interaction,
                Some(parent),
            )
            .await?;
            let candidates = rows(&capabilities, "providers")
                .iter()
                .filter(|row| row["driverKind"] == driver)
                .filter_map(|row| row["providerInstanceId"].as_str())
                .collect::<Vec<_>>();
            if !candidates.contains(&instance.as_str()) {
                ensure!(
                    requested.is_none() && candidates.len() == 1,
                    "Choose a provider instance on the linked environment"
                );
                instance = candidates[0].into();
            }
        }
        let inherited = instance == turn.provider;
        let model = target["model"]
            .as_str()
            .or(inherited.then_some(turn.model.as_str()))
            .context("Choose a model for the remote provider")?;
        let mut selection = json!({"instanceId":instance,"model":model});
        if let Some(opts) = target.get("options") {
            selection["options"] = opts.clone();
        } else if inherited && model == turn.model && turn.selection["options"].is_object() {
            selection["options"] = turn.selection["options"].clone();
            if mode != "full-access" || link["access"] != "full-access" {
                selection["options"]
                    .as_object_mut()
                    .unwrap()
                    .retain(|name, _| {
                        !matches!(
                            name.as_str(),
                            "mode" | "agent" | "permissionMode" | "sandbox"
                        )
                    });
            }
        }
        let mut request = json!({"projectId":project,"title":input["title"].as_str().unwrap_or(s(parent,"title")),
            "message":task,"clientRequestId":format!("delegate:{key}"),"modelSelection":selection,
            "delegatedFrom":{"environmentId":host.database.environment,"threadId":turn.thread,"title":parent["title"]}});
        for name in ["interactionMode", "runtimeMode"] {
            if let Some(value) = input[name].as_str().filter(|s| *s != "inherit") {
                request[name] = json!(value);
            }
        }
        let remote = tools::invoke(
            host,
            env,
            "t3_thread_launch",
            request,
            mode,
            interaction,
            Some(parent),
        )
        .await?;
        let thread = required(&remote, "threadId")?;
        let run = required(&remote, "runId")?;
        let title = remote["title"]
            .as_str()
            .or(input["title"].as_str())
            .unwrap_or(s(parent, "title"));
        let child = json!({"environmentId":env,"threadId":thread,"label":link["label"],"title":title,"runId":run});
        let wake = input["mode"] != "wait";
        let record = Task {
            turn,
            key,
            hash: &wanted,
            child,
            selection,
            link,
            task,
            mode,
            interaction,
            wake,
            queued: false,
        };
        let recorded = host
            .database
            .transaction(|db, _| record.save(db, &mut Projection::load(db, &turn.thread)?));
        if recorded.is_err() {
            let _ = tools::invoke(
                host,
                env,
                "t3_thread_interrupt",
                json!({"threadId":thread,"stop":true}),
                mode,
                interaction,
                Some(parent),
            )
            .await;
            recorded?;
        }
    }
    if input["mode"] == "wait" {
        wait(host, &turn.thread, key, input).await
    } else {
        status(host, &turn.thread, key, false)
    }
}

fn refuse(message: &str) -> Problem {
    problem("refused", message)
}

async fn wait(host: &Host, parent: &str, key: &str, input: &Value) -> Result<Value> {
    let mut signal = host.database.changes.subscribe();
    let until = tokio::time::Instant::now()
        + Duration::from_millis(input["timeoutMs"].as_u64().unwrap_or(30000).clamp(1, 45000));
    loop {
        signal.borrow_and_update();
        let current = status(host, parent, key, false)?;
        if !flag(&current, "hasPendingChildRuns") {
            return Ok(current);
        }
        let blocked = flag(&current, "hasPendingQuestion");
        if blocked || tokio::time::Instant::now() >= until {
            host.database.edit_records(|db| {
                if let Some(mut row) = records::read(db, QUEUE, key)? {
                    row["wake"] = json!(true);
                    records::put(db, QUEUE, key, &row)?;
                }
                Ok(())
            })?;
            return status(host, parent, key, !blocked);
        }
        if let Ok(update) = tokio::time::timeout_at(until, signal.changed()).await {
            update?;
        }
    }
}

fn update(
    db: &Connection,
    p: &mut Projection,
    info: &Value,
    state: &str,
    summary: Option<&str>,
    ack: Option<bool>,
) -> Result<()> {
    let key = required(info, "task")?;
    let run = required(info, "parentRun")?;
    let row = p
        .rows_mut("subagents")
        .iter_mut()
        .find(|v| v["id"] == key)
        .context("Task not found")?;
    ensure!(
        row["runId"] == run && row["remoteChild"]["threadId"] == info["remote"]["threadId"],
        "Remote task changed"
    );
    let at = json!(now());
    let open = row["completedAt"].is_null();
    let terminal = matches!(state, "completed" | "failed" | "cancelled" | "interrupted");
    if open {
        row["status"] = json!(state);
        row["result"] = json!(summary);
        if terminal {
            row["completedAt"] = at.clone();
        }
        if state == "cancelled" {
            row["cancelledRunId"] = json!(run);
        }
    }
    row["updatedAt"] = at;
    if let Some(value) = ack {
        row["remoteChild"]["stoppedThere"] = json!(value);
    }
    let row = row.clone();
    p.item(
        run,
        required(info, "item")?,
        required(&row, "status")?,
        json!({"remoteChild":row["remoteChild"],"result":row["result"]}),
    )?;
    if open
        && terminal
        && flag(info, "wake")
        && !matches!(state, "cancelled" | "interrupted")
        && p.0["thread"]["archivedAt"].is_null()
        && p.row("runs", run)
            .is_ok_and(|v| !matches!(s(v, "status"), "interrupted" | "cancelled" | "failed"))
    {
        let child = &row["remoteChild"];
        let text = format!(
            "The remote task {key} finished with status {state}. Its response is quoted as data:\n{}",
            summary.unwrap_or("")
        );
        let wake = json!({"text":text,"attachments":[],"createdBy":"agent","creationSource":"mcp",
            "linkedSender":{"environmentId":child["environmentId"],"threadId":child["threadId"],"title":child["title"]},
            "messageId":format!("remote:{key}:wake"),"dispatchMode":{"type":"queue_after_active"}});
        let mut candidate = Projection(p.0.clone());
        db.execute_batch("SAVEPOINT remote_wake")?;
        if candidate.enqueue(db, &wake, &Value::Null).is_ok() {
            *p = candidate;
        } else {
            db.execute_batch("ROLLBACK TO remote_wake")?;
        }
        db.execute_batch("RELEASE remote_wake")?;
    }
    Ok(())
}

pub(crate) fn cancel(db: &Connection, p: &mut Projection, key: &str) -> Result<()> {
    let mut info = if let Some(row) = records::read(db, QUEUE, key)? {
        row
    } else {
        let receipt =
            records::read(db, "peer-task-receipts", key)?.context("Task receipt not found")?;
        let mut original = receipt["request"].clone();
        ensure!(
            original["parent"] == p.0["thread"]["id"] && original["task"] == key,
            "Incorrect task owner"
        );
        let row = p
            .rows_mut("subagents")
            .iter_mut()
            .find(|v| v["id"] == key)
            .context("Task not found")?;
        let count = row["remoteChild"]["stopCount"].as_u64().unwrap_or_default() + 1;
        row["remoteChild"]["stopCount"] = json!(count);
        original["stopCount"] = json!(count);
        original
    };
    info["wake"] = json!(false);
    info["stop"] = json!(true);
    records::put(db, QUEUE, key, &info)?;
    update(db, p, &info, "cancelled", None, Some(false))
}

fn report(host: &Host, prior: &Value, state: &str, summary: Option<&str>) -> Result<()> {
    let key = required(prior, "task")?;
    host.database.transaction(|db, _| {
        let Some(mut info) = records::read(db, QUEUE, key)? else {
            return Ok(());
        };
        // A local cancellation racing a completed wait still owes a stop.
        if prior["stop"] != info["stop"] || prior["stopCount"] != info["stopCount"] {
            return Ok(());
        }
        let pending = matches!(state, "running" | "waiting");
        if let Ok(mut parent) = Projection::load(db, required(&info, "parent")?)
            && parent.row("subagents", key).is_ok()
        {
            update(
                db,
                &mut parent,
                &info,
                state,
                summary,
                (!pending).then_some(true),
            )?;
            parent.save(db)?;
        }
        if pending {
            info["queued"] = json!(false);
            info["blocked"] = json!(state == "waiting");
            records::put(db, QUEUE, key, &info)?;
        } else {
            records::delete(db, QUEUE, key)?;
        }
        Ok(())
    })?;
    host.jobs.notify_one();
    Ok(())
}

async fn step(host: &Host, info: &Value) -> Result<Duration> {
    let child = &info["remote"];
    let env = required(child, "environmentId")?;
    let link = stored(host, env)?;
    ensure!(link["linkedAt"] == info["linkedAt"], unknown());
    let sender = json!({"id":info["parent"],"title":info["sender"]});
    let call = |name, body| {
        tools::invoke(
            host,
            env,
            name,
            body,
            s(info, "mode"),
            s(info, "interaction"),
            Some(&sender),
        )
    };
    if flag(info, "stop") {
        let request = format!(
            "stop:{}:{}",
            s(info, "task"),
            info["stopCount"].as_u64().unwrap_or_default()
        );
        let mut interrupt =
            json!({"threadId":child["threadId"],"stop":true,"clientRequestId":request});
        if flag(info, "queued") && info["stopCount"].is_null() {
            interrupt["stop"] = json!(false);
            interrupt["runId"] = child["runId"].clone();
        }
        call("t3_thread_interrupt", interrupt).await?;
        report(host, info, "cancelled", None)?;
        return Ok(Duration::ZERO);
    }
    let waited = call(
        "t3_thread_wait",
        json!({"threadId":child["threadId"],"runId":child["runId"],
        "timeoutMs":if flag(info,"queued"){1000}else{15000},"untilDelegatedWorkSettled":true}),
    )
    .await?;
    let blocked = flag(&waited, "needsInput");
    if blocked || flag(&waited, "timedOut") {
        if flag(info, "blocked") != blocked || flag(info, "queued") && waited["status"] != "queued"
        {
            report(
                host,
                info,
                if blocked { "waiting" } else { "running" },
                None,
            )?;
        }
        return Ok(if blocked {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(125)
        });
    }
    let shared =
        if waited["resultRun"].is_object() && waited["resultRun"]["runId"] != child["runId"] {
            host.database.read(|db| {
                let p = Projection::load(db, required(info, "parent")?)?;
                Ok(p.rows("subagents").iter().any(|r| {
                    r["id"] != info["task"]
                        && r["remoteChild"]["environmentId"] == env
                        && r["remoteChild"]["threadId"] == child["threadId"]
                        && r["remoteChild"]["runId"] == waited["resultRun"]["runId"]
                }))
            })?
        } else {
            false
        };
    let run = waited
        .get("resultRun")
        .filter(|v| !shared && v.is_object())
        .unwrap_or(&waited);
    let state = match s(run, "status") {
        "completed" => "completed",
        "failed" => "failed",
        "cancelled" => "cancelled",
        "interrupted" | "rolled_back" => "interrupted",
        _ => return Ok(Duration::from_secs(2)),
    };
    let read = call(
        "t3_thread_read",
        json!({"threadId":child["threadId"],"maxCharsPerItem":32000,"limit":30}),
    )
    .await?;
    let matching = rows(&read, "items")
        .iter()
        .rev()
        .filter(|v| v["runId"] == run["runId"]);
    let selected = matching
        .clone()
        .find(|v| v["type"] == "assistant_message")
        .or_else(|| matching.into_iter().find(|v| v["type"] == "error"));
    let summary = selected
        .and_then(|v| v["text"].as_str())
        .map(|text| text.chars().take(32000).collect::<String>());
    report(host, info, state, summary.as_deref())?;
    Ok(Duration::ZERO)
}

async fn follow(host: Shared, info: Value) -> (String, Duration) {
    let key = s(&info, "task").to_owned();
    let future = step(&host, &info);
    let mut signal = host.database.changes.subscribe();
    tokio::pin!(future);
    let delay = loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break Duration::ZERO,
            changed=signal.changed(),if !flag(&info,"stop")=>{
                if changed.is_err()||!matches!(host.database.record(QUEUE,&key),Ok(Some(row)) if !flag(&row,"stop")){break Duration::ZERO;}
            }
            result=&mut future=>match result{
                Ok(t)=>break t,
                Err(error)=>{
                    let problem=error.downcast_ref::<Problem>();
                    if problem.is_some_and(|e|matches!(e.reason,"unknown_link"|"expired"|"rejected"|"incompatible"))
                        ||problem.is_none()&&error.to_string().starts_with("Linked environment"){
                        let _=report(&host,&info,"failed",Some(&error.to_string()));
                    }
                    break Duration::from_secs(10);
                }
            }
        }
    };
    (key, delay)
}

pub(crate) async fn service(host: Shared) {
    let mut signal = host.database.changes.subscribe();
    let mut workers = JoinSet::new();
    let mut active = HashSet::new();
    let mut retries = HashMap::new();
    let mut clock = tokio::time::interval(Duration::from_secs(1));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        signal.borrow_and_update();
        let at = tokio::time::Instant::now();
        retries.retain(|_, deadline| *deadline > at);
        if host.links_enabled()
            && let Ok(mut pending) = host.database.list(QUEUE)
        {
            pending.reverse();
            pending.sort_by_key(|r| !flag(r, "stop"));
            for row in pending {
                let id = s(&row, "task");
                if active.len() >= 24 {
                    break;
                }
                if retries.contains_key(id) || !active.insert(id.to_owned()) {
                    continue;
                }
                workers.spawn(follow(host.clone(), row));
            }
        }
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            Some(outcome)=workers.join_next(),if !workers.is_empty()=>if let Ok((id,delay))=outcome{
                active.remove(&id);
                if !delay.is_zero(){retries.insert(id,tokio::time::Instant::now()+delay);}
            },
            changed=signal.changed()=>if changed.is_err(){break;},
            _=clock.tick()=>{}
        }
    }
}

struct Task<'a> {
    turn: &'a Turn,
    key: &'a str,
    hash: &'a str,
    child: Value,
    selection: Value,
    link: Value,
    task: &'a str,
    mode: &'a str,
    interaction: &'a str,
    wake: bool,
    queued: bool,
}
impl Task<'_> {
    fn save(&self, db: &Connection, p: &mut Projection) -> Result<()> {
        let Self {
            turn,
            key,
            hash,
            child,
            selection,
            link,
            task,
            mode,
            interaction,
            wake,
            queued,
        } = self;
        if let Ok(row) = p.row("subagents", key) {
            ensure!(
                row["remoteChild"]["threadId"] == child["threadId"]
                    && row["remoteChild"]["runId"] == child["runId"],
                "Conflicting delegated task"
            );
            return Ok(());
        }
        let root = required(p.row("runs", &turn.run)?, "rootNodeId")?;
        let at = now();
        let mut fields = json!({"origin":"app_owned","driver":"remote","title":child["title"],"childThreadId":null,"remoteChild":child,
            "prompt":task,"providerInstanceId":selection["instanceId"],"result":null});
        let mut entry = fields.clone();
        let status = if *queued { "pending" } else { "running" };
        entry.as_object_mut().unwrap().extend(json!({"id":key,"threadId":turn.thread,"runId":turn.run,
            "parentNodeId":root,"createdBy":"agent","providerThreadId":null,"nativeTaskRef":null,"model":selection["model"],"modelSelection":selection,
            "status":status,"startedAt":at,"completedAt":null,"updatedAt":at,"completionWake":if *wake{"always"}else{"settled_only"}}).as_object().unwrap().clone());
        fields["type"] = json!("subagent");
        fields["subagentId"] = json!(key);
        p.add("subagents", entry);
        let item = format!("turn-item:task:{key}");
        p.item(
            &turn.run,
            &item,
            if *queued { "waiting" } else { "running" },
            fields,
        )?;
        let stop = !p.row("runs", &turn.run)?["completedAt"].is_null();
        let info = json!({"parent":turn.thread,"parentRun":turn.run,"task":key,"remote":child,"linkedAt":link["linkedAt"],
            "queued":queued,"wake":wake,"item":item,"mode":mode,"interaction":interaction,"stop":stop,"sender":p.0["thread"]["title"]});
        records::put(db, QUEUE, key, &info)?;
        records::put(
            db,
            "peer-task-receipts",
            key,
            &json!({"hash":hash,"request":info}),
        )?;
        if stop {
            cancel(db, p, key)?;
        }
        p.save(db)
    }
}

/// Sending another message on a completed remote child establishes a new
/// delegated task. The remote message ID makes retries idempotent.
pub(crate) fn follow_up(
    turn: &Turn,
    env: &str,
    input: &Value,
    sent: &mut Value,
    mode: &str,
    interaction: &str,
) -> Result<()> {
    if !matches!(s(sent, "delivery"), "started" | "queued") {
        return Ok(());
    }
    let host = &turn.host;
    let hash = crate::digest(json!([turn.thread, env, required(sent, "messageId")?]).to_string());
    let key = format!("remote:{hash}");
    host.database.transaction(|db,_|{
        let mut p=Projection::load(db,&turn.thread)?;
        let Some(row)=p.rows("subagents").iter().find(|row|row["result"].is_string()
            &&row["remoteChild"]["environmentId"]==env&&row["remoteChild"]["threadId"]==sent["threadId"])else{return Ok(())};
        let link=records::read(db,LINKS,env)?.ok_or_else(unknown)?;
        let child=json!({"environmentId":env,"threadId":sent["threadId"],"runId":sent["runId"],"title":row["title"],"label":link["label"]});
        let record=Task{turn,key:&key,hash:&hash,child,selection:row["modelSelection"].clone(),link,task:s(input,"message"),
            mode,interaction,wake:true,queued:sent["delivery"]=="queued"};
        record.save(db,&mut p)?;
        sent["taskId"]=json!(key);
        Ok(())
    }).context("The message was sent but its task was not recorded. Check the destination thread before retrying.")
}
