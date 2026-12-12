//! Pi's native newline-delimited RPC. Constrained turns cannot start tools or
//! load extensions. The unrestricted CLI always requires explicit Full access.
use super::{
    protocol::{Process, Text, excerpt},
    *,
};
use std::time::Duration;

struct Pi {
    io: Process,
    seq: u64,
}
impl Pi {
    async fn invoke(&mut self, mut body: Value) -> Result<Value> {
        self.seq += 1;
        let id = format!("t3-{}", self.seq);
        body["id"] = json!(id);
        self.io.send(body).await?;
        tokio::time::timeout(Duration::from_secs(30),async{
            loop {
                let event=self.io.next().await?;
                if event["type"]=="response"&&event["id"]==id{
                    ensure!(event["success"]==true,"Pi: {}",event["error"].as_str().unwrap_or("request failed"));
                    return Ok(event["data"].clone());
                }
                if event["type"]=="extension_ui_request"{
                    self.io.send(json!({"type":"extension_ui_response","id":event["id"],"cancelled":true})).await?;
                }
                ensure!(event["type"]!="agent_start","Pi started a turn before receiving the user's message");
            }
        }).await.context("Pi initialization timed out")?
    }

    async fn respond(&mut self, turn: &Turn, p: &Value) -> Result<()> {
        let mut answer = json!({"type":"extension_ui_response","id":p["id"]});
        let title = p["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Pi");
        let body = p["message"]
            .as_str()
            .or(p["prompt"].as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(title);
        match p["method"].as_str() {
            Some("confirm") => {
                let decision = turn
                    .approval(
                        "command",
                        format!("{title}\n{body}"),
                        &[("accept", "Allow once"), ("decline", "Decline")],
                    )
                    .await?;
                answer["confirmed"] = json!(decision == "accept");
            }
            Some("select" | "input" | "editor") => {
                let choices = p["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|label| json!({"label":label,"description":label}))
                    .collect::<Vec<_>>();
                let result = turn
                    .request(
                        "user_input",
                        json!({"type":"user_input_request","questions":[{
                    "id":"answer","header":title,"question":body,"options":choices,
                    "allowCustomAnswer":p["method"]!="select"}]}),
                    )
                    .await?;
                let value = &result["answers"]["answer"];
                if let Some(text) = value.as_str().or(value[0].as_str()) {
                    answer["value"] = json!(text);
                } else {
                    answer["cancelled"] = json!(true);
                }
            }
            Some("notify" | "setStatus" | "setTitle" | "setWidget" | "set_editor_text") => {
                return Ok(());
            }
            _ => answer["cancelled"] = json!(true),
        }
        self.io.send(answer).await
    }
}

fn pieces(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        return excerpt(s);
    }
    let values = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["text"].as_str())
        .collect::<Vec<_>>();
    if values.is_empty() {
        String::new()
    } else {
        values.join("\n")
    }
}

pub async fn run(turn: &Turn) -> Result<()> {
    let mut args = vec!["--mode", "rpc"];
    if let Some(path) = &turn.session {
        ensure!(
            std::path::Path::new(path).is_absolute(),
            "Invalid Pi session path"
        );
        args.extend(["--session", path]);
    }
    let restricted = turn.mode != "full-access" || turn.interaction == "plan";
    if restricted {
        args.extend(["--no-extensions", "--no-tools"]);
    }
    let mut pi = Pi {
        io: Process::start(turn, "pi", &args)?,
        seq: 0,
    };
    let state = pi.invoke(json!({"type":"get_state"})).await?;
    let file = required(&state, "sessionFile")?;
    ensure!(
        std::path::Path::new(file).is_absolute(),
        "Pi did not return a session file"
    );
    ensure!(
        turn.session.as_deref().is_none_or(|value| value == file),
        "Pi resumed a different conversation"
    );
    ensure!(state["isStreaming"] != true, "Pi is already running");
    turn.bind(file).await?;
    let available = pi.invoke(json!({"type":"get_available_models"})).await?;
    let models = available["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let slug = format!("{}/{}", v["provider"].as_str()?, v["id"].as_str()?);
            Some(json!({"slug":slug,"name":v["name"]}))
        })
        .collect();
    turn.remember_models(models)?;
    if turn.model != "default" {
        let (provider, model) = turn
            .model
            .split_once('/')
            .context("Pi model must use provider/model")?;
        pi.invoke(json!({"type":"set_model","provider":provider,"modelId":model}))
            .await?;
    }
    if let Some(level) = turn.selection["options"]["reasoningEffort"].as_str() {
        pi.invoke(json!({"type":"set_thinking_level","level":level}))
            .await?;
    }
    let message = turn.content_text().await?;
    pi.io
        .send(json!({"id":"start","type":"prompt","message":message,"streamingBehavior":"steer"}))
        .await?;
    let mut output = Text::new(turn);
    let mut counts = [0u64; 5];
    let mut cost = None;
    let mut error = None;
    let mut accepted = false;
    let mut finished = false;
    loop {
        let event = pi.io.next().await?;
        match event["type"].as_str() {
            Some("response") if event["id"] == "start" => {
                ensure!(
                    event["success"] == true,
                    "Pi: {}",
                    event["error"].as_str().unwrap_or("Prompt failed")
                );
                accepted = true;
                if event["data"]["disposition"] == "handled" {
                    finished = true;
                }
            }
            Some("extension_ui_request") => pi.respond(turn, &event).await?,
            Some("message_update") => {
                let change = &event["assistantMessageEvent"];
                if change["type"] == "text_delta"
                    && let Some(text) = change["delta"].as_str()
                {
                    output.append(text).await?;
                }
            }
            Some("message_end") if event["message"]["role"] == "assistant" => {
                let message = &event["message"];
                output.finish(Some(&pieces(&message["content"]))).await?;
                if message["stopReason"] == "error" {
                    error = Some(
                        message["errorMessage"]
                            .as_str()
                            .unwrap_or("Pi model error")
                            .to_owned(),
                    );
                } else {
                    error = None;
                }
                let u = &message["usage"];
                for (i, key) in ["input", "cacheRead", "cacheWrite", "output", "reasoning"]
                    .into_iter()
                    .enumerate()
                {
                    counts[i] = counts[i].saturating_add(u[key].as_u64().unwrap_or(0));
                }
                if let Some(value) = u["cost"]["total"].as_f64() {
                    cost = Some(cost.unwrap_or(0.) + value);
                }
            }
            Some("tool_execution_start" | "tool_execution_end" | "tool_execution_update") => {
                ensure!(!restricted, "Pi offered a tool in a restricted turn");
                let key = format!("{}:{}", turn.run, required(&event, "toolCallId")?);
                let name = event["toolName"].as_str().unwrap_or("Tool");
                let status = if event["type"] != "tool_execution_end" {
                    "running"
                } else if event["isError"] == true {
                    "failed"
                } else {
                    "completed"
                };
                let mut item = json!({"type":"command_execution","title":name});
                if event["args"].is_object() {
                    item["input"] = json!(excerpt(&format!("{} {}", name, event["args"])));
                }
                let value = event.get("result").or(event.get("partialResult"));
                if let Some(value) = value {
                    item["output"] = json!(excerpt(&pieces(&value["content"])));
                }
                let run = turn.run.clone();
                let fallback = name.to_owned();
                turn.update(move |p, _| {
                    if !item["input"].is_string() && p.row("turnItems", &key).is_err() {
                        item["input"] = json!(fallback);
                    }
                    p.item(&run, &key, status, item)
                })
                .await?;
            }
            Some("agent_end") if event["willRetry"] != true => finished = true,
            _ => {}
        }
        if finished && accepted {
            break;
        }
    }
    output.finish(None).await?;
    turn.usage(counts, cost)?;
    pi.io.done().await;
    if let Some(error) = error {
        bail!("Pi: {error}");
    }
    Ok(())
}
