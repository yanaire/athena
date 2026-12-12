//! Claude Code's stream-json protocol. Tool input goes back to the CLI only
//! after the corresponding live permission request has been answered.
use super::{
    protocol::{Process, Text, excerpt},
    *,
};

fn sensitive(name: &str) -> bool {
    name.starts_with("mcp__")
        && [
            "request_secret",
            "t3_mcp_server_update",
            "t3_workflow",
            "schedule_task",
        ]
        .iter()
        .any(|s| name.ends_with(s))
}
async fn control(turn: &Turn, process: &mut Process, frame: &Value) -> Result<()> {
    let request = &frame["request"];
    let key = required(frame, "request_id")?;
    if request["subtype"] != "can_use_tool" {
        return process
            .send(json!({"type":"control_response","response":{
            "subtype":"error","request_id":key,"error":"Unsupported control request"}}))
            .await;
    }
    let tool = required(request, "tool_name")?;
    let kind = match tool {
        "Read" | "Grep" | "Glob" => "file-read",
        "Edit" | "Write" | "MultiEdit" => "file-change",
        _ => "command",
    };
    let prompt = if sensitive(tool) {
        format!("{tool} (sensitive parameters hidden)")
    } else {
        format!(
            "{tool}\n{}\n{}",
            request["decision_reason"].as_str().unwrap_or_default(),
            request["input"]
        )
    };
    ensure!(
        prompt.len() <= 256 * 1024,
        "Permission request is too large to review"
    );
    let decision = turn
        .approval(
            kind,
            prompt,
            &[("accept", "Allow once"), ("decline", "Decline")],
        )
        .await?;
    let permission = if decision == "accept" {
        json!({"behavior":"allow","updatedInput":request["input"]})
    } else {
        json!({"behavior":"deny","message":"Declined by the user","interrupt":decision=="cancel"})
    };
    process
        .send(json!({"type":"control_response","response":{
        "subtype":"success","request_id":key,"response":permission}}))
        .await
}

async fn tool(turn: &Turn, block: &Value) -> Result<()> {
    if block["type"] == "tool_use" {
        let tool = required(block, "name")?;
        let key = format!("{}:{}", turn.run, required(block, "id")?);
        let command = if sensitive(tool) {
            tool.to_owned()
        } else {
            block["input"]["command"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("{} {}", tool, block["input"]))
        };
        turn.item(
            &key,
            "running",
            json!({"type":"command_execution","title":tool,"input":excerpt(&command)}),
        )
        .await?;
    } else if block["type"] == "tool_result" {
        let key = format!("{}:{}", turn.run, required(block, "tool_use_id")?);
        let failed = block["is_error"] == true;
        let s = block["content"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| block["content"].to_string());
        let mut data = json!({"output":excerpt(&s),"exitCode":i32::from(failed)});
        turn.update(move |p, _| {
            if let Ok(row) = p.row("turnItems", &key) {
                let run = required(row, "runId")?.to_string();
                if sensitive(row["title"].as_str().unwrap_or("")) {
                    data["output"] = json!("");
                }
                p.item(
                    &run,
                    &key,
                    if failed { "failed" } else { "completed" },
                    data,
                )?;
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

pub async fn run(turn: &Turn, listener: Arc<crate::mcp::http::Listener>) -> Result<()> {
    if turn.interaction != "plan"
        && let Some(rule) = crate::setup::limits::claude_modes(&turn.profile, &turn.cwd)
            .iter()
            .find(|v| v["mode"] == turn.mode)
    {
        bail!(
            "Claude mode {} is disabled by {}",
            turn.mode,
            rule["reason"]
        );
    }
    let mode = match (turn.interaction.as_str(), turn.mode.as_str()) {
        ("plan", _) => "plan",
        (_, "approval-required") => "default",
        (_, "auto-accept-edits") => "acceptEdits",
        (_, "auto") => "auto",
        (_, "full-access") => "bypassPermissions",
        _ => bail!("Invalid Claude runtime mode"),
    };
    let mut args = vec![
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        mode,
        "--model",
        &turn.model,
    ];
    if let Some(level) = turn.selection["options"]["reasoningEffort"].as_str() {
        args.extend(["--effort", level]);
    }
    if let Some(session) = &turn.session {
        args.extend(["--resume", session]);
    }
    let config = turn.tools.claude()?;
    if let Some(file) = &config {
        args.extend([
            "--mcp-config",
            file.path()
                .to_str()
                .context("Invalid MCP configuration path")?,
        ]);
    }
    let mut prefs = json!({"skillOverrides":{}});
    for name in &turn.tools.disabled {
        prefs["skillOverrides"][name] = json!("off");
    }
    let settings = prefs.to_string();
    if !turn.tools.disabled.is_empty() {
        args.extend(["--settings", &settings]);
    }
    let mut process = Process::start(turn, "claude", &args)?;
    let suggestions = turn.suggestions_enabled();
    if suggestions {
        process.send(json!({"type":"control_request","request_id":id(),"request":{"subtype":"initialize","promptSuggestions":true}})).await?;
    }
    let content = turn.content().await?;
    process
        .send(
            json!({"type":"user","message":{"role":"user","content":content},
        "session_id":turn.session.as_deref().unwrap_or_default(),"parent_tool_use_id":null}),
        )
        .await?;
    let mut text = Text::new(turn);
    let mut apps = apps::Apps::new(turn);
    let mut bound = false;
    let mut delivered = false;
    let mut got_result = false;
    let mut changes = turn.host.database.changes.subscribe();
    let mut stopping = std::collections::HashMap::<String, Value>::new();
    loop {
        if got_result && !turn.claude_waiting()? {
            break;
        }
        let frame = tokio::select! {
            event=changes.changed()=>{
                event?;
                for cmd in turn.stop_signals()?{
                    let request=id();
                    process.send(json!({"type":"control_request","request_id":request,"request":{
                        "subtype":"stop_task","task_id":cmd["task"]}})).await?;
                    stopping.insert(request,cmd);
                }
                continue;
            },
            cmd=apps.command()=>{apps.send(&mut process,cmd).await?;continue;}
            value=process.next()=>value?,
        };
        if !bound && let Some(session) = frame["session_id"].as_str().filter(|v| !v.is_empty()) {
            ensure!(
                turn.session.as_deref().is_none_or(|key| key == session),
                "Claude resumed a different conversation"
            );
            turn.bind(session).await?;
            apps.bind(session)?;
            bound = true;
        }
        if apps.response(&mut process, &frame).await? {
            continue;
        }
        if frame["parent_tool_use_id"].is_string()
            && matches!(
                frame["type"].as_str(),
                Some("assistant" | "user" | "stream_event")
            )
        {
            continue;
        }
        match frame["type"].as_str() {
            Some("system") => turn.claude_task(&frame).await?,
            Some("control_response") => {
                let response = &frame["response"];
                if let Some(cmd) = response["request_id"]
                    .as_str()
                    .and_then(|id| stopping.remove(id))
                    && response["subtype"] == "error"
                {
                    turn.claude_task(&json!({"subtype":"task_progress","task_id":cmd["task"],"summary":"Provider declined the stop request."})).await?;
                }
            }
            Some("control_request") => control(turn, &mut process, &frame).await?,
            Some("stream_event") => {
                let event = &frame["event"];
                if event["type"] == "content_block_delta"
                    && event["delta"]["type"] == "text_delta"
                    && let Some(delta) = event["delta"]["text"].as_str()
                {
                    text.append(delta).await?;
                }
            }
            Some("assistant" | "user") => {
                if let Some(blocks) = frame["message"]["content"].as_array() {
                    let mut answer = Vec::new();
                    for block in blocks {
                        if frame["type"] == "assistant" && block["type"] == "text" {
                            if let Some(s) = block["text"].as_str() {
                                answer.push(s);
                            }
                        } else if block["type"] == "thinking"
                            && let Some(summary) = block["thinking"].as_str()
                        {
                            turn.progress(&id(), "reasoning", &excerpt(summary), false)
                                .await?;
                        } else if block["type"] == "tool_use" && block["name"] == "TodoWrite" {
                            turn.todos(&block["input"]["todos"], None).await?;
                        } else {
                            tool(turn, block).await?;
                            apps.observe_claude(&mut process, block).await?;
                        }
                    }
                    if !answer.is_empty() {
                        text.finish(Some(&answer.join("\n"))).await?;
                        delivered = true;
                    }
                }
            }
            Some("result") => {
                turn.claude_usage(&frame)?;
                if frame["is_error"] == true || frame["subtype"] != "success" {
                    bail!(
                        "Claude: {}",
                        frame["result"]
                            .as_str()
                            .or_else(|| frame["errors"][0].as_str())
                            .unwrap_or("Turn failed")
                            .chars()
                            .take(1000)
                            .collect::<String>()
                    );
                }
                ensure!(bound, "Claude did not return a session ID");
                text.finish(if delivered {
                    None
                } else {
                    frame["result"].as_str()
                })
                .await?;
                if suggestions {
                    apps.expect_claude_suggestion();
                }
                got_result = true;
            }
            _ => {}
        }
    }
    apps.finish(process, listener).await;
    Ok(())
}
