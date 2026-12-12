//! One Codex app-server process per active turn. Native thread IDs are bound to
//! the local thread on creation and resumed through the official stdio protocol.
use super::{
    activity::Activity,
    protocol::{Process, Text, excerpt},
    *,
};
use std::time::Duration;

fn policy(mode: &str) -> Result<(&'static str, Value, &'static str, &'static str)> {
    Ok(match mode {
        "approval-required" => ("read-only", json!("untrusted"), "readOnly", "user"),
        "auto-accept-edits" => (
            "workspace-write",
            json!("on-request"),
            "workspaceWrite",
            "user",
        ),
        "auto" => (
            "workspace-write",
            json!("on-request"),
            "workspaceWrite",
            "auto_review",
        ),
        "full-access" => (
            "danger-full-access",
            json!({"granular":{"mcp_elicitations":true,
            "request_permissions":false,"rules":false,"sandbox_approval":false,"skill_approval":false}}),
            "dangerFullAccess",
            "user",
        ),
        _ => bail!("Unsupported Codex runtime mode"),
    })
}

async fn send(process: &mut Process, key: u64, method: &str, params: Value) -> Result<()> {
    process
        .send(json!({"id":key,"method":method,"params":params}))
        .await
}

fn response(frame: &Value) -> Result<&Value> {
    if let Some(error) = frame.get("error") {
        bail!(
            "Codex: {}",
            error["message"]
                .as_str()
                .unwrap_or("Request failed")
                .chars()
                .take(1000)
                .collect::<String>()
        );
    }
    frame.get("result").context("Invalid response from Codex")
}

async fn call(process: &mut Process, key: u64, method: &str, params: Value) -> Result<Value> {
    send(process, key, method, params).await?;
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            let frame = process.next().await?;
            if frame["method"].is_string() && !frame["id"].is_null() {
                unsupported(process, &frame).await?;
            } else if frame["id"] == key {
                return Ok(response(&frame)?.clone());
            }
        }
    })
    .await
    .context("Codex startup timed out")?
}

async fn unsupported(process: &mut Process, frame: &Value) -> Result<()> {
    process.send(json!({"id":frame["id"],"error":{"code":-32601,"message":"This client does not support this request"}})).await
}

async fn answer(turn: &Turn, process: &mut Process, frame: &Value) -> Result<()> {
    let params = &frame["params"];
    let method = required(frame, "method")?;
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            let change = method.starts_with("item/fileChange");
            let kind = if change { "file-change" } else { "command" };
            let mut prompt = String::new();
            for field in ["command", "cwd", "grantRoot", "reason"] {
                if let Some(value) = params[field].as_str() {
                    prompt.push_str(value);
                    prompt.push('\n');
                }
            }
            if prompt.is_empty() {
                prompt.push_str(if change {
                    "Allow file changes?"
                } else {
                    "Allow the requested command?"
                });
            }
            let possible = [
                ("accept", "Allow once"),
                ("acceptForSession", "Allow for this session"),
                ("decline", "Decline"),
                ("cancel", "Cancel"),
            ];
            let choices = possible
                .into_iter()
                .filter(|(key, _)| {
                    params["availableDecisions"]
                        .as_array()
                        .is_none_or(|items| items.iter().any(|v| v == key))
                })
                .collect::<Vec<_>>();
            ensure!(
                choices
                    .iter()
                    .any(|(k, _)| matches!(*k, "decline" | "cancel")),
                "Codex did not provide a decline option"
            );
            let decision = turn.approval(kind, prompt, &choices).await?;
            json!({"decision":decision})
        }
        "item/permissions/requestApproval" => {
            let prompt = format!(
                "{}\n{}",
                params["reason"]
                    .as_str()
                    .unwrap_or("Allow the requested permissions for this turn?"),
                params["permissions"]
            );
            let decision = turn
                .approval(
                    "permission",
                    prompt,
                    &[("accept", "Allow for this turn"), ("decline", "Decline")],
                )
                .await?;
            let permissions = if decision == "accept" {
                params["permissions"].clone()
            } else {
                json!({})
            };
            json!({"permissions":permissions,"scope":"turn"})
        }
        "item/tool/requestUserInput" => {
            let mut questions = params["questions"]
                .as_array()
                .context("Expected questions")?
                .clone();
            for question in &mut questions {
                question["allowCustomAnswer"] =
                    json!(question["isOther"].as_bool().unwrap_or(true));
                if !question["options"].is_array() {
                    question["options"] = json!([]);
                }
            }
            let record = turn
                .request(
                    "user_input",
                    json!({"type":"user_input_request","questions":questions}),
                )
                .await?;
            let mut mapped = json!({});
            for question in questions {
                let key = required(&question, "id")?;
                let value = &record["answers"][key];
                let answers = if value.is_string() {
                    json!([value])
                } else if value.is_array() {
                    value.clone()
                } else {
                    json!([])
                };
                mapped[key] = json!({"answers":answers});
            }
            json!({"answers":mapped})
        }
        _ => return unsupported(process, frame).await,
    };
    process
        .send(json!({"id":frame["id"],"result":result}))
        .await
}

async fn item(turn: &Turn, data: &Value, finished: bool, activity: &mut Activity) -> Result<()> {
    let key = format!("{}:{}", turn.run, required(data, "id")?);
    let status = match data["status"].as_str() {
        Some("failed" | "declined") => "failed",
        Some("cancelled") => "cancelled",
        _ if finished => "completed",
        _ => "running",
    };
    match data["type"].as_str() {
        Some("collabAgentToolCall") => turn.codex_agents(data).await?,
        Some("plan") if finished => {
            activity
                .end(turn, &key, "proposed_plan", data["text"].as_str())
                .await?
        }
        Some("reasoning") if finished => {
            let summary = data["summary"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            activity
                .end(turn, &key, "reasoning", Some(&summary))
                .await?;
        }
        Some("webSearch") => {
            let queries = data["action"]
                .get("queries")
                .filter(|v| v.is_array())
                .cloned()
                .unwrap_or_else(|| json!([data["query"].as_str().unwrap_or_default()]));
            turn.item(
                &key,
                status,
                json!({"type":"web_search","patterns":queries,"title":data["query"]}),
            )
            .await?;
        }
        Some("commandExecution") => {
            let mut row = json!({"type":"command_execution","input":data["command"].as_str().unwrap_or_default()});
            let streamed = if finished { activity.take(&key) } else { None };
            if let Some(output) = data["aggregatedOutput"].as_str().or(streamed.as_deref()) {
                row["output"] = json!(excerpt(output));
            }
            if data["exitCode"].is_number() {
                row["exitCode"] = data["exitCode"].clone();
            }
            turn.item(&key, status, row).await?;
        }
        Some("fileChange") => {
            if let Some(changes) = data["changes"].as_array() {
                for (n, change) in changes.iter().enumerate() {
                    if let Some(path) = change["path"].as_str() {
                        turn.item(
                            &format!("{key}:{n}"),
                            status,
                            json!({"type":"file_change","fileName":path,
                            "diffStr":excerpt(change["diff"].as_str().unwrap_or_default())}),
                        )
                        .await?;
                    }
                }
            }
        }
        Some("mcpToolCall" | "dynamicToolCall") => {
            let name = data["tool"].as_str().unwrap_or("Tool");
            turn.item(
                &key,
                status,
                json!({"type":"command_execution","input":name,"title":name}),
            )
            .await?;
        }
        _ => {}
    }
    Ok(())
}

pub async fn run(turn: &Turn, listener: Arc<crate::mcp::http::Listener>) -> Result<()> {
    let config_args =
        crate::setup::chatgpt::broker::args(&turn.host, &turn.provider, &turn.profile)?;
    let mut launch = vec!["app-server", "--listen", "stdio://"];
    launch.extend(config_args.iter().map(String::as_str));
    let mut process = Process::start(turn, "codex", &launch)?;
    let (sandbox, approval, policy_kind, reviewer) = policy(&turn.mode)?;
    call(
        &mut process,
        1,
        "initialize",
        json!({"clientInfo":{"name":"t3code","title":"T3 Code","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}}),
    )
    .await?;
    process.send(json!({"method":"initialized"})).await?;
    let mut thread = json!({"cwd":turn.cwd,"model":turn.model,"approvalPolicy":approval,
        "approvalsReviewer":reviewer,"sandbox":sandbox});
    let config = turn.tools.codex();
    if config.as_object().is_some_and(|m| !m.is_empty()) {
        thread["config"] = config;
    }
    let method = if let Some(native) = &turn.session {
        thread["threadId"] = json!(native);
        "thread/resume"
    } else {
        "thread/start"
    };
    let result = call(&mut process, 2, method, thread).await?;
    let native = required(&result["thread"], "id")?;
    ensure!(
        turn.session.as_deref().is_none_or(|saved| saved == native),
        "Codex resumed a different conversation"
    );
    turn.bind(native).await?;
    let mut apps = apps::Apps::new(turn);
    apps.bind(native)?;
    let input = turn.content().await?;
    let mut params = json!({"threadId":native,"cwd":turn.cwd,"model":turn.model,
        "input":input,
        "approvalPolicy":approval,"approvalsReviewer":reviewer,"sandboxPolicy":{"type":policy_kind}});
    if let Some(level) = turn.selection["options"]["reasoningEffort"].as_str() {
        params["effort"] = json!(level);
    }
    if turn.interaction == "plan" {
        params["collaborationMode"] = json!({"mode":"plan","settings":{"model":turn.model,"reasoning_effort":params["effort"],"developer_instructions":null}});
    }
    if turn.intent["outputSchema"].is_object() {
        params["outputSchema"] = turn.intent["outputSchema"].clone();
    }
    if let Some(tier) = turn.selection["options"]["serviceTier"].as_str() {
        params["serviceTier"] = json!(tier);
    }
    send(&mut process, 3, "turn/start", params).await?;
    let mut text = Text::new(turn);
    let mut turn_id = None;
    let mut last_error = None;
    let mut activity = Activity::default();
    let mut steering = Steering::new(turn);
    loop {
        let frame = steering
            .next(turn, &mut process, native, turn_id.as_deref(), &mut apps)
            .await?;
        if apps.response(&mut process, &frame).await? {
            continue;
        }
        let params = &frame["params"];
        let method = frame["method"].as_str();
        if method.is_some() && !frame["id"].is_null() {
            answer(turn, &mut process, &frame).await?;
            continue;
        }
        if frame["id"] == 3 {
            let response = response(&frame)?;
            if turn_id.is_none()
                && let Some(key) = response["turn"]["id"].as_str()
            {
                turn.native_turn(key.to_owned()).await?;
                turn_id = Some(key.to_owned());
            }
            continue;
        }
        if params["threadId"].as_str().is_some_and(|t| t != native) {
            continue;
        }
        match method {
            Some("turn/started") => {
                let key = required(&params["turn"], "id")?;
                if turn_id.is_none() {
                    turn.native_turn(key.to_owned()).await?;
                    turn_id = Some(key.to_string());
                }
            }
            Some("account/rateLimits/updated") => {
                crate::setup::limits::codex_notification(turn, params)?
            }
            Some("thread/tokenUsage/updated") => {
                turn.codex_usage(&params["tokenUsage"])?;
            }
            Some("turn/plan/updated") => {
                turn.todos(&params["plan"], params["explanation"].as_str())
                    .await?
            }
            Some(
                "item/plan/delta"
                | "item/reasoning/summaryTextDelta"
                | "item/commandExecution/outputDelta",
            ) => {
                let key = format!("{}:{}", turn.run, required(params, "itemId")?);
                let kind = match method {
                    Some("item/plan/delta") => "proposed_plan",
                    Some("item/reasoning/summaryTextDelta") => "reasoning",
                    _ => "command_execution",
                };
                if let Some(delta) = params["delta"].as_str() {
                    activity.delta(turn, &key, kind, delta).await?;
                }
            }
            Some("item/agentMessage/delta") => {
                if let Some(chunk) = params["delta"].as_str() {
                    text.append(chunk).await?;
                }
            }
            Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                text.finish(params["item"]["text"].as_str()).await?
            }
            Some("item/started" | "item/completed") => {
                item(
                    turn,
                    &params["item"],
                    method == Some("item/completed"),
                    &mut activity,
                )
                .await?;
                if method == Some("item/completed") {
                    apps.observe_codex(&mut process, &params["item"]).await?;
                }
            }
            Some("error") if params["willRetry"] != true => {
                last_error = params["error"]["message"].as_str().map(String::from);
            }
            Some("turn/completed") => {
                let record = &params["turn"];
                if turn_id.as_deref().is_some_and(|key| record["id"] != key) {
                    continue;
                }
                text.finish(None).await?;
                if record["status"] != "completed" {
                    bail!(
                        "Codex: {}",
                        record["error"]["message"]
                            .as_str()
                            .or(last_error.as_deref())
                            .unwrap_or("Turn did not complete")
                    );
                }
                if let Some(identity) = record["id"].as_str().or(turn_id.as_deref()) {
                    apps.sample(&mut process, identity).await;
                }
                break;
            }
            _ => {}
        }
    }
    apps.finish(process, listener).await;
    Ok(())
}

struct Steering {
    revision: tokio::sync::watch::Receiver<i64>,
    inflight: Option<(u64, String)>,
    serial: u64,
    scan: bool,
}

impl Steering {
    fn new(turn: &Turn) -> Self {
        Self {
            revision: turn.host.database.changes.subscribe(),
            inflight: None,
            serial: 10,
            scan: true,
        }
    }

    fn pending(turn: &Turn) -> Result<Option<(String, Value)>> {
        turn.host.database.read(|db| {
            let run: Option<String> = db
                .query_row(
                    "SELECT run FROM outbox WHERE thread=? AND started=-1 AND
                json_extract(body,'$.steerTo')=? ORDER BY rowid LIMIT 1",
                    (&turn.thread, &turn.run),
                    |r| r.get(0),
                )
                .optional()?;
            let Some(run) = run else {
                return Ok(None);
            };
            let p = Projection::load(db, &turn.thread)?;
            let key = required(p.row("runs", &run)?, "userMessageId")?;
            Ok(Some((run, p.row("messages", key)?.clone())))
        })
    }

    async fn next(
        &mut self,
        turn: &Turn,
        process: &mut Process,
        thread: &str,
        active: Option<&str>,
        apps: &mut apps::Apps,
    ) -> Result<Value> {
        loop {
            if let Some(expected) = active
                && self.inflight.is_none()
                && self.scan
            {
                self.revision.borrow_and_update();
                self.scan = false;
                if let Some((run, message)) = Self::pending(turn)? {
                    let mut next = turn.clone();
                    next.message = message;
                    // A steer always belongs to the already bound conversation.
                    next.session = Some(thread.into());
                    next.intent["transferredContext"] = Value::Null;
                    let input = next.content().await?;
                    self.serial += 1;
                    self.inflight = Some((self.serial, run));
                    send(
                        process,
                        self.serial,
                        "turn/steer",
                        json!({"threadId":thread,"expectedTurnId":expected,
                        "input":input,"clientUserMessageId":next.message["id"]}),
                    )
                    .await?;
                }
            }
            let frame = tokio::select! {
                frame=process.next()=>frame?,
                cmd=apps.command()=>{apps.send(process,cmd).await?;continue;}
                change=self.revision.changed(),if active.is_some()&&self.inflight.is_none()=>{change?;self.scan=true;continue;}
            };
            if self
                .inflight
                .as_ref()
                .is_some_and(|(seq, _)| frame["id"] == *seq && frame["method"].is_null())
            {
                let (_, run) = self.inflight.take().unwrap();
                let active_id = turn.run.clone();
                let accepted = response(&frame)
                    .is_ok_and(|r| r["turnId"].as_str().is_none_or(|id| Some(id) == active));
                turn.update(move |p, db| {
                    if accepted {
                        p.accept_steer(db, &active_id, &run)
                    } else {
                        p.release_steers(db, &active_id)
                    }
                })
                .await?;
                self.scan = true;
                continue;
            }
            return Ok(frame);
        }
    }
}
