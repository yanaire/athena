//! Muse Server Protocol v1. Every command has its own ordered id. The
//! outer JSON-RPC id is only a transport correlation key.
use super::{
    activity::Activity,
    protocol::{Process, Text, excerpt},
    *,
};
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

fn key() -> String {
    uuid::Uuid::now_v7().to_string()
}

struct Muse {
    io: Process,
    seq: u64,
    session: String,
    queued: VecDeque<Value>,
}

impl Muse {
    async fn call(&mut self, method: &str, mut params: Value) -> Result<Value> {
        self.seq += 1;
        if method != "initialize" {
            params["sessionId"] = json!(self.session);
            if params.get("commandId").is_none() {
                params["commandId"] = json!(key());
            }
        }
        let seq = self.seq;
        self.io
            .send(json!({"jsonrpc":"2.0","id":seq,"method":method,"params":params}))
            .await?;
        tokio::time::timeout(Duration::from_secs(40), async {
            loop {
                let frame = self.io.next().await?;
                if frame["id"] == seq {
                    if let Some(e) = frame.get("error") {
                        bail!(
                            "Muse {method}: {}",
                            e["message"].as_str().unwrap_or("request failed")
                        );
                    }
                    let result = &frame["result"];
                    if let Some(receipt) = result.get("commandId") {
                        ensure!(receipt == &params["commandId"], "Mismatched Muse receipt");
                    }
                    return Ok(result.clone());
                }
                // The server can begin streaming before returning the receipt.
                if method == "turn/start"
                    || matches!(method, "approval/decide" | "userInput/answer")
                {
                    ensure!(self.queued.len() < 2048, "Muse event backlog exceeded");
                    self.queued.push_back(frame);
                }
            }
        })
        .await
        .context("Muse request timed out")?
    }

    async fn approval(&mut self, turn: &Turn, p: &Value) -> Result<()> {
        let choices = p["availableChoices"]
            .as_array()
            .context("Missing approval options")?;
        let mut options = Vec::new();
        let mut ids = HashMap::new();
        for choice in choices {
            let decision = match choice["decision"].as_str() {
                Some("approved") if choice["scope"] == "once" => "accept",
                Some("approvedForSession") => "acceptForSession",
                Some("denied") => "decline",
                Some("abort") => "cancel",
                _ => continue,
            };
            if ids.contains_key(decision) {
                continue;
            }
            ids.insert(decision, required(choice, "choiceId")?);
            options.push((decision, choice["label"].as_str().unwrap_or(decision)));
        }
        ensure!(
            ids.contains_key("decline") || ids.contains_key("cancel"),
            "Muse did not provide a denial action"
        );
        let kind = if p["protectedWrite"] == true || p["subject"]["access"] == "write" {
            "file-change"
        } else {
            "command"
        };
        let prompt = format!(
            "{}\n{}\n{}",
            p["toolName"].as_str().unwrap_or("Tool"),
            p["subject"],
            p["rawArgs"].as_str().unwrap_or_default()
        );
        ensure!(prompt.len() <= 256 * 1024, "Permission request too large");
        let decision = turn.approval(kind, prompt, &options).await?;
        let choice = ids
            .get(decision.as_str())
            .or_else(|| ids.get("decline"))
            .context("Missing Muse decision")?;
        self.call("approval/decide",json!({"approvalId":p["approvalId"],"requirementId":p["currentRequirementId"],"choiceId":choice})).await?;
        Ok(())
    }

    async fn ask(&mut self, turn: &Turn, p: &Value) -> Result<()> {
        let mut questions = p["questions"]
            .as_array()
            .context("Missing Muse questions")?
            .clone();
        for q in &mut questions {
            q["allowCustomAnswer"] = json!(true);
            q["multiSelect"] = json!(q["selection"]["mode"] == "multiple");
            if q["header"].as_str().is_none_or(|s| s.trim().is_empty()) {
                q["header"] = json!("Muse");
            }
            if let Some(opts) = q["options"].as_array_mut() {
                for opt in opts {
                    if opt["description"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty())
                    {
                        opt["description"] = opt["label"].clone();
                    }
                }
            }
        }
        let result = turn
            .request(
                "user_input",
                json!({"type":"user_input_request","questions":questions}),
            )
            .await?;
        let mut answers = Vec::new();
        for q in questions {
            let name = required(&q, "id")?;
            let values = &result["answers"][name];
            let values = values.as_str().into_iter().chain(
                values
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
            let (labels, other): (Vec<_>, Vec<_>) = values.partition(|value| {
                q["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|o| o["label"] == *value)
            });
            let mut out = json!({"questionId":name});
            if !labels.is_empty() {
                if q["multiSelect"] == true {
                    out["selectedLabels"] = json!(labels);
                } else {
                    out["selectedLabel"] = json!(labels[0]);
                }
            }
            if !other.is_empty() {
                let free = other.join("\n");
                ensure!(
                    free.chars().count() <= 500,
                    "Muse answers may contain up to 500 characters"
                );
                out[if labels.is_empty() {
                    "freeText"
                } else {
                    "note"
                }] = json!(free);
            }
            ensure!(
                !other.is_empty() || !labels.is_empty(),
                "Muse question cancelled"
            );
            answers.push(out);
        }
        self.call(
            "userInput/answer",
            json!({"userInputId":p["userInputId"],"answers":answers}),
        )
        .await?;
        Ok(())
    }
}

pub async fn run(turn: &Turn) -> Result<()> {
    let mut args = vec!["serve"];
    if turn.interaction == "plan" {
        args.extend(["--disable-shell", "--disable-write"]);
    } else {
        args.push("--trust-workspace");
        if turn.mode == "full-access" {
            args.push("--disable-sandbox");
        }
    }
    let mut muse = Muse {
        io: Process::start(turn, "muse", &args)?,
        seq: 0,
        session: turn.session.clone().unwrap_or_else(key),
        queued: VecDeque::new(),
    };
    let hello = muse
        .call(
            "initialize",
            json!({"clientInfo":{"name":"t3_code","title":"T3 Code","version":"1"},
        "capabilities":{"requestedCapabilities":[]}}),
        )
        .await?;
    ensure!(
        hello["schema"]["version"] == 1,
        "Unsupported Muse protocol version"
    );
    muse.io
        .send(json!({"jsonrpc":"2.0","method":"initialized"}))
        .await?;
    let (policy, mode) = match turn.mode.as_str() {
        "full-access" if turn.interaction != "plan" => (":unrestricted", "allowAll"),
        "auto" if turn.interaction != "plan" => (":auto-review", "promptUnmatched"),
        _ => (":ask-me", "promptUnmatched"),
    };
    let session = if turn.session.is_some() {
        muse.call(
            "session/resume",
            json!({"excludeItems":true,"permissionProfile":policy}),
        )
        .await?
    } else {
        let mut params = json!({"workspaceRoot":turn.cwd,"providerId":"meta","approvalMode":mode,"permissionProfile":policy});
        if turn.model != "default" {
            params["modelId"] = json!(turn.model);
        }
        muse.call("session/start", params).await?
    };
    ensure!(
        session["session"]["sessionId"] == muse.session,
        "Muse session mismatch"
    );
    ensure!(
        session["session"]["activeTurnId"].is_null(),
        "Muse already has a running turn"
    );
    if turn.session.is_some() {
        muse.call("session/setApprovalMode", json!({"mode":mode}))
            .await?;
        if turn.model != "default" && session["session"]["modelId"] != turn.model {
            muse.call(
                "session/setModel",
                json!({"model":{"modelId":turn.model,"providerId":"meta"}}),
            )
            .await?;
        }
    }
    turn.bind(&muse.session).await?;
    let native = key();
    let mut input = json!({"commandId":native,"input":turn.content().await?,"displayText":turn.message["text"],
        "workspaceRoots":[turn.cwd],"ifBusy":"queue"});
    if let Some(effort) = turn.selection["options"]["reasoningEffort"].as_str() {
        input["reasoningEffort"] = json!(effort);
    }
    let started = muse.call("turn/start", input).await?;
    ensure!(started["turnId"] == native, "Muse started a different turn");
    turn.native_turn(native.clone()).await?;
    let mut text = Text::new(turn);
    let mut activity = Activity::default();
    let mut kinds = HashMap::new();
    loop {
        let frame = if let Some(value) = muse.queued.pop_front() {
            value
        } else {
            muse.io.next().await?
        };
        let p = &frame["params"];
        if p["sessionId"].is_string() && p["sessionId"] != muse.session {
            continue;
        }
        if p["turnId"].is_string() && p["turnId"] != native && p["subagentOrigin"].is_null() {
            continue;
        }
        let method = frame["method"].as_str().unwrap_or_default();
        match method {
            "approval/requested" | "approval/updated" => muse.approval(turn, p).await?,
            "userInput/requested" => muse.ask(turn, p).await?,
            "session/todoListChanged" => turn.todos(&p["items"], None).await?,
            "item/started" | "item/updated" | "item/completed" => {
                let item = &p["item"];
                let name = required(item, "itemId")?;
                let kind = required(item, "kind")?;
                let key = format!("{}:{name}", turn.run);
                kinds.insert(name.to_owned(), kind.to_owned());
                let status = match item["status"].as_str() {
                    Some("inProgress") => "running",
                    Some("completed") => "completed",
                    Some("cancelled") => "cancelled",
                    _ => "failed",
                };
                match kind {
                    "agentMessage" if status != "running" => {
                        text.finish(item["text"].as_str()).await?
                    }
                    "reasoning" if status != "running" => {
                        let body = item["summary"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n");
                        activity.end(turn, &key, "reasoning", Some(&body)).await?;
                    }
                    "commandExecution" | "toolCall" | "subagent" | "shellCommand" => {
                        let input = item["commandText"]
                            .as_str()
                            .or(item["args"].as_str())
                            .or(item["objective"].as_str())
                            .unwrap_or(kind);
                        let mut row = json!({"type":"command_execution","title":item["tool"],"input":excerpt(input)});
                        let previous = if status != "running" {
                            activity.take(&key)
                        } else {
                            None
                        };
                        if let Some(output) = item["visibleOutput"]
                            .as_str()
                            .or(item["output"].as_str())
                            .or(previous.as_deref())
                        {
                            row["output"] = json!(excerpt(output));
                        }
                        if item["exitCode"].is_number() {
                            row["exitCode"] = item["exitCode"].clone();
                        }
                        turn.item(&key, status, row).await?;
                    }
                    _ => {}
                }
            }
            "item/delta" => {
                let name = required(p, "itemId")?;
                let delta = p["delta"].as_str().unwrap_or_default();
                let key = format!("{}:{name}", turn.run);
                match kinds.get(name).map(String::as_str) {
                    Some("agentMessage") => text.append(delta).await?,
                    Some("reasoning")
                        if p["field"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("summary.")) =>
                    {
                        activity.delta(turn, &key, "reasoning", delta).await?
                    }
                    Some("toolCall" | "commandExecution" | "shellCommand") => {
                        activity
                            .delta(turn, &key, "command_execution", delta)
                            .await?
                    }
                    _ => {}
                }
            }
            "session/tokenUsage" | "turn/completed" => {
                let u = &p["usage"];
                let n = |name: &str| u[name].as_u64().unwrap_or_default();
                let cached = u["cacheReadTokens"]
                    .as_u64()
                    .unwrap_or_else(|| n("cachedTokens"));
                turn.usage(
                    [
                        n("inputTokens").saturating_sub(cached),
                        cached,
                        n("cacheWriteTokens"),
                        n("outputTokens"),
                        n("reasoningTokens"),
                    ],
                    None,
                )?;
                if method == "turn/completed" && p["turnId"] == native {
                    text.finish(None).await?;
                    ensure!(
                        p["terminal"] == "completed",
                        "Muse: {}",
                        p["error"]["message"]
                            .as_str()
                            .or(p["reason"].as_str())
                            .unwrap_or("Turn interrupted")
                    );
                    break;
                }
            }
            _ => {}
        }
    }
    muse.io.done().await;
    Ok(())
}
