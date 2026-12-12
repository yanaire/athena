use super::*;
use crate::config::providers;
pub(super) mod delegated;

fn task_view(t: &Value) -> Value {
    let mut out = pick(
        t,
        &[
            "title",
            "prompt",
            "enabled",
            "projectId",
            "schedule",
            "nextRunAt",
            "lastRunStatus",
            "lastRunAt",
            "createdAt",
            "updatedAt",
        ],
    );
    out["scheduledTaskId"] = t["id"].clone();
    out["boundThreadId"] = t["threadId"].clone();
    out["freshSession"] = json!(t["threadMode"] == "fresh_session");
    out
}
impl Call<'_> {
    fn capabilities(&self) -> Result<Value> {
        let mut providers = Vec::new();
        let term = s(self.input, "search").to_lowercase();
        for entry in self
            .host
            .providers()?
            .iter()
            .filter(|v| flag(v, "enabled") && flag(v, "installed"))
        {
            let mut models = rows(entry, "models")
                .iter()
                .filter(|v| {
                    term.is_empty()
                        || ["slug", "name"]
                            .iter()
                            .any(|k| s(v, k).to_lowercase().contains(&term))
                })
                .map(|model| json!({"id":model["slug"],"label":model["name"]}))
                .collect::<Vec<_>>();
            let total = models.len();
            models.truncate(if term.is_empty() { 10 } else { 60 });
            let modes = rows(entry, "supportedRuntimeModes")
                .iter()
                .filter(|v| rank(v.as_str().unwrap_or_default()).is_ok_and(|n| n <= self.ceiling))
                .collect::<Vec<_>>();
            providers.push(json!({"providerInstanceId":entry["instanceId"],"driverKind":entry["driver"],"displayName":entry["displayName"],
                "runtimeModes":modes,"models":models,"omittedModels":total-models.len(),
                "canRunChildTask":!modes.is_empty(),"canRunCrossProviderChildTask":!modes.is_empty(),"constraints":[]}));
        }
        Ok(
            json!({"parentThreadId":self.turn.thread,"inheritedProviderInstanceId":self.turn.provider,"inheritedModel":self.turn.model,
            "runtimeMode":self.turn.mode,"interactionMode":self.turn.interaction,"providers":providers,
            "features":{"appOwnedSubagents":true,"asyncPolling":true,"cancellation":true,"batchThreadCreation":true,"threadManagement":true,
                "incrementalThreadRead":true,"scheduledTasks":true,"maxBatchThreads":20}}),
        )
    }
    fn selection(&self, row: &Value) -> Result<Value> {
        let target = &row["target"];
        if let Some(env) = target["environmentId"].as_str() {
            ensure!(env == self.host.database.environment, "Unknown environment");
        }
        let wanted = &row["modelSelection"];
        let mut selection = if wanted.is_object() {
            wanted.clone()
        } else {
            self.turn.selection.clone()
        };
        let configured = self.host.database.settings()?;
        let explicit = target["providerInstanceId"]
            .as_str()
            .or(target["driverKind"].as_str())
            .or_else(|| wanted["instanceId"].as_str())
            .or_else(|| wanted["provider"].as_str());
        let instance = explicit.unwrap_or(&self.turn.provider);
        let driver = providers::driver(&configured, instance)?;
        if let Some(kind) = target["driverKind"].as_str() {
            ensure!(kind == driver, "Driver does not match provider instance");
        }
        selection["instanceId"] = json!(instance);
        if instance != self.turn.provider && !wanted.is_object() {
            let providers = self.host.providers()?;
            let item = providers
                .iter()
                .find(|p| p["instanceId"] == instance)
                .context("Provider unavailable")?;
            selection = json!({"instanceId":instance,"model":item["models"][0]["slug"]});
        }
        if let Some(model) = target.get("model") {
            selection["model"] = model.clone();
        }
        if let Some(options) = target.get("options") {
            selection["options"] = if options == &json!({}) {
                json!({})
            } else {
                merged(selection["options"].clone(), options.clone())
            };
        }
        required(&selection, "model")?;
        Ok(selection)
    }
    fn launch(&self, row: &Value, index: usize, delegate: bool) -> Result<Value> {
        let host = self.host;
        let id = derived_id(&self.key, &format!("thread-{index}"));
        let command = derived_id(&self.key, &format!("launch-{index}"));
        let task = derived_id(&self.key, &format!("task-{index}"));
        let input = json!({"commandId":command,"parent":self.turn.thread,"request":row,"delegate":delegate});
        let selection = self.selection(row)?;
        let mode = row["runtimeMode"]
            .as_str()
            .filter(|s| *s != "inherit")
            .unwrap_or(&self.turn.mode);
        let interaction = row["interactionMode"]
            .as_str()
            .filter(|s| *s != "inherit")
            .unwrap_or(&self.turn.interaction);
        self.limits(mode, interaction)?;
        let scratch = if flag(row, "scratch") {
            host.workspace("projects.ensureScratch", &json!({}))?
        } else {
            Value::Null
        };
        let project = scratch["projectId"]
            .as_str()
            .or(row["target"]["projectId"].as_str())
            .or(row["projectId"].as_str())
            .or(self.caller["projectId"].as_str())
            .context("No project selected")?;
        if project != self.caller["projectId"]
            && !flag(row, "scratch")
            && self.turn.external.is_none()
        {
            self.full()?;
        }
        let prompt = ["task", "prompt", "message"]
            .iter()
            .find_map(|k| row[k].as_str())
            .unwrap_or("");
        let title = row["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                prompt
                    .lines()
                    .find(|s| !s.trim().is_empty())
                    .unwrap_or("New thread")
            })
            .chars()
            .take(200)
            .collect::<String>();
        let mut strategy = row
            .get("workspaceStrategy")
            .cloned()
            .unwrap_or_else(|| json!({"type":"root"}));
        if delegate && row["isolation"] == "worktree" {
            let repo = crate::git::Repo::new(&self.turn.cwd);
            strategy = json!({"type":"worktree","baseRef":repo.commit("HEAD")?,"startFromOrigin":false,"runSetupScript":false});
        } else if delegate
            && self.caller["worktreePath"].is_string()
            && self.caller["projectId"] == project
        {
            strategy = json!({"type":"existing_worktree","worktreePath":self.caller["worktreePath"],"branch":self.caller["branch"]});
        }
        let mut fields = json!({"title":title,"modelSelection":selection,"interactionMode":interaction,"runtimeMode":mode,"createdBy":"agent",
            "creationSource":"mcp","branch":strategy["branch"]});
        if delegate && self.caller["toolOverrides"].is_object() {
            fields["toolOverrides"] = self.caller["toolOverrides"].clone();
        }
        if strategy["type"] == "existing_worktree" {
            fields["worktreePath"] = json!(required(&strategy, "worktreePath")?);
        }
        if flag(row, "scratch") {
            let path = host.state.join("scratch").join(&id);
            std::fs::create_dir_all(&path)?;
            fields["worktreePath"] = json!(path);
        }
        let result=host.database.command(self.name,&input,|db,_|{
            let mut parent=if self.turn.external.is_none(){
                let p=Projection::load(db,&self.turn.thread)?;
                ensure!(p.row("runs",&self.turn.run)?["completedAt"].is_null(),"Caller has stopped");
                Some(p)
            }else{
                ensure!(!delegate&&self.turn.external.as_ref().is_some_and(|s|s.permits("orchestration:operate")),"External caller cannot delegate");
                None
            };
            self.limits(mode,interaction)?;
            let driver=providers::driver(&providers::stored(db)?,required(&selection,"instanceId")?)?;
            ensure!(providers::modes(&driver).contains(&mode),"Unsupported runtime mode for selected provider");
            let mut p=Projection::new(&id,project,&fields)?;
            if let Some(origin)=self.caller.get("linkOrigin").filter(|v|v["adopted"]!=true){p.0["thread"]["linkOrigin"]=origin.clone();}
            if row["delegatedFrom"].is_object(){
                let sender=&self.turn.intent["sender"];
                ensure!(self.turn.external.as_ref().is_some_and(|s|s.peer())&&sender["environmentId"].is_string()
                    &&sender["environmentId"]==row["delegatedFrom"]["environmentId"]&&sender["threadId"]==row["delegatedFrom"]["threadId"],
                    "Remote delegation requires matching sender");
                p.0["thread"]["delegatedFrom"]=sender.clone();
            }
            let root=host.project_root(&crate::db::project(db,project)?)?;
            let cwd=host.thread_cwd(db,&p)?;
            if !cwd.starts_with(&root)&&cwd!=self.turn.cwd{self.full()?;}
            if delegate{
                delegated::lineage(db,parent.as_ref().context("No parent")?,&mut p)?;
            }
            p.insert(db)?;
            let mut run=None;
            if !prompt.is_empty()||!rows(row,"attachments").is_empty(){
                let mut message=json!({"text":prompt,"attachments":rows(row,"attachments"),"messageId":derived_id(&self.key,&format!("message-{index}")),
                    "createdBy":"agent","creationSource":"mcp","senderThreadId":self.turn.thread,"outputSchema":row["outputSchema"]});
                if self.turn.external.is_some(){message.as_object_mut().unwrap().remove("senderThreadId");
                    if let Some(sender)=self.turn.intent.get("sender"){message["linkedSender"]=sender.clone();}
                }
                run=Some(p.enqueue(db,&message,&strategy)?);
                p.save(db)?;
            }
            if delegate{
                self.attach_child(db,parent.as_mut().context("No parent")?,&p,&task,&driver,prompt)?;
            }
            let last=p.rows("runs").last();
            Ok(json!({"threadId":id,"taskId":task,"link":link(host,&p.0["thread"]),"runId":run,"projectId":project,"modelSelection":selection,
                "status":last.map(|v|&v["status"]),"title":title,"createdBy":"agent","creationSource":"mcp",
                "providerInstanceId":selection["instanceId"],"model":selection["model"]}))
        })?;
        host.jobs.notify_one();
        Ok(result)
    }
    fn schedules(&self) -> Result<Value> {
        let input = self.input;
        let all = self
            .host
            .schedule_api("scheduledTasks.subscribe", &json!({}))?;
        let tasks = rows(&all, "tasks");
        if self.name == "list_scheduled_tasks" {
            let project = self.project_id()?;
            let tasks = tasks
                .iter()
                .filter(|t| {
                    if let Some(key) = input["scheduledTaskId"].as_str() {
                        t["id"] == key
                    } else {
                        t["projectId"] == project
                    }
                })
                .map(task_view)
                .collect::<Vec<_>>();
            return Ok(json!({"tasks":tasks}));
        }
        let key = input["scheduledTaskId"]
            .as_str()
            .or(input["taskId"].as_str());
        if let Some(key) = key {
            self.full()?;
            let method = match self.name {
                "delete_scheduled_task" => Some("scheduledTasks.delete"),
                "run_scheduled_task_now" => Some("scheduledTasks.runNow"),
                _ => None,
            };
            if let Some(method) = method {
                let result = self
                    .host
                    .schedule_api(method, &json!({"id":key,"commandId":self.key}))?;
                return Ok(if self.name == "delete_scheduled_task" {
                    json!({"scheduledTaskId":key})
                } else {
                    json!({"task":task_view(&result["task"]),"threadId":result["task"]["lastThreadId"]})
                });
            }
        }
        self.may_write()?;
        let mut params = if let Some(key) = key {
            let t = tasks
                .iter()
                .find(|v| v["id"] == key)
                .context("Scheduled task not found")?;
            pick(
                t,
                &[
                    "id",
                    "title",
                    "enabled",
                    "schedule",
                    "prompt",
                    "threadId",
                    "threadMode",
                    "workspaceStrategy",
                    "modelSelection",
                    "runtimeMode",
                    "interactionMode",
                    "projectId",
                ],
            )
        } else {
            let prompt = required(input, "prompt")?;
            let title = prompt
                .trim()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(96)
                .collect::<String>();
            json!({"projectId":self.project_id()?,"title":title,"enabled":true,"modelSelection":self.turn.selection,"runtimeMode":self.turn.mode,
                "interactionMode":self.turn.interaction,"workspaceStrategy":{"type":"root"},"creationSource":"mcp","createdBy":"agent"})
        };
        params = merged(
            params,
            pick(
                input,
                &["prompt", "title", "schedule", "projectId", "enabled"],
            ),
        );
        params["commandId"] = json!(self.key);
        if flag(input, "bindToCurrentThread") || flag(input, "freshSession") {
            params["threadId"] = json!(self.turn.thread);
            params["threadMode"] = json!(if flag(input, "freshSession") {
                "fresh_session"
            } else {
                "continue"
            });
        }
        let result = self.host.schedule_api("scheduledTasks.upsert", &params)?;
        let mut view = task_view(&result["task"]);
        if key.is_none() && self.full().is_ok() && result["task"]["webhook"]["url"].is_string() {
            view["webhookUrl"] = result["task"]["webhook"]["url"].clone();
        }
        Ok(view)
    }
    fn workflows(&self) -> Result<Value> {
        let action = required(self.input, "action")?;
        if !matches!(action, "list" | "read" | "questions" | "store") {
            self.full()?;
        }
        let method = match action {
            "read" => "get",
            "store" => "storeList",
            "questions" => "list",
            "store_set" => "storeSet",
            "store_delete" => "storeDelete",
            "list" | "start" | "hooks" | "signal" | "resume" | "cancel" | "withdraw" => action,
            _ => bail!("Invalid workflow action"),
        };
        let mut input = self.input.clone();
        if method == "start" {
            input["key"] = self.input["idempotencyKey"].clone();
            input["payload"] = self.input["input"].clone();
        }
        if method == "signal" {
            input["id"] = self.input["signalId"].clone();
        }
        if method == "withdraw" {
            input["name"] = self.input["wait"].clone();
        }
        let result = self
            .host
            .workflow_api(&format!("workflows.{method}"), &input)?;
        if action == "questions" {
            let questions = rows(&result, "questions")
                .iter()
                .filter(|v| input["kind"].is_null() || v["kind"] == input["kind"])
                .collect::<Vec<_>>();
            return Ok(json!({"questions":questions}));
        }
        Ok(if result.is_null() { json!({}) } else { result })
    }
    pub(super) fn tasks(&self) -> Result<Value> {
        match self.name {
            "orchestrator_capabilities" => self.capabilities(),
            "t3_thread_launch" => self.launch(self.input, 0, false),
            "create_threads" => {
                let mut out = Vec::new();
                for (i, row) in rows(self.input, "threads").iter().enumerate() {
                    let mut v = self.launch(row, i, false)?;
                    if v["status"].is_null() {
                        v["status"] = json!("idle");
                    }
                    out.push(v);
                }
                Ok(json!({"threads":out}))
            }
            "delegate_task" => {
                let child = self.launch(self.input, 0, true)?;
                self.child_status(required(&child, "taskId")?)
            }
            "task_status" => self.child_status(required(self.input, "taskId")?),
            "task_cancel" => self.cancel_child(required(self.input, "taskId")?),
            "t3_workflow" => self.workflows(),
            _ => self.schedules(),
        }
    }
}
