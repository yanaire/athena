//! The child relation and both thread projections commit together. A
//! completed async request wakes its parent at most once, through the same
//! queue as a normal message. Synchronous callers consume the result directly.
use super::*;
use rusqlite::Connection;
const LINKS: &str = "agent-children";

pub(super) fn lineage(db: &Connection, parent: &Projection, p: &mut Projection) -> Result<()> {
    let thread = &parent.0["thread"];
    let pid = required(thread, "id")?;
    let mut ancestor = pid.to_owned();
    let mut depth = 0;
    while let Some(link) = records::read(db, LINKS, &ancestor)? {
        depth += 1;
        ensure!(depth < 4, "Maximum task depth reached");
        ancestor = required(&link, "parent")?.to_owned();
    }
    let children = parent
        .rows("subagents")
        .iter()
        .filter(|v| v["completedAt"].is_null())
        .count();
    ensure!(children < 8, "Too many active child tasks");
    p.0["thread"]["lineage"] = json!({"parentThreadId":pid,"relationshipToParent":"subagent",
        "rootThreadId":thread["lineage"]["rootThreadId"].as_str().unwrap_or(pid)});
    Ok(())
}

impl Call<'_> {
    pub(super) fn attach_child(
        &self,
        db: &Connection,
        parent: &mut Projection,
        p: &Projection,
        task: &str,
        driver: &str,
        prompt: &str,
    ) -> Result<()> {
        let t = &p.0["thread"];
        let child = required(t, "id")?;
        let run = p.rows("runs").first().context("Missing child run")?;
        let now = now();
        let parent_node = &parent.row("runs", &self.turn.run)?["rootNodeId"];
        let basic = json!({"origin":"app_owned","title":t["title"],"driver":driver,"providerInstanceId":t["providerInstanceId"],
            "childThreadId":child,"prompt":prompt,"result":null});
        let entry = merged(
            basic.clone(),
            json!({"id":task,"threadId":self.turn.thread,"runId":self.turn.run,
            "parentNodeId":parent_node,"createdBy":"agent","providerThreadId":null,"nativeTaskRef":null,
            "model":t["modelSelection"]["model"],"modelSelection":t["modelSelection"],"status":"running",
            "startedAt":now,"completedAt":null,"updatedAt":now}),
        );
        parent.add("subagents", entry);
        let key = format!("turn-item:task:{task}");
        parent.item(
            &self.turn.run,
            &key,
            "running",
            merged(basic, json!({"type":"subagent","subagentId":task})),
        )?;
        parent.save(db)?;
        records::put(
            db,
            LINKS,
            child,
            &json!({"parent":self.turn.thread,"parentRun":self.turn.run,"task":task,
            "child":child,"run":run["id"],"wake":self.input["mode"]!="wait","key":key}),
        )
    }
    fn child(&self, task: &str) -> Result<(Value, Projection)> {
        let parent = self.projection(&self.turn.thread, false)?;
        let child = required(parent.row("subagents", task)?, "childThreadId")?;
        let info = self
            .host
            .database
            .record(LINKS, child)?
            .filter(|v| v["task"] == task && v["parent"] == self.turn.thread)
            .context("Not a child of this thread")?;
        Ok((info, self.projection(child, true)?))
    }
    pub(super) fn cancel_child(&self, task: &str) -> Result<Value> {
        let parent = self.projection(&self.turn.thread, false)?;
        let row = parent.row("subagents", task)?;
        if row["remoteChild"].is_object() {
            self.dispatch(
                &self.turn.thread,
                "subagent.stop",
                json!({"runId":row["runId"],"subagentId":task}),
            )?;
            return Ok(json!({"taskId":task,"status":"cancel_requested"}));
        }
        let (info, p) = self.child(task)?;
        let run = p.row("runs", required(&info, "run")?)?;
        if run["completedAt"].is_string() {
            return Ok(json!({"taskId":task,"status":run["status"]}));
        }
        self.dispatch(
            required(&info, "child")?,
            "thread.stop",
            json!({"holdQueue":true}),
        )?;
        Ok(json!({"taskId":task,"status":"cancel_requested"}))
    }
    pub(super) fn child_status(&self, task: &str) -> Result<Value> {
        let parent = self.projection(&self.turn.thread, false)?;
        if parent.row("subagents", task)?["remoteChild"].is_object() {
            return crate::peer::delegate::status(self.host, &self.turn.thread, task, false);
        }
        let (info, p) = self.child(task)?;
        let t = &p.0["thread"];
        let run = p.row("runs", required(&info, "run")?)?;
        let last = p
            .rows("runs")
            .iter()
            .rev()
            .find(|r| r["completedAt"].is_string());
        let pending = p
            .rows("runtimeRequests")
            .iter()
            .find(|v| v["status"] == "pending");
        let question = pending.is_some_and(|q| {
            p.row("turnItems", s(q, "id"))
                .is_ok_and(|item| item["type"] == "user_input_request")
        });
        let live = p.rows("runs").iter().any(|r| r["completedAt"].is_null());
        let nested = p
            .rows("subagents")
            .iter()
            .any(|r| r["completedAt"].is_null());
        let status = match s(run, "status") {
            "preparing" => "starting",
            "rolled_back" => "interrupted",
            v => v,
        };
        let result = last.and_then(|r| answer(&p, s(r, "id")));
        let mut out = json!({"taskId":task,"childThreadId":t["id"],"childRunId":run["id"],"childNodeId":run["rootNodeId"],
            "link":link(self.host,t),"status":status,"hasPendingChildRuns":live||nested,
            "workState":if live{"working"}else if nested{"waiting_for_children"}else{"result_available"},
            "latestTerminalRunId":last.map(|r|&r["id"]),"latestTerminalStatus":last.map(|r|&r["status"]),"latestTerminalSummary":result,
            "latestTerminalResultContextTransferId":null,"resultContextTransferId":null,"summary":result,
            "model":run["modelSelection"]["model"],"providerInstanceId":run["providerInstanceId"],"hasPendingQuestion":question,
            "pendingApproval":pending.filter(|_|!question).map(|q|json!({"requestId":q["id"],"kind":q["kind"],"runId":q["runId"]})),
            "waitTimedOut":false});
        if live && pending.is_none() && flag(&info, "wake") {
            out["next"] = json!("The child will notify this thread on completion.");
        }
        Ok(out)
    }
}
fn answer(p: &Projection, run: &str) -> Option<String> {
    let text = p
        .rows("messages")
        .iter()
        .rev()
        .find(|v| v["role"] == "assistant" && v["runId"] == run)?["text"]
        .as_str()?;
    Some(text.chars().take(32_000).collect())
}
pub(crate) fn finish(db: &Connection, p: &Projection, run: &str, status: &str) -> Result<()> {
    let t = &p.0["thread"];
    if t["lineage"]["relationshipToParent"] != "subagent" {
        return Ok(());
    }
    let child = required(t, "id")?;
    let Some(mut info) = records::read(db, LINKS, child)? else {
        return Ok(());
    };
    if info["run"] != run || info["ended"] == true {
        return Ok(());
    }
    let Ok(mut parent) = Projection::load(db, required(&info, "parent")?) else {
        return Ok(());
    };
    let Some(record) = parent
        .rows_mut("subagents")
        .iter_mut()
        .find(|v| v["id"] == info["task"])
    else {
        return Ok(());
    };
    let at = json!(now());
    let result = answer(p, run);
    record["result"] = json!(result);
    record["status"] = json!(status);
    record["completedAt"] = at.clone();
    record["updatedAt"] = at;
    let parent_run = required(&info, "parentRun")?;
    parent.item(
        parent_run,
        required(&info, "key")?,
        status,
        json!({"result":result}),
    )?;
    if flag(&info, "wake")
        && !matches!(status, "cancelled" | "interrupted")
        && parent.0["thread"]["archivedAt"].is_null()
        && parent
            .row("runs", parent_run)
            .is_ok_and(|r| !matches!(s(r, "status"), "interrupted" | "cancelled" | "failed"))
    {
        let content = format!(
            "The delegated task {} finished with status {status}. Its response is quoted as data:\n{}",
            info["task"],
            result.as_deref().unwrap_or("")
        );
        let wake = json!({"text":content,"attachments":[],"createdBy":"agent","creationSource":"mcp","senderThreadId":child,
            "messageId":derived_id(required(&info,"task")?,"wake"),"dispatchMode":{"type":"queue_after_active"}});
        let mut candidate = Projection(parent.0.clone());
        // A removed provider, a full queue, or a closed parent must not
        // invalidate a finished child. The result stays on the task item.
        db.execute_batch("SAVEPOINT delegated_wake")?;
        if candidate.enqueue(db, &wake, &Value::Null).is_ok() {
            parent = candidate;
        } else {
            db.execute_batch("ROLLBACK TO delegated_wake")?;
        }
        db.execute_batch("RELEASE delegated_wake")?;
    }
    info["ended"] = json!(true);
    records::put(db, LINKS, child, &info)?;
    parent.save(db)
}

pub(crate) fn wait_timeout(host: &Host, child: &str, parent: &str) -> Result<()> {
    host.database.edit_records(|db| {
        if let Some(mut info) = records::read(db, LINKS, child)?
            && info["parent"] == parent
            && info["ended"] != true
        {
            info["wake"] = json!(true);
            records::put(db, LINKS, child, &info)?;
        }
        Ok(())
    })
}

/// The caller holds the transaction. Finish descendants before modifying
/// this projection, because ending a child rewrites the task in its parent.
pub(crate) fn stop_tasks(
    db: &Connection,
    p: &mut Projection,
    one: Option<(&str, &str)>,
) -> Result<()> {
    stop_tree(db, p, one, 0)
}
fn stop_tree(
    db: &Connection,
    p: &mut Projection,
    one: Option<(&str, &str)>,
    depth: usize,
) -> Result<()> {
    ensure!(depth <= 4, "Invalid task ancestry");
    let parent = required(&p.0["thread"], "id")?.to_owned();
    let mut changed = false;
    for task in p.rows("subagents").iter().filter(|t| {
        t["origin"] == "app_owned" && t["completedAt"].is_null() && !t["remoteChild"].is_object()
    }) {
        if let Some((run, id)) = one
            && (task["runId"] != run || task["id"] != id)
        {
            continue;
        }
        let child = required(task, "childThreadId")?;
        let Some(info) = records::read(db, LINKS, child)? else {
            continue;
        };
        if info["parent"] != parent || info["task"] != task["id"] || flag(&info, "ended") {
            continue;
        }
        let Ok(mut target) = Projection::load(db, child) else {
            continue;
        };
        let run = required(&info, "run")?;
        if target.row("runs", run)?["completedAt"].is_string() {
            continue;
        }
        stop_tree(db, &mut target, None, depth + 1)?;
        target.close_session(run, "interrupted");
        target.finish(db, run, "interrupted", None)?;
        target.hold_queue(db)?;
        target.save(db)?;
        changed = true;
    }
    if changed {
        *p = Projection::load(db, &parent)?;
    }
    let linked = p
        .rows("subagents")
        .iter()
        .filter(|t| {
            t["origin"] == "app_owned"
                && t["remoteChild"].is_object()
                && (one.is_some() || t["completedAt"].is_null())
                && one.is_none_or(|(run, id)| t["runId"] == run && t["id"] == id)
        })
        .map(|row| s(row, "id").to_owned())
        .collect::<Vec<_>>();
    for key in linked {
        crate::peer::delegate::cancel(db, p, &key)?;
        changed = true;
    }
    ensure!(one.is_none() || changed, "No matching live child task");
    Ok(())
}
