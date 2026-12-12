//! MCP apps are bound to the provider conversation and the tool that
//! produced the snapshot. Provider requests share the original process.
use super::{protocol::Process, *};
use crate::{db::records, mcp::http::Listener};
use anyhow::anyhow;
use std::{
    collections::HashMap,
    sync::{Mutex, mpsc as sync},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
mod snapshot;
fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn data<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}
fn thread_key(turn: &Turn, native: &str) -> String {
    format!(
        "provider:{}",
        crate::digest(format!("{}\0{}\0{}", turn.thread, turn.provider, native))
    )
}
const LIMIT: Duration = Duration::from_secs(25);

#[derive(Default)]
pub(crate) struct Registry(Mutex<HashMap<String, Session>>);
#[derive(Clone)]
struct Session {
    run: String,
    provider: String,
    channel: mpsc::Sender<Command>,
    stop: CancellationToken,
}
impl Registry {
    pub(crate) fn accepts(&self, turn: &Turn) -> bool {
        self.0
            .lock()
            .unwrap()
            .get(&turn.thread)
            .is_some_and(|v| v.run == turn.run && !v.stop.is_cancelled())
    }
}
#[derive(Clone, Copy)]
enum Action {
    List,
    Read,
    Call,
}
pub(super) struct Command {
    action: Action,
    server: String,
    params: Value,
    reply: sync::Sender<Result<Value>>,
    deadline: Instant,
}
impl Session {
    fn rpc(&self, action: Action, server: &str, params: Value) -> Result<Value> {
        let (reply, inbox) = sync::channel();
        ensure!(!self.stop.is_cancelled(), "session-stopped");
        self.channel
            .try_send(Command {
                action,
                server: server.to_owned(),
                params,
                reply,
                deadline: Instant::now() + LIMIT,
            })
            .map_err(|_| anyhow!("session-stopped"))?;
        inbox.recv_timeout(LIMIT).context("request-failed")?
    }
}
fn app(item: &Value) -> Result<&Value> {
    let value = &item["output"]["t3McpApp"];
    let (server, tool) = (s(value, "server"), s(value, "tool"));
    ensure!(
        item["type"] == "dynamic_tool"
            && item["providerThreadId"].is_string()
            && !server.is_empty()
            && !tool.is_empty()
            && item["toolName"] == format!("{server}.{tool}")
            && s(value, "resourceUri").starts_with("ui://")
            && value["attachmentId"].is_string(),
        "not-an-app"
    );
    Ok(value)
}
fn descends(db: &Connection, origin: &str, thread: &str) -> Result<bool> {
    let mut current = thread.to_owned();
    for _ in 0..128 {
        if current == origin {
            return Ok(true);
        }
        let p = Projection::load(db, &current)?;
        let Some(parent) = p.0["thread"]["lineage"]["parentThreadId"].as_str() else {
            return Ok(false);
        };
        current = parent.to_owned();
    }
    Ok(false)
}
fn namespace(thread: &str) -> String {
    format!("mcp-app-context:{thread}")
}
impl Host {
    pub(crate) fn app_context(&self, thread: &str) -> Result<Vec<Value>> {
        self.database.read(|db| {
            let mut context = Vec::new();
            let mut bytes = 0;
            for entry in records::list(db, &namespace(thread))?.into_iter().take(24) {
                let Some(source) = entry["origin"].as_str() else {
                    continue;
                };
                let Ok(p) = Projection::load(db, source) else {
                    continue;
                };
                let Ok(item) = p.row("turnItems", s(&entry, "itemId")) else {
                    continue;
                };
                if app(item).is_err() || !descends(db, source, thread)? {
                    continue;
                }
                bytes += s(&entry, "text").len();
                if bytes > 64 * 1024 {
                    break;
                }
                context.push(entry);
            }
            Ok(context)
        })
    }
    pub(crate) fn app_api(&self, method: &str, input: &Value) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let id = required(input, "itemId")?;
        let (source, provider) = self.database.read(|db| {
            let p = Projection::load(db, thread)?;
            let item = p.row("turnItems", id).context("not-an-app")?;
            let source = app(item)?;
            Ok((
                source.clone(),
                required(item, "providerThreadId")?.to_owned(),
            ))
        })?;
        let server = required(&source, "server")?;
        if method == "mcpApps.updateModelContext" {
            let target = required(input, "conversationThreadId")?;
            let mut messages = Vec::new();
            for block in data(input, "content") {
                ensure!(block["type"] == "text", "unsupported-content");
                messages.push(
                    block["text"]
                        .as_str()
                        .context("unsupported-content")?
                        .to_string(),
                );
            }
            if let Some(content) = input.get("structuredContent").filter(|v| !v.is_null()) {
                ensure!(content.is_object(), "unsupported-content");
                messages.push(content.to_string());
            }
            let text = messages.join("\n");
            ensure!(text.len() <= 16 * 1024, "request-failed");
            self.database.edit_records(|db|{
                ensure!(descends(db,thread,target)?,"not-an-app");
                if text.is_empty(){records::delete(db,&namespace(target),id)?;}
                else{records::put(db,&namespace(target),id,&json!({"origin":thread,"itemId":id,"server":server,"tool":source["tool"],"text":text}))?;}
                Ok(())
            })?;
            return Ok(Value::Null);
        }
        let session = self
            .apps
            .0
            .lock()
            .unwrap()
            .get(thread)
            .filter(|v| v.provider == provider)
            .cloned()
            .context("session-stopped")?;
        if method == "mcpApps.readResource" {
            return session.rpc(Action::Read, server, json!({"uri":required(input,"uri")?}));
        }
        let name = required(input, "name")?;
        let tools = session.rpc(Action::List, server, json!({}))?;
        let tool = find_tool(&tools, server, name);
        let visible = tool.is_some_and(|v| {
            v["_meta"]["ui"]["visibility"]
                .as_array()
                .is_none_or(|list| list.iter().any(|s| s == "app"))
        });
        if method == "mcpApps.toolInfo" {
            let mut info = json!({"callable":visible,"readOnly":tool.is_some_and(|t|t["annotations"]["readOnlyHint"]==true)});
            if let Some(t) = tool {
                info["tool"] = t.clone();
                if let Some(title) = t["title"].as_str().or(t["annotations"]["title"].as_str()) {
                    info["title"] = json!(title);
                }
            }
            return Ok(info);
        }
        ensure!(method == "mcpApps.callTool" && visible, "tool-not-callable");
        ensure!(input["arguments"].is_object(), "request-failed");
        session.rpc(
            Action::Call,
            server,
            json!({"tool":name,"arguments":input["arguments"]}),
        )
    }
}
fn tools<'a>(response: &'a Value, server: &str) -> Option<&'a Value> {
    data(response, "data")
        .iter()
        .chain(data(response, "mcpServers"))
        .chain(data(response, "servers"))
        .find(|v| v["name"] == server)
        .map(|v| &v["tools"])
}
fn find_tool<'a>(response: &'a Value, server: &str, name: &str) -> Option<&'a Value> {
    let items = tools(response, server)?;
    if let Some(map) = items.as_object() {
        return map
            .get(name)
            .filter(|v| v["name"].is_null() || v["name"] == name);
    }
    items.as_array()?.iter().find(|v| v["name"] == name)
}

use snapshot::Capture;
enum Pending {
    Resolve(Capture),
    Save(Capture),
    User(sync::Sender<Result<Value>>),
}
pub(super) struct Apps {
    turn: Turn,
    native: String,
    registered: bool,
    active: bool,
    suggestion: Option<String>,
    tx: mpsc::Sender<Command>,
    rx: mpsc::Receiver<Command>,
    stop: CancellationToken,
    pending: HashMap<String, (Instant, Pending)>,
    tools: HashMap<String, Value>,
}
impl Drop for Apps {
    fn drop(&mut self) {
        self.stop.cancel();
        if self.registered {
            let mut active = self.turn.host.apps.0.lock().unwrap();
            if active
                .get(&self.turn.thread)
                .is_some_and(|s| s.run == self.turn.run)
            {
                active.remove(&self.turn.thread);
            }
        }
    }
}
impl Apps {
    pub(super) fn new(turn: &Turn) -> Self {
        let (tx, rx) = mpsc::channel(16);
        Self {
            turn: turn.clone(),
            native: String::new(),
            registered: false,
            active: false,
            suggestion: None,
            tx,
            rx,
            stop: turn.host.shutdown.child_token(),
            pending: HashMap::new(),
            tools: HashMap::new(),
        }
    }
    pub(super) fn bind(&mut self, native: &str) -> Result<()> {
        self.native = native.to_owned();
        let provider = thread_key(&self.turn, native);
        let turn = &self.turn;
        self.active = turn.host.database.read(|db| {
            Ok(Projection::load(db, &turn.thread)?
                .rows("turnItems")
                .iter()
                .any(|item| item["providerThreadId"] == provider && app(item).is_ok()))
        })?;
        let session = Session {
            run: turn.run.clone(),
            provider,
            channel: self.tx.clone(),
            stop: self.stop.clone(),
        };
        if let Some(old) = turn
            .host
            .apps
            .0
            .lock()
            .unwrap()
            .insert(turn.thread.clone(), session)
        {
            old.stop.cancel();
        }
        self.registered = true;
        Ok(())
    }
    fn request(&self, action: Action, server: &str, params: &Value, k: &str) -> Value {
        if self.turn.driver == "claudeAgent" {
            let request = match action {
                Action::Read => {
                    json!({"subtype":"mcp_read_resource","serverName":server,"uri":params["uri"]})
                }
                Action::List => json!({"subtype":"mcp_status","liveReply":true}),
                Action::Call => {
                    let sanitize = |v: &str| {
                        v.chars()
                            .map(|ch| {
                                if ch.is_ascii_alphanumeric() || ch == '-' {
                                    ch
                                } else {
                                    '_'
                                }
                            })
                            .collect::<String>()
                    };
                    json!({"subtype":"mcp_call","tool":format!("mcp__{}__{}",sanitize(server),sanitize(s(params,"tool"))),
                        "arguments":params["arguments"],"result_not_for_model":true,"timeout_ms":20000})
                }
            };
            json!({"type":"control_request","request_id":k,"request":request})
        } else {
            let (method, params) = match action {
                Action::List => (
                    "mcpServerStatus/list",
                    json!({"threadId":self.native,"serverName":server,"detail":"toolsAndAuthOnly"}),
                ),
                Action::Read => (
                    "mcpServer/resource/read",
                    json!({"threadId":self.native,"server":server,"uri":params["uri"]}),
                ),
                Action::Call => (
                    "mcpServer/tool/call",
                    json!({"threadId":self.native,"server":server,"tool":params["tool"],"arguments":params["arguments"]}),
                ),
            };
            json!({"id":k,"method":method,"params":params})
        }
    }
    pub(super) async fn send(&mut self, process: &mut Process, command: Command) -> Result<()> {
        if command.deadline < Instant::now() || self.pending.len() >= 24 {
            return Ok(());
        }
        let k = id();
        process
            .send(self.request(command.action, &command.server, &command.params, &k))
            .await?;
        self.pending
            .insert(k, (command.deadline, Pending::User(command.reply)));
        Ok(())
    }
    async fn capture(&mut self, process: &mut Process, capture: Capture) -> Result<()> {
        self.pending
            .retain(|_, (until, _)| *until >= Instant::now());
        if self.pending.len() >= 24 || !capture.suitable() {
            return Ok(());
        }
        let k = id();
        let task = if snapshot::uri(&capture.uri) {
            process
                .send(self.request(
                    Action::Read,
                    &capture.server,
                    &json!({"uri":capture.uri}),
                    &k,
                ))
                .await?;
            Pending::Save(capture)
        } else if capture.uri.is_empty() && self.turn.driver == "claudeAgent" {
            process
                .send(self.request(Action::List, &capture.server, &Value::Null, &k))
                .await?;
            Pending::Resolve(capture)
        } else {
            return Ok(());
        };
        self.pending
            .insert(k, (Instant::now() + Duration::from_secs(6), task));
        Ok(())
    }
    pub(super) async fn observe_codex(
        &mut self,
        process: &mut Process,
        item: &Value,
    ) -> Result<()> {
        if item["type"] != "mcpToolCall" || item["result"].is_null() || !item["error"].is_null() {
            return Ok(());
        }
        let Some(uri) = item["mcpAppUi"]["resourceUri"]
            .as_str()
            .or(item["mcpAppResourceUri"].as_str())
            .or(item["appContext"]["resourceUri"].as_str())
            .filter(|v| snapshot::uri(v))
        else {
            return Ok(());
        };
        self.capture(
            process,
            Capture {
                key: format!("{}:{}", self.turn.run, required(item, "id")?),
                server: s(item, "server").to_owned(),
                tool: s(item, "tool").to_owned(),
                uri: uri.into(),
                result: item["result"].clone(),
                args: item["arguments"].clone(),
            },
        )
        .await
    }
    pub(super) async fn observe_claude(
        &mut self,
        process: &mut Process,
        block: &Value,
    ) -> Result<()> {
        if block["type"] == "tool_use"
            && s(block, "name").starts_with("mcp__")
            && !s(block, "name").starts_with("mcp__t3-code")
            && self.tools.len() < 128
            && block.to_string().len() <= 128 * 1024
        {
            self.tools.insert(s(block, "id").to_string(), block.clone());
        } else if block["type"] == "tool_result"
            && let Some(item) = self.tools.remove(s(block, "tool_use_id"))
            && block["is_error"] != true
        {
            let Some((server, tool)) = s(&item, "name")
                .trim_start_matches("mcp__")
                .split_once("__")
            else {
                return Ok(());
            };
            self.capture(
                process,
                Capture {
                    key: format!("{}:{}", self.turn.run, s(&item, "id")),
                    server: server.into(),
                    tool: tool.into(),
                    uri: String::new(),
                    result: json!({"content":block["content"]}),
                    args: item["input"].clone(),
                },
            )
            .await?;
        }
        Ok(())
    }
    pub(super) async fn sample(&mut self, process: &mut Process, native_turn: &str) {
        if !self.turn.suggestions_enabled() || native_turn.is_empty() {
            return;
        }
        let request = format!("sample-{}", id());
        let prompt = "Suggest the next message the user would type in this conversation. Return only that message, in the user's language, under 20 words. Don't use tools. Return an empty string if there is no clear next step.";
        if process
            .send(
                json!({"id":request,"method":"thread/sample","params":{"threadId":self.native,
            "expectedTurnId":native_turn,"prompt":prompt,"effort":"low"}}),
            )
            .await
            .is_ok()
        {
            self.suggestion = Some(request);
        }
    }
    pub(super) fn expect_claude_suggestion(&mut self) {
        self.suggestion = Some("claude".to_owned());
    }
    pub(super) async fn response(&mut self, process: &mut Process, frame: &Value) -> Result<bool> {
        if let Some(key) = &self.suggestion {
            let text = if key == "claude" && frame["type"] == "prompt_suggestion" {
                Some(s(frame, "suggestion"))
            } else if key != "claude" && frame["id"] == *key && frame["method"].is_null() {
                Some(s(&frame["result"], "text"))
            } else {
                None
            };
            if let Some(text) = text {
                self.suggestion = None;
                self.turn.suggest(text);
                return Ok(true);
            }
        }
        let (key, result) = if frame["type"] == "control_response" {
            (
                s(&frame["response"], "request_id"),
                frame["response"]
                    .get("response")
                    .filter(|_| frame["response"]["subtype"] == "success"),
            )
        } else if frame["method"].is_null() {
            (s(frame, "id"), frame.get("result"))
        } else {
            return Ok(false);
        };
        let Some((deadline, pending)) = self.pending.remove(key) else {
            return Ok(false);
        };
        if Instant::now() >= deadline {
            return Ok(true);
        }
        match pending {
            Pending::Resolve(mut capture) => {
                if let Some(result) = result
                    && let Some(tool) = find_tool(result, &capture.server, &capture.tool)
                {
                    let meta = &tool["_meta"];
                    if let Some(uri) = meta["ui"]["resourceUri"]
                        .as_str()
                        .or(meta["ui/resourceUri"].as_str())
                        .filter(|v| snapshot::uri(v))
                    {
                        capture.uri = uri.into();
                        self.capture(process, capture).await?;
                    }
                }
            }
            Pending::Save(capture) => {
                if let Some(result) = result
                    && capture.save(&self.turn, result.clone()).await.is_ok()
                {
                    self.active = true;
                }
            }
            Pending::User(reply) => {
                let _ = reply.send(result.cloned().context("request-failed"));
            }
        }
        Ok(true)
    }
    pub(super) async fn command(&mut self) -> Command {
        self.rx.recv().await.expect("retains own sender")
    }
    fn valid(&self) -> bool {
        if self.stop.is_cancelled() {
            return false;
        }
        self.turn
            .host
            .database
            .read(|db| {
                let p = Projection::load(db, &self.turn.thread)?;
                let t = &p.0["thread"];
                Ok(t["archivedAt"].is_null()
                    && t["deletedAt"].is_null()
                    && t["providerInstanceId"] == self.turn.provider
                    && t["activeProviderThreadId"] == thread_key(&self.turn, &self.native)
                    && !p.rows("runs").iter().any(|v| {
                        v["id"] != self.turn.run
                            && v["startedAt"].is_string()
                            && v["completedAt"].is_null()
                    }))
            })
            .unwrap_or(false)
    }
    pub(super) async fn finish(mut self, mut process: Process, listener: Arc<Listener>) {
        let _ = tokio::time::timeout(Duration::from_secs(7), async {
            while self
                .pending
                .values()
                .any(|(_, v)| !matches!(v, Pending::User(_)))
            {
                let Ok(frame) = process.next().await else {
                    break;
                };
                if self.response(&mut process, &frame).await.is_err() {
                    break;
                }
            }
        })
        .await;
        if !self.active && self.suggestion.is_none() || !self.valid() {
            process.done().await;
            return;
        }
        let mut config = self.turn.host.database.config_changes.subscribe();
        let mut events = self.turn.host.database.changes.subscribe();
        tokio::spawn(async move {
            let _listener = listener;
            let expires = tokio::time::sleep(Duration::from_secs(30 * 60));
            let suggestion_timeout = tokio::time::sleep(Duration::from_secs(15));
            tokio::pin!(expires, suggestion_timeout);
            loop {
                if !self.active && self.suggestion.is_none() {
                    break;
                }
                tokio::select! {
                    _=self.stop.cancelled()=>break,
                    _=config.changed()=>break,
                    _=events.changed()=>if !self.valid(){break;},
                    _=&mut expires=>break,
                    _=&mut suggestion_timeout,if self.suggestion.is_some()=>{self.suggestion=None;}
                    Some(command)=self.rx.recv()=>{
                        self.pending.retain(|_,(until,_)|*until>Instant::now());
                        if !self.valid()||self.send(&mut process,command).await.is_err(){break;}
                        expires.as_mut().reset(tokio::time::Instant::now()+Duration::from_secs(30*60));
                    }
                    message=process.next()=>{
                        let Ok(message)=message else{break};
                        if self.response(&mut process,&message).await.is_err(){break;}
                    }
                }
            }
            process.done().await;
        });
    }
}
