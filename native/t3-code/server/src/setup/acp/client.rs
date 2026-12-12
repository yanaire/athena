use super::*;
use std::collections::HashSet;

pub(super) struct Client {
    pub hello: Value,
    pub history: Vec<(bool, String)>,
    io: Process,
    seq: u64,
    bytes: usize,
}

fn sample(value: &Value, max: usize) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= max && !v.contains('\0'))
}
fn methods(hello: &Value) -> Value {
    let mut known = HashSet::new();
    let rows=hello["authMethods"].as_array().into_iter().flatten().filter_map(|m|{
        let id=sample(&m["id"],128)?;
        if !known.insert(id){return None;}
        let ty=match m["type"].as_str().unwrap_or("agent"){
            "env_var"=>"credentials","agent"=>"agent","terminal"=>"terminal",_=>return None,
        };
        Some(json!({"id":id,"type":ty,"name":sample(&m["name"],256).unwrap_or(id),"description":sample(&m["description"],1024)}))
    }).take(32).collect::<Vec<_>>();
    json!(rows)
}

impl Client {
    pub(super) async fn open(
        host: &Host,
        profile: &Value,
        cwd: &Path,
        interactive: bool,
    ) -> Result<Self> {
        let mut config = profile.clone();
        host.database
            .read(|db| auth::load_credentials(host, db, &mut config))?;
        Self::open_with(host, profile, &config, cwd, interactive).await
    }

    pub(super) async fn open_with(
        host: &Host,
        profile: &Value,
        config: &Value,
        cwd: &Path,
        interactive: bool,
    ) -> Result<Self> {
        let args = config["commandArgs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let io = Process::launch("acpRegistry", config, cwd, "ACP", &args)?;
        let mut client = Self {
            io,
            seq: 0,
            hello: Value::Null,
            history: vec![],
            bytes: 0,
        };
        let mut caps = json!({"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false});
        if interactive {
            caps["elicitation"] = json!({"url":{}});
        }
        let hello = client
            .call(
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":caps,
            "clientInfo":{"name":"t3-code","title":"T3 Code","version":env!("CARGO_PKG_VERSION")}}),
            )
            .await?;
        ensure!(hello["protocolVersion"] == 1, "Unsupported ACP version");
        let key = identity("acpRegistry", profile);
        let methods = methods(&hello);
        if host.database.record("acp-methods", &key)?.as_ref() != Some(&methods) {
            host.database.put("acp-methods", &key, &methods)?;
            host.setup.signal();
        }
        client.hello = hello;
        Ok(client)
    }

    pub(super) fn can_logout(&self) -> bool {
        self.hello["agentCapabilities"]["auth"]["logout"].is_object()
    }

    pub(super) async fn verify(
        &mut self,
        host: &Host,
        instance: &str,
        cwd: &Path,
    ) -> Result<Value> {
        let start = self
            .call("session/new", json!({"cwd":cwd,"mcpServers":[]}))
            .await?;
        let native = required(&start, "sessionId")?;
        let models = crate::worker::acp::catalog(&start);
        if !models.is_empty() {
            host.database.put(
                "model-catalog",
                instance,
                &json!(models.into_iter().take(256).collect::<Vec<_>>()),
            )?;
        }
        let caps = &self.hello["agentCapabilities"]["sessionCapabilities"];
        if caps["close"].is_object() {
            let _ = self
                .call("session/close", json!({"sessionId":native}))
                .await;
        }
        if self.hello["agentCapabilities"]["sessionCapabilities"]["delete"].is_object() {
            let _ = self
                .call("session/delete", json!({"sessionId":native}))
                .await;
        }
        Ok(json!({"status":"authenticated","canLogout":self.can_logout()}))
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.invoke(method, params, None).await
    }

    fn record(&mut self, update: &Value) -> Result<()> {
        let user = match update["sessionUpdate"].as_str() {
            Some("user_message_chunk") => true,
            Some("agent_message_chunk") => false,
            _ => return Ok(()),
        };
        let Some(text) = update["content"]["text"].as_str().filter(|v| !v.is_empty()) else {
            return Ok(());
        };
        self.bytes += text.len();
        ensure!(
            self.bytes <= 16 * 1024 * 1024,
            "Session replay is too large"
        );
        if let Some(last) = self.history.last_mut()
            && last.0 == user
        {
            last.1.push_str(text);
        } else {
            ensure!(self.history.len() < 10000, "Too many messages in session");
            self.history.push((user, text.to_owned()));
        }
        Ok(())
    }

    pub(super) async fn invoke(
        &mut self,
        method: &str,
        params: Value,
        mut login: Option<(&mut Job, &Host)>,
    ) -> Result<Value> {
        self.seq += 1;
        self.io
            .send(json!({"jsonrpc":"2.0","method":method,"id":self.seq,"params":params}))
            .await?;
        for _ in 0..100000 {
            let msg = self.io.next().await?;
            if let Some(request) = msg["method"].as_str() {
                let p = &msg["params"];
                if msg["id"].is_null() {
                    if method == "session/load"
                        && request == "session/update"
                        && p["sessionId"] == params["sessionId"]
                    {
                        self.record(&p["update"])?;
                    }
                    continue;
                }
                let mut reply = json!({"jsonrpc":"2.0","id":msg["id"]});
                match request {
                    "session/request_permission" => {
                        reply["result"] = json!({"outcome":{"outcome":"cancelled"}})
                    }
                    "elicitation/create" => {
                        let mut action = "decline";
                        if p["mode"] == "url"
                            && let Some((job, host)) = login.as_mut()
                            && let Some(id) = sample(&p["elicitationId"], 128)
                            && let Some(url) = sample(&p["url"], 16384).filter(|v| auth::web(v))
                        {
                            job.wait(
                                host,
                                json!({"type":"browser","id":id,"url":url,"requiresConsent":true}),
                            )?;
                            if job.answer().await?["action"] == "accept" {
                                action = "accept";
                            }
                            job.verifying(host)?;
                        }
                        reply["result"] = json!({"action":action});
                    }
                    _ => {
                        reply["error"] =
                            json!({"code":-32601,"message":"Not supported during provider setup"})
                    }
                }
                self.io.send(reply).await?;
                continue;
            }
            if msg["id"] != self.seq {
                continue;
            }
            if let Some(err) = msg.get("error").filter(|e| !e.is_null()) {
                if err["code"] == -32000 {
                    bail!(Failure("authentication_failed"));
                }
                // Provider errors can echo write-only configuration and headers.
                bail!(
                    "ACP request {method} failed ({})",
                    err["code"].as_i64().unwrap_or(-32603)
                );
            }
            return msg
                .get("result")
                .cloned()
                .context("Incomplete agent response");
        }
        bail!("Too many messages from the agent")
    }
}
