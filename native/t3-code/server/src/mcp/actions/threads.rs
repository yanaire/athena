use super::*;

fn cut(v: &str, offset: usize, limit: usize) -> (String, bool) {
    let mut chars = v.chars().skip(offset);
    let text = chars.by_ref().take(limit).collect();
    (text, chars.next().is_some())
}
fn settled(row: &Value) -> bool {
    row["settledAt"].is_string() || row["settledOverride"] == "settled"
}
fn snoozed(row: &Value) -> bool {
    row["snoozedUntil"]
        .as_str()
        .and_then(|s| crate::schedule::clock::date(s).ok())
        .is_some_and(|t| t > chrono::Utc::now())
}
fn summary(host: &Host, t: &Value) -> Value {
    let mut out = pick(
        t,
        &[
            "projectId",
            "title",
            "createdBy",
            "creationSource",
            "status",
            "latestRunId",
            "activeRunId",
            "providerInstanceId",
            "runtimeMode",
            "interactionMode",
            "branch",
            "worktreePath",
            "settledAt",
            "snoozedUntil",
            "createdAt",
            "updatedAt",
            "pendingBackgroundTasks",
            "delegatedFrom",
        ],
    );
    out = merged(
        out,
        json!({"threadId":t["id"],"link":link(host,t),"model":t["modelSelection"]["model"],"linkedPullRequest":t["linkedPullRequest"],
        "titleRegeneration":t["titleRegeneration"],"parentThreadId":t["lineage"]["parentThreadId"],"relationshipToParent":t["lineage"]["relationshipToParent"],
        "settled":settled(t),"snoozed":snoozed(t),"pinned":t["pinnedAt"].is_string(),"archived":t["archivedAt"].is_string(),
        "itemCount":t["visibleItemCount"].as_u64().or_else(||t["itemCount"].as_u64()).unwrap_or(0)}),
    );
    let links = rows(t, "pullRequests");
    if !links.is_empty() {
        let mut open = links
            .iter()
            .filter(|l| l["snapshot"]["state"] == "open" || l["snapshot"]["state"].is_null())
            .collect::<Vec<_>>();
        out["pullRequestCount"] = json!(links.len());
        out["openPullRequestCount"] = json!(open.len());
        open.sort_by_key(|l| !l["watch"].is_object());
        out["pullRequests"] = Value::Array(open.into_iter().take(5).map(pr_summary).collect());
    }
    out
}
pub(super) fn pr_summary(v: &Value) -> Value {
    merged(
        pick(
            v,
            &["host", "repository", "number", "url", "source", "stack"],
        ),
        json!({"state":v["snapshot"]["state"],
        "title":v["snapshot"]["title"],"watching":v["watch"].is_object(),"watchStartedAt":v["watch"]["startedAt"]}),
    )
}
fn timeline(row: &Value, offset: usize, limit: usize) -> Value {
    let v = &row["item"];
    let text = ["text", "output", "input", "description", "markdown"]
        .iter()
        .find_map(|k| v[k].as_str())
        .or(v["failure"]["message"].as_str());
    let (body, more) = text.map(|txt| cut(txt, offset, limit)).unwrap_or_default();
    let mut result = json!({"position":row["position"],"visibility":row["visibility"],"sourceThreadId":row["sourceThreadId"],
        "itemId":v["id"],"runId":v["runId"],"messageId":v["messageId"],"createdBy":v["createdBy"],"creationSource":v["creationSource"],
        "type":v["type"],"status":v["status"],"title":v["title"],"text":text.map(|_|body),"textTruncated":more,
        "nextTextOffset":more.then_some(offset.saturating_add(limit)),"updatedAt":v["updatedAt"]});
    for key in ["subagentId", "senderThreadId"] {
        if v[key].is_string() {
            result[key] = v[key].clone();
        }
    }
    result
}

impl Call<'_> {
    fn list_threads(&self) -> Result<Value> {
        let input = self.input;
        let shell = self.host.database.shell(false)?;
        let project = if flag(input, "allProjects") {
            None
        } else {
            Some(self.project_id()?)
        };
        let keyword = s(input, "titleContains").to_lowercase();
        let list = rows(&shell, "threads")
            .iter()
            .filter(|t| {
                project.is_none_or(|p| t["projectId"] == p)
                    && (flag(input, "includeSubagents")
                        || t["lineage"]["relationshipToParent"] != "subagent")
                    && (rows(input, "statuses").is_empty()
                        || rows(input, "statuses").contains(&t["status"]))
                    && input["settled"].as_bool().is_none_or(|v| v == settled(t))
                    && input["snoozed"].as_bool().is_none_or(|v| v == snoozed(t))
                    && s(t, "title").to_lowercase().contains(&keyword)
            })
            .map(|t| summary(self.host, t))
            .collect::<Vec<_>>();
        Ok(merged(
            paged("threads", &list, input),
            json!({"projectId":project,"currentThreadId":self.turn.thread,"total":list.len()}),
        ))
    }
    fn read_thread(&self, p: &Projection) -> Result<Value> {
        let input = self.input;
        let mut thread = summary(self.host, &p.summary());
        thread["pendingRequestCount"] = json!(
            p.rows("runtimeRequests")
                .iter()
                .filter(|v| v["status"] == "pending")
                .count()
        );
        thread["runCount"] = json!(p.rows("runs").len());
        let runs = p
            .rows("runs")
            .iter()
            .rev()
            .take(small_u64(input, "runLimit", 5, 50))
            .map(|r| {
                merged(
                    pick(
                        r,
                        &[
                            "ordinal",
                            "status",
                            "providerInstanceId",
                            "requestedAt",
                            "startedAt",
                            "completedAt",
                            "executedModel",
                        ],
                    ),
                    json!({"runId":r["id"],"model":r["modelSelection"]["model"]}),
                )
            })
            .collect::<Vec<_>>();
        let all = p.rows("visibleTurnItems");
        let target = input["itemId"].as_str();
        let before = input["beforePosition"].as_u64();
        let after = input["afterPosition"].as_i64();
        let filtered = all
            .iter()
            .filter(|r| {
                let pos = r["position"].as_u64().unwrap_or(0);
                let item = &r["item"];
                if let Some(want) = target {
                    return item["id"] == want;
                }
                before.is_none_or(|n| pos < n)
                    && after.is_none_or(|n| pos as i64 > n)
                    && (input["view"] == "activity"
                        || matches!(
                            s(item, "type"),
                            "user_message" | "assistant_message" | "proposed_plan" | "error"
                        ))
            })
            .collect::<Vec<_>>();
        if target.is_some() {
            ensure!(!filtered.is_empty(), "Thread item not found");
        }
        let limit = small_u64(input, "limit", 30, 100);
        let offset = input["textOffset"].as_u64().unwrap_or_default() as usize;
        let start = if after.is_some() {
            0
        } else {
            filtered.len().saturating_sub(limit)
        };
        let chars = small_u64(input, "maxCharsPerItem", 4000, 32_000);
        let page = filtered
            .iter()
            .skip(start)
            .take(limit)
            .map(|r| timeline(r, offset, chars))
            .collect::<Vec<_>>();
        let more = filtered.len() > start + page.len();
        let next = page.last().map(|v| &v["position"]);
        let earlier = page
            .first()
            .and_then(|v| v["position"].as_u64())
            .filter(|p| *p > 0);
        let mut result = json!({"thread":thread,"recentRuns":runs,"items":page,"nextPosition":next,"earlierPosition":earlier,"hasMore":more});
        if page.iter().any(|v| flag(v, "textTruncated")) {
            result["note"] = json!("Read itemId again with textOffset set to nextTextOffset.");
        }
        Ok(result)
    }
    fn pending_request(&self, p: &Projection) -> Result<Value> {
        let list = p.rows("turnItems").iter().filter(|v| {
            v["type"] == "user_input_request"
                && p.rows("runtimeRequests")
                    .iter()
                    .any(|r| r["id"] == v["id"] && r["status"] == "pending")
        });
        let input = self.input;
        if input["action"] == "list" {
            return Ok(json!({"requestIds":list.map(|v|&v["id"]).collect::<Vec<_>>()}));
        }
        let item = list
            .into_iter()
            .find(|v| v["id"] == input["requestId"])
            .context("No matching pending question")?;
        if input["action"] == "read" {
            return Ok(json!({"requestId":item["id"],"questions":item["questions"]}));
        }
        self.dispatch(
            self.thread_id(),
            "runtime-request.respond",
            json!({"requestId":item["id"],"answers":input["answers"]}),
        )
    }
    fn queue(&self, p: &Projection) -> Result<Value> {
        let input = self.input;
        let action = required(input, "action")?;
        let mut queued = p
            .rows("runs")
            .iter()
            .filter(|r| r["status"] == "queued" || flag(r, "queueHeld"))
            .collect::<Vec<_>>();
        queued.sort_by_key(|v| v["queuePosition"].as_u64());
        if matches!(action, "list" | "read") {
            let values = queued
                .iter()
                .filter_map(|r| {
                    let m = p.row("messages", r["userMessageId"].as_str()?).ok()?;
                    let (text, truncated) =
                        cut(s(m, "text"), 0, if action == "list" { 200 } else { 16000 });
                    Some(json!({"queuedRunId":r["id"],"text":text,"truncated":truncated}))
                })
                .collect::<Vec<_>>();
            return if action == "list" {
                Ok(paged("items", &values, input))
            } else {
                values
                    .into_iter()
                    .find(|v| v["queuedRunId"] == input["queuedRunId"])
                    .context("No matching queued message")
            };
        }
        let item = required(input, "queuedRunId")?;
        if action == "promote_to_steer" {
            return self.dispatch(
                self.thread_id(),
                "queued-message.promote-to-steer",
                pick(input, &["queuedRunId", "targetRunId"]),
            );
        }
        let kind = match action {
            "cancel" => "queued-run.cancel",
            "edit" => "queued-run.edit",
            "reorder" => "queued-run.reorder",
            _ => bail!("Unknown queue action"),
        };
        self.dispatch(
            self.thread_id(),
            kind,
            merged(pick(input, &["beforeRunId", "text"]), json!({"runId":item})),
        )
    }
    fn organize(&self) -> Result<Value> {
        let input = self.input;
        let name = required(input, "action")?;
        let thread = self.thread_id();
        if thread == self.turn.thread && matches!(name, "settle" | "unsettle") {
            if name == "settle" {
                self.host
                    .database
                    .put("settle-after", &self.turn.run, &json!(true))?;
                return Ok(json!({"settlesWhenTurnEnds":true}));
            }
            self.host.database.delete("settle-after", &self.turn.run)?;
        }
        if name == "snooze" {
            let until = crate::schedule::clock::date(required(input, "snoozedUntil")?)?;
            ensure!(until > chrono::Utc::now(), "Choose a future time");
        }
        let action = if name == "mark_unread" {
            "mark-unread"
        } else {
            name
        };
        self.dispatch(
            thread,
            &format!("thread.{action}"),
            pick(input, &["snoozedUntil"]),
        )
    }
    fn transfer(&self, p: &Projection) -> Result<Value> {
        let action = required(self.input, "action")?;
        let from = self.thread_id();
        if action == "status" {
            return Ok(json!({"threadId":from,"transfers":p.rows("contextTransfers")}));
        }
        let fork = action == "fork";
        let target = if fork {
            id()
        } else {
            let to = self.input["targetThreadId"]
                .as_str()
                .or(p.0["thread"]["lineage"]["parentThreadId"].as_str())
                .context("Choose a merge target")?;
            self.projection(to, true)?;
            to.to_owned()
        };
        let args = merged(
            pick(self.input, &["title", "sourcePoint"]),
            json!({"sourceThreadId":from,"targetThreadId":target,"createdBy":"agent","creationSource":"mcp"}),
        );
        self.dispatch(
            from,
            if fork {
                "thread.fork"
            } else {
                "thread.merge_back"
            },
            args,
        )?;
        let result = self.projection(&target, false)?;
        let dest = &result.0["thread"];
        Ok(
            json!({"targetThreadId":target,"threadId":target,"title":dest["title"],"link":link(self.host,dest),
            "transfer":result.rows("contextTransfers").last()}),
        )
    }
    pub(super) fn send(&self, p: &Projection, attachments: &[Value]) -> Result<Value> {
        let input = self.input;
        let target = self.thread_id();
        let key = derived_id(&self.key, "message");
        let pending = p.rows("runs").iter().find(|r| r["completedAt"].is_null());
        let (kind, delivery) = match (s(input, "mode"), pending.is_some()) {
            ("steer", true) => ("steer_active", "steered"),
            ("restart", true) => ("restart_active", "restarted"),
            (_, true) => ("queue_after_active", "queued"),
            ("steer", false) => bail!("No active turn to steer"),
            (_, false) => ("start_immediately", "started"),
        };
        let target_run = pending.map(|r| &r["id"]);
        let mut body = json!({"createdBy":"agent","creationSource":"mcp","senderThreadId":self.turn.thread,"messageId":key,
            "text":s(input,"message"),"attachments":attachments,"freshContext":flag(input,"freshContext"),
            "dispatchMode":{"type":kind,"targetRunId":target_run}});
        if self.turn.external.is_some() {
            body.as_object_mut().unwrap().remove("senderThreadId");
            if let Some(sender) = self.turn.intent.get("sender") {
                body["linkedSender"] = sender.clone();
            }
        }
        if let Some(schema) = input.get("outputSchema") {
            body["outputSchema"] = schema.clone();
        }
        if p.rows("messages").iter().all(|m| m["id"] != key) {
            self.dispatch(target, "message.dispatch", body)?;
        }
        let result = self.projection(target, false)?;
        let message = result.row("messages", &key)?;
        ensure!(
            message["text"] == s(input, "message") && message["attachments"] == json!(attachments),
            "Request ID reused for a different message"
        );
        let run = result.row("runs", required(message, "runId")?)?;
        Ok(
            json!({"threadId":target,"link":link(self.host,&result.0["thread"]),"messageId":key,"runId":run["id"],"status":run["status"],"delivery":delivery}),
        )
    }
    pub(super) fn threads(&self) -> Result<Value> {
        let input = self.input;
        match self.name {
            "t3_thread_list" => return self.list_threads(),
            "t3_thread_search" => return self.host.database.search_threads(input),
            _ => {}
        }
        let target = self.thread_id();
        let write = match self.name {
            "t3_thread_read" => false,
            "t3_thread_configure" => input["modelSelection"].is_object(),
            "t3_queue" | "t3_pending_request" => !matches!(s(input, "action"), "list" | "read"),
            "t3_thread_transfer" => input["action"] != "status",
            _ => true,
        };
        let p = self.projection(target, write)?;
        let row = &p.0["thread"];
        match self.name {
            "t3_thread_read" => self.read_thread(&p),
            "t3_thread_organize" => self.organize(),
            "t3_thread_update" => {
                let args = if input["action"] == "regenerate_title" {
                    json!({"regenerateTitle":true})
                } else {
                    json!({"title":required(input,"title")?})
                };
                self.dispatch(target, "thread.metadata.update", args)?;
                let t = &self.projection(target, false)?.0["thread"];
                Ok(json!({"threadId":target,"title":t["title"],"link":link(self.host,t)}))
            }
            "t3_thread_configure" => {
                if write {
                    self.dispatch(
                        target,
                        "thread.model-selection.set",
                        pick(input, &["modelSelection"]),
                    )?;
                }
                let t = &self.projection(target, false)?.0["thread"];
                Ok(
                    json!({"threadId":target,"modelSelection":t["modelSelection"],"runtimeMode":t["runtimeMode"],"interactionMode":t["interactionMode"]}),
                )
            }
            "t3_thread_send" => self.send(&p, &[]),
            "t3_thread_transfer" => self.transfer(&p),
            "t3_thread_interrupt" => {
                let stop = flag(input, "stop");
                let run = if let Some(want) = input["runId"].as_str().filter(|_| !stop) {
                    Some(p.row("runs", want)?)
                } else {
                    p.rows("runs").iter().find(|r| r["completedAt"].is_null())
                };
                let active = run.map(|r| &r["id"]);
                let status = match run {
                    None if !stop => "no_active_run",
                    Some(r) if r["completedAt"].is_string() => s(r, "status"),
                    _ => {
                        self.dispatch(
                            target,
                            if stop { "thread.stop" } else { "run.interrupt" },
                            json!({"runId":active,"holdQueue":stop}),
                        )?;
                        "interrupt_requested"
                    }
                };
                Ok(json!({"threadId":row["id"],"runId":active,"status":status}))
            }
            "t3_pending_request" => self.pending_request(&p),
            "t3_queue" => self.queue(&p),
            _ => bail!("Unknown thread tool"),
        }
    }
}

pub(super) async fn wait(turn: &Turn, input: &Value) -> Result<Value> {
    let target = required(input, "threadId")?;
    ensure!(target != turn.thread, "Cannot wait for the calling thread");
    let until = tokio::time::Instant::now()
        + Duration::from_millis(small_u64(input, "timeoutMs", 30_000, 45_000) as u64);
    let mut watcher = turn.host.database.changes.subscribe();
    let mut selected = input["runId"].as_str().map(str::to_string);
    loop {
        watcher.borrow_and_update();
        let call = Call::new(turn, "t3_thread_wait", input)?;
        let p = call.projection(target, false)?;
        let runs = p.rows("runs");
        if selected.is_none() {
            selected = runs.last().and_then(|v| v["id"].as_str()).map(String::from);
        }
        let Some(ref run) = selected else {
            return Ok(json!({"threadId":target,"runId":null,"status":"idle","timedOut":false}));
        };
        let row = p.row("runs", run)?;
        let output = row.get("output");
        if flag(input, "untilOutput") {
            ensure!(
                row["outputSchema"].is_object(),
                "No output requested for this turn"
            );
        }
        let blocked = p
            .rows("runtimeRequests")
            .iter()
            .any(|r| r["status"] == "pending")
            || p.rows("turnItems").iter().any(|v| {
                v["secretStatus"] == "pending"
                    || v["linkStatus"] == "pending"
                    || v["handoffStatus"] == "pending"
            });
        let settled = flag(input, "untilDelegatedWorkSettled");
        let tasks = p
            .rows("subagents")
            .iter()
            .any(|v| v["completedAt"].is_null());
        let pending = row["completedAt"].is_null()
            || settled && (tasks || runs.iter().any(|v| v["completedAt"].is_null()));
        let done = !pending || flag(input, "untilOutput") && output.is_some();
        let expired = tokio::time::Instant::now() >= until;
        if done || blocked || expired {
            let mut value = json!({"threadId":target,"runId":run,"status":row["status"],"timedOut":!done&&expired});
            if let Some(output) = output {
                value["output"] = output["value"].clone();
            }
            if done
                && settled
                && let Some(last) = runs.last()
            {
                value["resultRun"] = json!({"runId":last["id"],"status":last["status"]});
            }
            if blocked {
                value["needsInput"] = json!(true);
            }
            return Ok(value);
        }
        if let Ok(result) = tokio::time::timeout_at(until, watcher.changed()).await {
            result?;
        }
    }
}
