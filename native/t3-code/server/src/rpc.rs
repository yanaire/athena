//! Effect RPC / JSON. A stream has at most one unacknowledged chunk. Updates
//! waiting behind a slow client coalesce in the database revision watch.
use crate::{Host, Shared, auth::Session, flag, git, now, required};
use anyhow::{Result, bail};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, mpsc},
    task::{AbortHandle, JoinSet},
};

type SendQueue = mpsc::Sender<Value>;

pub(super) struct Stream {
    tx: SendQueue,
    id: Value,
    ack: Arc<Notify>,
}

impl Stream {
    pub async fn chunk(&self, values: Vec<Value>) -> Result<()> {
        self.tx
            .send(json!({"_tag":"Chunk","requestId":self.id,"values":values}))
            .await?;
        self.ack.notified().await;
        Ok(())
    }
    pub async fn one(&self, value: Value) -> Result<()> {
        self.chunk(vec![value]).await
    }
}

struct Call {
    task: AbortHandle,
    ack: Arc<Notify>,
}

pub async fn serve(host: Shared, session: Session, socket: WebSocket) {
    let Ok(_live) = crate::auth::Auth::connection(&host, &session) else {
        return;
    };
    let (mut sink, mut source) = socket.split();
    let (tx, mut rx) = mpsc::channel::<Value>(32);
    let mut calls = HashMap::<String, Call>::new();
    let mut tasks = JoinSet::new();
    let expires = tokio::time::sleep(
        (session.expires - time::OffsetDateTime::now_utc())
            .try_into()
            .unwrap_or_default(),
    );
    tokio::pin!(expires);
    loop {
        tokio::select! {
            _=host.shutdown.cancelled()=>break,
            _=&mut expires=>break,
            _=session.revoked.cancelled()=>break,
            Some(done)=tasks.join_next(),if !tasks.is_empty()=>{
                let (key,task_id)=match done {
                    Ok(value)=>value,
                    // Effect stops an individual subscription on unmount.
                    Err(error) if error.is_cancelled()=>continue,
                    Err(_)=>break,
                };
                if calls.get(&key).is_some_and(|c|c.task.id()==task_id){calls.remove(&key);}
            }
            Some(frame)=rx.recv()=>{
                let message=Message::Text(frame.to_string().into());
                if !matches!(tokio::time::timeout(Duration::from_secs(10),sink.send(message)).await,Ok(Ok(()))){break;}
            }
            frame=source.next()=>{
                let Some(Ok(frame))=frame else {break;};
                match frame {
                    Message::Close(_)=>break,
                    Message::Ping(_)|Message::Pong(_)=>continue,
                    _=>{}
                }
                let Ok(request)=serde_json::from_slice::<Value>(&frame.into_data()) else {break;};
                let request_key=request["requestId"].to_string();
                match request["_tag"].as_str(){
                    Some("Ping")=>if tx.try_send(json!({"_tag":"Pong"})).is_err(){break;},
                    Some("Ack")=>if let Some(call)=calls.get(&request_key){ call.ack.notify_one(); },
                    Some("Interrupt")=>if let Some(call)=calls.remove(&request_key){call.task.abort();},
                    Some("Request")=>{
                        let id=request["id"].clone();
                        let key=id.to_string();
                        if !(id.is_number()||id.is_string()) || key.len()>256 || calls.len()>=256 || calls.contains_key(&key){break;}
                        let Some(method)=request["tag"].as_str().map(String::from) else{break;};
                        let ack=Arc::new(Notify::new());
                        let stream=Stream{tx:tx.clone(),id,ack:ack.clone()};
                        let host=host.clone();
                        let session=session.clone();
                        let map_key=key.clone();
                        let task=tasks.spawn(async move{
                            let task_id=tokio::task::id();
                            let payload=&request["payload"];
                            let scope=if method=="server.updateSettings"{
                                crate::mcp::settings::permission(payload,&session)
                            }else if method=="orchestration.dispatchCommand"&&payload["type"]=="checkpoint.rollback"&&payload["restoreFiles"]!=false&&!session.permits("filesystem:write"){
                                "projects.writeFile"
                            }else if method=="projects.mutate" && payload.get("scripts").is_some() && !session.permits("terminal:operate"){
                                "terminal.write"
                            }else if method=="assets.createUrl" && payload["resource"]["_tag"]!="attachment"{
                                "projects.readFile"
                            }else{&method};
                            let response=match session.authorize(scope){
                                Ok(())=>match dispatch(host,&method,payload,&stream,&session).await{
                                    Ok(value)=>json!({"_tag":"Success","value":value}),
                                    Err(error)=>{
                                        if std::env::var_os("T3_TRACE_RPC").is_some(){eprintln!("RPC failed {method}");}
                                        failure(&method,payload,&error)
                                    },
                                },
                                Err(error)=>json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":error}]}),
                            };
                            if !flag(&request,"isNotification"){
                                let _=stream.tx.send(json!({"_tag":"Exit","requestId":stream.id,"exit":response})).await;
                            }
                            (map_key,task_id)
                        });
                        calls.insert(key,Call{task,ack});
                    }
                    _=>break,
                }
            }
        }
    }
    tasks.shutdown().await;
    let _ = sink.close().await;
}

fn failure(method: &str, input: &Value, error: &anyhow::Error) -> Value {
    if method == "guestShare.create" {
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":crate::guest::failure(error)}]});
    }
    if method.starts_with("cloud.") {
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":crate::cloud::relay_failure(error)}]});
    }
    if method.starts_with("device.") || method == "subscribeDeviceState" {
        let error = crate::device::failure(method, input, error);
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":error}]});
    }
    if method.starts_with("preview.") {
        let error = crate::preview::failure(method, input, error);
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":error}]});
    }
    if method.starts_with("peerLinks.") || method.starts_with("threadHandoff.") {
        let body = crate::peer::failure(method, error);
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":body}]});
    }
    let message = error.to_string();
    let tag = match method {
        "secrets.answerRequest" => {
            return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{"_tag":"SecretRequestError","reason":if message.contains("closed"){"agent_stopped"}else if message.contains("1Password"){"reference_unreadable"}else{"store_failed"}}}]});
        }
        "agentFeedback.answerRequest" => {
            return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{"_tag":"AgentFeedbackRequestError","reason":if message.contains("closed"){"already_answered"}else{"record_failed"}}}]});
        }
        _ if method.contains("AcpRegistry") => "AcpRegistryOperationError",
        "tools.list" | "tools.agentMcpServers" => "AgentToolsListError",
        s if s.starts_with("issues.") => "IssueOperationError",
        s if s.starts_with("issueTrackers.") => "IssueTrackerConnectionError",
        s if s.starts_with("pullRequests.") => "PullRequestOperationError",
        s if s.starts_with("sourceControl.signIn") => "SourceControlSignInError",
        s if s.starts_with("projectClone.") || s.starts_with("sourceControl.") => {
            "SourceControlRepositoryError"
        }
        s if s.starts_with("scheduledTasks.") => "ScheduledTaskError",
        s if s.starts_with("workflows.") => "WorkflowRequestError",
        "assets.createUrl" => match input["resource"]["_tag"].as_str() {
            Some("project-favicon") => "AssetProjectFaviconNotFoundError",
            Some("attachment") => "AssetAttachmentNotFoundError",
            _ => "AssetWorkspaceAssetNotFoundError",
        },
        "projects.readFile" => "ProjectReadFileError",
        "projects.writeFile" => "ProjectWriteFileError",
        "projects.listEntries" | "projects.listIgnoredFiles" => "ProjectListEntriesError",
        "projects.searchEntries" => "ProjectSearchEntriesError",
        "projects.searchContents" => "ProjectSearchContentsError",
        "mcpGateway.signIn.start"
        | "mcpGateway.signIn.complete"
        | "mcpGateway.signOut"
        | "provider.mcpSignIn.start"
        | "provider.mcpSignIn.complete" => "ProviderMcpSignInError",
        _ if method.starts_with("provider.auth.")
            || method.starts_with("provider.install.")
            || method.starts_with("provider.chatgpt.") =>
        {
            "ProviderSetupError"
        }
        _ if method.starts_with("mcpApps.") => "McpAppRequestError",
        "agentSessions.import" if message == "changed-project" => {
            "AgentSessionImportProjectChangedError"
        }
        "agentSessions.import" if message == "missing-project" => {
            "AgentSessionImportProjectNotFoundError"
        }
        "agentSessions.scan" | "agentSessions.import" => "AgentSessionScanError",
        "provider.uploadFeedback" => "ProviderUploadFeedbackError",
        "provider.consumeResetCredit" if input["sourceId"].is_string() => "UsageLimitSourceError",
        "provider.consumeResetCredit" | "server.refreshProviders" => "ProviderSetupError",
        "server.updateSettings"
        | "server.getSettings"
        | "server.getConfig"
        | "subscribeServerConfig" => "ServerSettingsError",
        "server.upsertKeybinding" | "server.removeKeybinding" => "KeybindingsConfigParseError",
        "server.prepareTriage" => "ServerPrepareTriageError",
        "server.getNpmRelease" => "ServerNpmReleaseError",
        "server.updateServer"
        | "server.updateServerWithProgress"
        | "server.commitDesktopUpdate" => "ServerSelfUpdateError",
        "server.updateProvider" => "ServerProviderUpdateError",
        "server.listTextGeneratorModels" => "TextGeneratorError",
        "projects.mutate" => "ProjectMutationError",
        "filesystem.browse" => "FilesystemBrowseError",
        "orchestration.dispatchCommand" => "OrchestrationV2DispatchCommandError",
        "orchestration.launchThread" => "OrchestrationV2ThreadLaunchError",
        "orchestration.stopWorkflow" => "OrchestrationV2StopWorkflowError",
        "orchestration.getWorkflowScript" => "OrchestrationGetWorkflowScriptError",
        "orchestration.getThreadProjection" | "orchestration.subscribeThread" => {
            "OrchestrationV2GetThreadProjectionError"
        }
        _ if method.starts_with("git.")
            || method.starts_with("review.")
            || method.starts_with("vcs.")
            || method.starts_with("subscribeVcs") =>
        {
            "GitCommandError"
        }
        _ if method.starts_with("terminal.") => match message.as_str() {
            "Process changed" => "TerminalProcessChangedError",
            "Terminal stopped" => "TerminalNotRunningError",
            _ if input["cwd"].is_string() => "TerminalCwdStatError",
            _ => "TerminalSessionLookupError",
        },
        _ => return json!({"_tag":"Failure","cause":[{"_tag":"Die","defect":message}]}),
    };
    let mut body = json!({"_tag":tag,"message":message});
    for key in [
        "threadId",
        "projectId",
        "commandId",
        "cwd",
        "relativePath",
        "terminalId",
    ] {
        if let Some(v) = input[key].as_str() {
            body[key] = json!(v);
        }
    }
    if method == "orchestration.stopWorkflow" {
        body["subagentId"] = input["subagentId"].clone();
        body["reason"] = json!(match message.as_str() {
            "not-running" | "unsupported" | "unavailable" => &message,
            _ => "stop-failed",
        });
    }
    if method == "orchestration.getWorkflowScript" {
        body["scriptPath"] = input["scriptPath"].clone();
        body["reason"] = json!(match message.as_str() {
            "invalid-path"
            | "root-unavailable"
            | "not-found"
            | "outside-root"
            | "not-js"
            | "not-regular-file"
            | "changed-during-read" => &message,
            _ => "read-failed",
        });
    }
    if tag == "AcpRegistryOperationError" {
        body["reason"] = json!(crate::setup::acp::reason(method, error));
    }
    if tag == "McpAppRequestError" {
        body["reason"] = json!(match message.as_str() {
            "not-an-app"
            | "provider-unsupported"
            | "session-stopped"
            | "tool-not-callable"
            | "unsupported-content" => &message,
            _ => "request-failed",
        });
    }
    if tag == "ServerSettingsError" {
        body["settingsPath"] = json!("t3-code.sqlite");
        body["operation"] = json!(if method == "server.updateSettings" {
            "normalize"
        } else {
            "read-file"
        });
        body["cause"] = json!(message);
    }
    if tag == "KeybindingsConfigParseError" {
        body["configPath"] = json!("keybindings.json");
        body["detail"] = json!(message);
    }
    if tag == "UsageLimitSourceError" {
        body["detail"] = json!(message);
    }
    if tag == "ServerProviderUpdateError" {
        body["provider"] = input["provider"].clone();
        body["reason"] = json!(message);
    }
    if tag == "ProviderSetupError" {
        body["instanceId"] = json!(input["instanceId"].as_str().unwrap_or("codex"));
        body["operation"] = json!(method.rsplit('.').next());
        body["detail"] = json!(message);
    }
    if tag == "ProviderMcpSignInError" {
        body["server"] = input["server"].clone();
        body["detail"] = json!(message);
    }
    if tag == "TextGeneratorError" {
        body["detail"] = json!(message);
    }
    if tag == "AgentSessionScanError" {
        body["operation"] = json!("read-projects");
        body["cause"] = json!(message);
    }
    if matches!(tag, "ServerNpmReleaseError" | "ServerSelfUpdateError") {
        body["reason"] = json!(message);
    }
    if method == "assets.createUrl" {
        body["resource"] = input["resource"].clone();
    }
    if tag == "OrchestrationV2DispatchCommandError" {
        body["commandType"] = input["type"].clone();
    }
    if tag == "TerminalCwdStatError" {
        body["cause"] = json!(message);
    }
    if tag.starts_with("Issue") || tag == "PullRequestOperationError" {
        body["operation"] = json!(method);
        body["detail"] = body["message"].clone();
        if tag == "IssueTrackerConnectionError" {
            body["tracker"] = json!(
                input["tracker"]
                    .as_str()
                    .or_else(|| input["binding"]["tracker"].as_str())
                    .unwrap_or("unknown")
            );
            body["reason"] = json!("failed");
        } else if message.contains("HTTP 404") {
            body["reason"] = json!("not-found");
        }
    }
    if tag.starts_with("SourceControl") {
        body["provider"] = json!(input["provider"].as_str().unwrap_or("git"));
        body["operation"] = json!(method);
        body["host"] = input["host"].clone();
        body["detail"] = body["message"].clone();
        body["reason"] = json!(match message.as_str() {
            "Sign-in cancelled" => "cancelled",
            "Sign-in expired" => "expired",
            "Sign-in denied" => "denied",
            "Start sign-in first" => "not-started",
            _ => "failed",
        });
    }
    if tag == "GitCommandError" {
        body["operation"] = json!(method);
        body["command"] = json!("git");
        body["detail"] = json!(message);
    }
    json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":body}]})
}

async fn blocking(host: &Shared, method: &str, input: &Value) -> Result<Value> {
    let (host, method, input) = (host.clone(), method.to_string(), input.clone());
    tokio::task::spawn_blocking(move || host.request(&method, &input)).await?
}

async fn dispatch(
    host: Shared,
    method: &str,
    input: &Value,
    stream: &Stream,
    session: &Session,
) -> Result<Value> {
    match method {
        "cloud.getRelayClientStatus" | "cloud.installRelayClient" => {
            return crate::cloud::relay_request(&host, method, Some(stream)).await;
        }
        m if m.starts_with("peerLinks.") || m.starts_with("threadHandoff.") => {
            return crate::peer::request(&host, method, input, Some(session), Some(stream)).await;
        }
        "server.checkOtlpEndpoint" => {
            return Ok(crate::diagnostics::telemetry::check(&host, input).await);
        }
        "server.updateServer"
        | "server.updateServerWithProgress"
        | "server.commitDesktopUpdate" => {
            return crate::diagnostics::distribution::request(
                &host,
                method,
                input,
                &session.id,
                Some(stream),
            )
            .await;
        }
        "server.getNpmRelease" => return crate::diagnostics::update::release(&host, input).await,
        "git.runStackedAction" => {
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            let args = input.clone();
            let job = tokio::task::spawn_blocking(move || {
                host.git_action(&args, |event| {
                    tx.blocking_send(event)
                        .map_err(|_| anyhow::anyhow!("Git action interrupted"))
                })
            });
            let mut failed = false;
            while let Some(event) = rx.recv().await {
                failed |= event["kind"] == "action_failed";
                stream.one(event).await?;
            }
            let outcome = job.await?;
            if !failed {
                outcome?;
            }
            return Ok(Value::Null);
        }
        "orchestration.searchThreadStream" => {
            stream.one(blocking(&host, method, input).await?).await?;
            return Ok(Value::Null);
        }
        "subscribeServerConfig"
        | "orchestration.subscribeShell"
        | "orchestration.subscribeThread"
        | "orchestration.subscribeCommandOutput" => {
            let mut changes = if method == "subscribeServerConfig" {
                host.database.config_changes.subscribe()
            } else {
                host.database.changes.subscribe()
            };
            let mut marker = flag(input, "requestCompletionMarker");
            loop {
                changes.borrow_and_update();
                let result = blocking(&host, method, input).await?;
                let done =
                    method == "orchestration.subscribeCommandOutput" && !flag(&result, "running");
                if marker {
                    let mut synchronized = json!({"kind":"synchronized"});
                    if method == "orchestration.subscribeShell" {
                        synchronized["throughSequence"] =
                            result["snapshot"]["snapshotSequence"].clone();
                    }
                    stream.chunk(vec![result, synchronized]).await?;
                    marker = false;
                } else {
                    stream.one(result).await?;
                }
                if done {
                    return Ok(Value::Null);
                }
                changes.changed().await?;
            }
        }
        "subscribeResourceTelemetry" => {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                stream.one(blocking(&host, method, input).await?).await?;
            }
        }
        "subscribeVcsStatus" | "subscribeVcsBranch" => {
            let mut previous = Value::Null;
            loop {
                let status = blocking(&host, method, input).await?;
                if previous != status {
                    stream.one(status.clone()).await?;
                    previous = status;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
        "subscribeServerLifecycle" => stream.chunk(host.lifecycle()).await?,
        "subscribeTerminalMetadata" | "terminal.attach" | "terminal.observe" => {
            return crate::terminal::events(host, method, input, stream).await;
        }
        "pullRequests.subscribeRefreshes"
        | "pullRequests.subscribeLinkedThreadRefreshes"
        | "server.getDatabaseStorage"
        | "server.getStorageCleanupReport"
        | "scheduledTasks.subscribe"
        | "workflows.subscribe"
        | "workflows.counts" => {
            let mut documents = host.database.record_changes.subscribe();
            let mut updates = host.database.changes.subscribe();
            let mut last = None;
            loop {
                documents.borrow_and_update();
                updates.borrow_and_update();
                let state = blocking(&host, method, input).await?;
                if last.as_ref() != Some(&state) {
                    stream.one(state.clone()).await?;
                    last = Some(state);
                }
                tokio::select! {
                    changed=documents.changed()=>changed?,
                    changed=updates.changed(),if method!="server.getStorageCleanupReport"=>changed?,
                    _=tokio::time::sleep(Duration::from_secs(30))=>{}
                }
            }
        }
        "subscribeWorktreeSetup" | "subscribeProjectClones" => {
            let mut changes = host.database.record_changes.subscribe();
            let mut last = None;
            loop {
                changes.borrow_and_update();
                let snapshot = blocking(&host, method, input).await?;
                if last.as_ref() != Some(&snapshot) {
                    stream.one(snapshot.clone()).await?;
                    last = Some(snapshot);
                }
                changes.changed().await?;
            }
        }
        "orchestration.subscribePromptSuggestion" => {
            host.suggestions
                .stream(&host, required(input, "threadId")?, stream)
                .await?
        }
        "server.refreshProviders" | "provider.uploadFeedback" | "provider.consumeResetCredit" => {
            return crate::setup::operations::request(
                &host,
                method,
                input,
                session.permits("providers:manage"),
            )
            .await;
        }
        _ if method.contains("AcpRegistry") => {
            return crate::setup::acp::request(&host, method, input, &session.id).await;
        }
        "provider.chatgpt.handoff.subscribe" => {
            return crate::setup::chatgpt::handoff(input, stream).await;
        }
        "server.updateProvider" => {
            return crate::setup::update_provider(&host, input, &session.id).await;
        }
        _ if method.starts_with("provider.auth.")
            || method.starts_with("provider.install.")
            || method.starts_with("provider.chatgpt.") =>
        {
            if matches!(method, "provider.auth.start" | "provider.auth.subscribe") {
                crate::setup::acp::discover(&host, input).await?;
            }
            let run = || {
                let (host, method, input, owner) = (
                    host.clone(),
                    method.to_owned(),
                    input.clone(),
                    session.id.clone(),
                );
                tokio::task::spawn_blocking(move || host.provider_setup(&method, &input, &owner))
            };
            if !method.ends_with(".subscribe") {
                return run().await?;
            }
            let mut wake = host.setup.changes.subscribe();
            let mut previous = Value::Null;
            loop {
                let snapshot = run().await??;
                if snapshot != previous {
                    stream.one(snapshot.clone()).await?;
                    previous = snapshot;
                }
                wake.changed().await?;
            }
        }
        "subscribeAuthAccess" => {
            let mut changed = host.auth.changes.subscribe();
            let mut previous = Value::Null;
            loop {
                changed.borrow_and_update();
                let mut snapshot = host.auth.snapshot(Some(&session.id))?;
                if snapshot["payload"] != previous {
                    previous = snapshot["payload"].clone();
                    stream.one(snapshot.take()).await?;
                }
                let _ = tokio::time::timeout(Duration::from_secs(15), changed.changed()).await;
            }
        }
        m if m.starts_with("device.") || m == "subscribeDeviceState" => {
            if input["updateTool"].is_string() {
                anyhow::ensure!(session.permits("settings:write"), "Administrator required");
            }
            return crate::device::request(&host, m, input, Some(stream)).await;
        }
        m if m.starts_with("preview.")
            || matches!(
                m,
                "subscribePreviewEvents"
                    | "subscribeHtmlPreviewTheme"
                    | "subscribeDiscoveredLocalServers"
            ) =>
        {
            return crate::preview::request(&host, m, input, Some(stream)).await;
        }
        _ => return blocking(&host, method, input).await,
    }
    std::future::pending().await
}

impl Host {
    pub(crate) fn request(&self, method: &str, input: &Value) -> Result<Value> {
        let started = std::time::Instant::now();
        let result = self.handle_request(method, input);
        if crate::WIRE["scopes"].get(method).is_some() {
            self.diagnostics.span(method, started, result.is_err());
        }
        result
    }

    fn handle_request(&self, method: &str, input: &Value) -> Result<Value> {
        let db = &self.database;
        match method {
            "guestShare.create" => crate::guest::create(self, input),
            _ if method.starts_with("scheduledTasks.") => self.schedule_api(method, input),
            _ if method.starts_with("workflows.") => self.workflow_api(method, input),
            _ if method.starts_with("terminal.") => self.terminal_request(method, input),
            "assets.createUrl"
            | "assets.persistChatAttachments"
            | "attachments.createUploadUrl"
            | "attachments.delete" => self.assets(method, input),
            "server.discoverSourceControl" | "subscribeProjectClones" => {
                self.forge_api(method, input)
            }
            s if s.starts_with("sourceControl.")
                || s.starts_with("projectClone.")
                || s.starts_with("issues.")
                || s.starts_with("issueTrackers.")
                || s.starts_with("pullRequests.") =>
            {
                self.forge_api(method, input)
            }
            "server.prepareTriage" => self.prepare_triage(input),
            "server.probe" => Ok(json!({"serverTime":now()})),
            "server.upsertKeybinding" | "server.removeKeybinding" => self.keybinding(method, input),
            "shell.openInEditor" => self.open_editor(input),
            "server.listTextGeneratorModels" => self.list_generators(input),
            "server.getConfig" => self.config(),
            "subscribeServerConfig" => {
                Ok(json!({"version":1,"type":"snapshot","config":self.config()?}))
            }
            "server.getSettings" => db.settings(),
            "server.updateSettings" => self.update_config(input),
            "server.getProviderRuntimeModeLimits" => self.mode_limits(input),
            "server.reportClientActivity"
            | "server.getStorageCleanupReport"
            | "server.runStorageCleanup"
            | "server.getHostResources"
            | "server.getProcessDiagnostics"
            | "server.getResourceTelemetryHistory"
            | "server.getProcessResourceHistory"
            | "server.getDatabaseStorage"
            | "server.reclaimDatabaseSpace"
            | "server.getTraceDiagnostics"
            | "server.getUsageSummary"
            | "server.refreshUsageRates"
            | "server.retryResourceTelemetry"
            | "server.signalProcess"
            | "subscribeResourceTelemetry" => self.diagnostics(method, input),
            "secrets.answerRequest" => self.answer_secret(input),
            "agentFeedback.answerRequest" => self.answer_feedback(input),
            "server.checkSecretSource" => Ok(
                match crate::secrets::source::resolve(self, &input["source"]) {
                    Ok(_) => json!({"_tag":"Resolved"}),
                    Err(e) => json!({"_tag":"Failed","detail":e.to_string()}),
                },
            ),
            _ if method.starts_with("provider.auth.")
                || method.starts_with("provider.install.")
                || method.starts_with("provider.chatgpt.") =>
            {
                self.provider_setup(method, input, "desktop")
            }
            "mcpGateway.servers"
            | "mcpGateway.serverIcons"
            | "mcpGateway.signIn.start"
            | "mcpGateway.signIn.complete"
            | "mcpGateway.signOut"
            | "provider.mcpSignIn.start"
            | "provider.mcpSignIn.complete" => self.gateway_api(method, input),
            "mcpApps.callTool"
            | "mcpApps.readResource"
            | "mcpApps.toolInfo"
            | "mcpApps.updateModelContext" => self.app_api(method, input),
            "agentSessions.scan" | "agentSessions.import" => self.sessions_api(method, input),
            "tools.list" => self.agent_tools(input),
            "tools.agentMcpServers" => crate::mcp::discovery::servers(),
            "projects.mutate" => db.project_command(&self.roots, input),
            "projects.ensureScratch"
            | "projects.createNew"
            | "projects.createFromThread"
            | "threads.moveWorkspace"
            | "workspace.listFolders"
            | "workspace.scanFolders"
            | "workspace.layoutCommands"
            | "workspace.approveLayoutCommands"
            | "workspace.taskFolder"
            | "workspace.addTaskFolderRepository" => self.workspace(method, input),
            "worktreeSetup.cancel" | "subscribeWorktreeSetup" => self.setup_request(method, input),
            "projects.listEntries"
            | "projects.listIgnoredFiles"
            | "projects.readFile"
            | "projects.writeFile"
            | "projects.searchContents"
            | "projects.searchEntries"
            | "filesystem.browse"
            | "filesystem.getMetadata" => self.roots.request(method, input),
            "orchestration.subscribeShell" => {
                Ok(json!({"kind":"snapshot","snapshot":db.app_shell(false)?}))
            }
            "orchestration.dispatchCommand" | "orchestration.launchThread" => {
                self.command(method, input)
            }
            "orchestration.getTurnDiff" | "orchestration.getFullThreadDiff" => {
                self.turn_diff(input)
            }
            "orchestration.stopWorkflow" => self.stop_workflow(input),
            "orchestration.getWorkflowScript" => self.workflow_script(input),
            "orchestration.getArchivedShellSnapshot" => db.app_shell(true),
            "orchestration.getThreadProjection" => {
                Ok(db.detail(required(input, "threadId")?)?["projection"].take())
            }
            "orchestration.subscribeThread" if flag(input, "acceptBoundedSnapshot") => {
                db.bounded(required(input, "threadId")?)
            }
            "orchestration.subscribeThread" => db.detail(required(input, "threadId")?),
            "orchestration.getThreadTitles"
            | "orchestration.getThreadLinkMetadata"
            | "orchestration.getWorktreeThreadIds"
            | "orchestration.getThreadFamily"
            | "orchestration.getOlderSettledThreads" => db.query_shell(method, input),
            "orchestration.getTurnItem"
            | "orchestration.searchThread"
            | "orchestration.searchThreadStream"
            | "orchestration.getNativeChildWork"
            | "orchestration.subscribeCommandOutput" => db.query_thread(method, input),
            "orchestration.searchThreads" => db.search_listed_threads(input),
            "orchestration.forceStopThread" => {
                let stop = if input["runId"].is_string() {
                    "run.interrupt"
                } else {
                    "thread.stop"
                };
                self.command(
                    "orchestration.dispatchCommand",
                    &json!({"type":stop,"commandId":crate::id(),
                    "threadId":input["threadId"],"runId":input["runId"],"holdQueue":true}),
                )?;
                Ok(json!({"outcome":"releasing","sharedWithThreadIds":[]}))
            }
            "git.runStackedAction" => self.git_action(input, |_| Ok(())),
            "git.resolvePullRequest" | "git.preparePullRequestThread" => {
                self.pr_thread(method, input)
            }
            _ if method.starts_with("vcs.")
                || method.starts_with("review.")
                || method.starts_with("subscribeVcs") =>
            {
                git::request(&self.roots, &self.state, method, input)
            }
            _ => bail!("This T3 Code host does not support {method}"),
        }
    }
}

#[cfg(test)]
pub(crate) async fn first_test_chunk(
    host: Shared,
    session: &Session,
    method: &str,
    input: Value,
) -> Result<Value> {
    session
        .authorize(method)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let (tx, mut rx) = mpsc::channel(1);
    let stream = Stream {
        tx,
        id: json!(1),
        ack: Default::default(),
    };
    tokio::select! {
        result = dispatch(host, method, &input, &stream, session) => {
            result?;
            bail!("Subscription ended before its first chunk")
        }
        Some(frame) = rx.recv() => {
            assert_eq!(frame["_tag"], "Chunk");
            Ok(frame["values"][0].clone())
        }
    }
}
