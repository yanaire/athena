//! Agent Client Protocol over stdio. Only advertise implemented capabilities.
//! Replay frames emitted during load never create duplicate local chat items.
use super::{
    activity::Activity,
    protocol::{Process, Text, excerpt},
    *,
};
use std::time::Duration;

struct Client<'a> {
    turn: &'a Turn,
    io: Process,
    seq: u64,
    session: String,
    answer: Text,
    activity: Activity,
    config: Value,
    thought: String,
}

fn option<'a>(setup: &'a Value, name: &str) -> Option<&'a Value> {
    setup["configOptions"]
        .as_array()?
        .iter()
        .find(|entry| entry["id"] == name || entry["category"] == name)
}

fn option_values(entry: &Value) -> Vec<&Value> {
    let mut rows = Vec::new();
    for o in entry["options"].as_array().into_iter().flatten() {
        if let Some(group) = o["options"].as_array() {
            rows.extend(group);
        } else if o["value"].is_string() {
            rows.push(o);
        }
    }
    rows
}

pub(crate) fn catalog(setup: &Value) -> Vec<Value> {
    if let Some(entry) = option(setup, "model") {
        return option_values(entry)
            .into_iter()
            .filter(|o| o["value"].is_string())
            .map(|o| json!({"slug":o["value"],"name":o["name"]}))
            .collect();
    }
    setup["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["modelId"].is_string())
        .map(|o| json!({"slug":o["modelId"],"name":o["name"]}))
        .collect()
}

fn launch(turn: &Turn) -> Result<Process> {
    let args = match turn.driver.as_str() {
        "acp" | "acpRegistry" => turn
            .profile
            .get("commandArgs")
            .unwrap_or(&turn.profile["args"])
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| a.as_str().context("Invalid ACP argument"))
            .collect::<Result<Vec<_>>>()?,
        "kiro" => vec!["acp", "--agent-engine=v3", "--auth-method=cli"],
        _ => vec!["acp"],
    };
    Process::start(turn, &turn.driver, &args)
}

impl Client<'_> {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        let seq = self.seq;
        let sending = method == "session/prompt";
        self.io
            .send(json!({"jsonrpc":"2.0","id":seq,"method":method,"params":params}))
            .await?;
        loop {
            let msg = if sending {
                self.io.next().await?
            } else {
                tokio::time::timeout(Duration::from_secs(60), self.io.next())
                    .await
                    .context("ACP session setup timed out")??
            };
            if let Some(name) = msg["method"].as_str() {
                let input = &msg["params"];
                if !msg["id"].is_null() {
                    let mut response = json!({"jsonrpc":"2.0","id":msg["id"]});
                    if name == "session/request_permission" {
                        response["result"] = if sending && input["sessionId"] == self.session {
                            self.permission(input).await?
                        } else {
                            cancelled()
                        };
                    } else {
                        response["error"] =
                            json!({"code":-32601,"message":"Unsupported ACP client method"});
                    }
                    self.io.send(response).await?;
                } else if name == "session/update" && input["sessionId"] == self.session {
                    let update = &input["update"];
                    if update["sessionUpdate"] == "config_option_update" {
                        self.config["configOptions"] = update["configOptions"].clone();
                    } else if sending {
                        self.update(update).await?;
                    }
                }
                continue;
            }
            if msg["id"] != seq {
                continue;
            }
            if let Some(error) = msg.get("error") {
                if error["code"] == -32000 {
                    bail!("ACP authentication required. Sign in through the provider CLI.");
                }
                bail!(
                    "ACP {} failed: {}",
                    method,
                    error["message"].as_str().unwrap_or("No response")
                );
            }
            return Ok(msg["result"].clone());
        }
    }

    async fn permission(&self, p: &Value) -> Result<Value> {
        let info = &p["toolCall"];
        let options = p["options"]
            .as_array()
            .context("Permission options missing")?;
        let token = |kind: &str| {
            options
                .iter()
                .find(|o| o["kind"] == kind)
                .and_then(|o| o["optionId"].as_str())
        };
        let Some(allow) = token("allow_once") else {
            return Ok(cancelled());
        };
        let change = matches!(info["kind"].as_str(), Some("edit" | "delete" | "move"));
        let auto = self.turn.interaction != "plan"
            && (self.turn.mode == "full-access"
                || self.turn.mode == "auto-accept-edits" && info["kind"] == "edit");
        let accepted = if auto {
            true
        } else {
            let prompt = format!(
                "{}\n{}",
                info["title"].as_str().unwrap_or("Allow this tool?"),
                excerpt(&info["rawInput"].to_string())
            );
            let decision = self
                .turn
                .approval(
                    if change { "file-change" } else { "command" },
                    prompt,
                    &[("accept", "Allow once"), ("decline", "Decline")],
                )
                .await?;
            decision == "accept"
        };
        let selected = if accepted {
            Some(allow)
        } else {
            token("reject_once")
        };
        Ok(match selected {
            Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
            None => cancelled(),
        })
    }

    async fn set_option(&mut self, id: &str, value: &str) -> Result<()> {
        let entry = option(&self.config, id)
            .with_context(|| format!("ACP provider does not offer {id}"))?;
        let actual = entry["id"].as_str().unwrap_or(id);
        let choices = option_values(entry);
        ensure!(
            choices.is_empty() || choices.iter().any(|o| o["value"] == value),
            "Unsupported {id} option: {value}"
        );
        if entry["currentValue"] == value && !matches!(id, "mode" | "autopilot") {
            return Ok(());
        }
        let result = self
            .call(
                "session/set_config_option",
                json!({"sessionId":self.session,"configId":actual,"value":value}),
            )
            .await?;
        if result["configOptions"].is_array() {
            self.config["configOptions"] = result["configOptions"].clone();
        }
        Ok(())
    }

    async fn mode(&mut self, candidates: &[&str]) -> Result<()> {
        let modes = &self.config["modes"];
        if let Some(choices) = modes["availableModes"].as_array() {
            let selected = candidates
                .iter()
                .find(|&&id| choices.iter().any(|mode| mode["id"] == id))
                .context("Requested mode unavailable")?;
            if modes["currentModeId"] != *selected || self.turn.driver == "fx" {
                self.call(
                    "session/set_mode",
                    json!({"sessionId":self.session,"modeId":selected}),
                )
                .await?;
            }
        } else if let Some(entry) = option(&self.config, "mode") {
            let choices = option_values(entry);
            let selected = candidates
                .iter()
                .find(|&&id| choices.iter().any(|mode| mode["value"] == id))
                .context("Requested mode unavailable")?;
            self.set_option("mode", selected).await?;
        } else {
            bail!("This agent does not advertise the requested mode");
        }
        Ok(())
    }

    async fn configure(&mut self) -> Result<()> {
        let turn = self.turn;
        match turn.driver.as_str() {
            "kiro" => {
                if let Some(agent) = turn.selection["options"]["mode"].as_str() {
                    self.set_option("mode", agent).await?;
                }
                self.set_option(
                    "autopilot",
                    if turn.mode == "full-access" && turn.interaction != "plan" {
                        "on"
                    } else {
                        "off"
                    },
                )
                .await?;
            }
            "fx" => {
                self.mode(match turn.mode.as_str() {
                    "auto" => &["auto", "code"],
                    "full-access" => &["full-access"],
                    _ => &["ask"],
                })
                .await?
            }
            "antigravity"
                if self.config["modes"].is_object() || option(&self.config, "mode").is_some() =>
            {
                self.mode(if turn.mode == "auto" {
                    &["auto"]
                } else {
                    &["default"]
                })
                .await?;
            }
            _ => {}
        }
        if turn.interaction == "plan" {
            self.mode(&["plan"]).await?;
        } else if turn.driver == "opencode" && self.config["modes"]["currentModeId"] == "plan" {
            self.mode(&["build"]).await?;
        }
        let mut model = turn.model.as_str();
        if turn.driver == "fx"
            && let Some((provider, rest)) = model.split_once(':')
            && option(&self.config, "provider").is_some()
        {
            self.set_option("provider", provider).await?;
            model = rest;
        }
        self.turn.remember_models(catalog(&self.config))?;
        if model != "default" {
            if option(&self.config, "model").is_some() {
                self.set_option("model", model).await?;
            } else if self.config["models"]["currentModelId"] != model {
                self.call(
                    "session/set_model",
                    json!({"sessionId":self.session,"modelId":model}),
                )
                .await?;
            }
        }
        if let Some(settings) = turn.selection["options"].as_object() {
            for (key, value) in settings {
                if matches!(
                    key.as_str(),
                    "mode" | "model" | "autopilot" | "permissions" | "provider"
                ) {
                    continue;
                }
                let key = if key == "reasoningEffort" {
                    if turn.driver == "kiro" {
                        "effortLevel"
                    } else {
                        "effort"
                    }
                } else {
                    key
                };
                if let Some(value) = value.as_str()
                    && option(&self.config, key).is_some()
                {
                    self.set_option(key, value).await?;
                }
            }
        }
        Ok(())
    }

    async fn update(&mut self, u: &Value) -> Result<()> {
        match u["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                self.activity
                    .end(self.turn, &self.thought, "reasoning", None)
                    .await?;
                if let Some(t) = u["content"]["text"].as_str() {
                    self.answer.append(t).await?;
                }
            }
            Some("agent_thought_chunk") => {
                if let Some(t) = u["content"]["text"].as_str() {
                    self.activity
                        .delta(self.turn, &self.thought, "reasoning", t)
                        .await?;
                }
            }
            Some("tool_call" | "tool_call_update") => {
                self.answer.finish(None).await?;
                self.activity
                    .end(self.turn, &self.thought, "reasoning", None)
                    .await?;
                self.thought = id();
                let key = format!("{}:{}", self.turn.run, required(u, "toolCallId")?);
                let status = match u["status"].as_str() {
                    Some("completed") => "completed",
                    Some("failed") => "failed",
                    _ => "running",
                };
                let mut row = json!({"type":"command_execution"});
                if let Some(title) = u["title"].as_str() {
                    row["title"] = json!(excerpt(title));
                }
                if let Some(input) = u.get("rawInput").filter(|v| !v.is_null()) {
                    row["input"] = json!(excerpt(&input.to_string()));
                }
                let mut output = Vec::new();
                for (index, c) in u["content"].as_array().into_iter().flatten().enumerate() {
                    if c["type"] == "diff" && c["path"].is_string() {
                        let mut diff = json!({"type":"file_change","fileName":c["path"]});
                        if let Some(s) = c["oldText"].as_str() {
                            diff["oldStr"] = json!(excerpt(s));
                        }
                        if let Some(s) = c["newText"].as_str() {
                            diff["newStr"] = json!(excerpt(s));
                        }
                        self.turn
                            .item(&format!("{key}:{index}"), status, diff)
                            .await?;
                    } else if let Some(s) = c["content"]["text"].as_str() {
                        output.push(s);
                    }
                }
                if !output.is_empty() {
                    row["output"] = json!(excerpt(&output.join("\n")));
                } else if !u["rawOutput"].is_null() {
                    row["output"] = json!(excerpt(
                        u["rawOutput"]
                            .as_str()
                            .unwrap_or(&u["rawOutput"].to_string())
                    ));
                }
                let run = self.turn.run.clone();
                self.turn
                    .update(move |p, _| {
                        if !row["input"].is_string() && p.row("turnItems", &key).is_err() {
                            row["input"] = json!(row["title"].as_str().unwrap_or("Tool"));
                        }
                        p.item(&run, &key, status, row)
                    })
                    .await?;
            }
            Some("plan") => self.turn.todos(&u["entries"], None).await?,
            Some("available_commands_update") => {
                self.turn.host.database.put(
                    "provider-commands",
                    &self.turn.provider,
                    &u["availableCommands"],
                )?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn cancelled() -> Value {
    json!({"outcome":{"outcome":"cancelled"}})
}

pub async fn run(turn: &Turn) -> Result<()> {
    let mut client = Client {
        turn,
        io: launch(turn)?,
        seq: 0,
        session: String::new(),
        answer: Text::new(turn),
        activity: Activity::default(),
        thought: id(),
        config: json!({}),
    };
    let hello = client
        .call(
            "initialize",
            json!({"protocolVersion":1,
        "clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false},
        "clientInfo":{"name":"t3-code","title":"T3 Code","version":env!("CARGO_PKG_VERSION")}}),
        )
        .await?;
    ensure!(
        hello["protocolVersion"] == 1,
        "Incompatible ACP protocol version"
    );
    let tools = turn
        .tools
        .acp(hello["agentCapabilities"]["mcpCapabilities"]["http"] == true);
    let mut request = json!({"cwd":turn.cwd,"mcpServers":tools});
    let load = hello["agentCapabilities"]["loadSession"] == true;
    let resume = turn.session.as_ref().filter(|_| {
        load || hello["agentCapabilities"]["sessionCapabilities"]["resume"].is_object()
    });
    let result = if let Some(session) = resume {
        request["sessionId"] = json!(session);
        client.session = session.clone();
        client
            .call(
                if load {
                    "session/load"
                } else {
                    "session/resume"
                },
                request,
            )
            .await?
    } else {
        let result = client.call("session/new", request).await?;
        client.session = required(&result, "sessionId")?.to_owned();
        result
    };
    client.config = result;
    turn.bind(&client.session).await?;
    client.configure().await?;
    let mut prompt_turn = turn.clone();
    if resume.is_none() {
        prompt_turn.session = None;
    }
    let prompt = prompt_turn.content().await?;
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId":client.session,"prompt":prompt}),
        )
        .await?;
    client
        .activity
        .end(turn, &client.thought, "reasoning", None)
        .await?;
    client.answer.finish(None).await?;
    ensure!(
        !matches!(
            result["stopReason"].as_str(),
            Some("cancelled" | "refusal" | "max_tokens" | "max_turn_requests")
        ),
        "ACP turn ended: {}",
        result["stopReason"]
    );
    if let Some(usage) = result.get("usage") {
        let count = |field: &str| usage[field].as_u64().unwrap_or(0);
        turn.usage(
            [
                count("inputTokens").saturating_sub(count("cachedReadTokens")),
                count("cachedReadTokens"),
                count("cachedWriteTokens"),
                count("outputTokens"),
                count("thoughtTokens"),
            ],
            None,
        )?;
    }
    client.io.done().await;
    Ok(())
}
