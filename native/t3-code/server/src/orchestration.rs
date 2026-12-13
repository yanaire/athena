//! T3 v2 commands commit durable intent before the provider worker runs.
use crate::{
    Host,
    db::{self, Projection},
    flag, id, now, required,
};
use anyhow::{Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

impl Host {
    pub(crate) fn thread_cwd(&self, db: &Connection, projection: &Projection) -> Result<PathBuf> {
        let thread = &projection.0["thread"];
        let project = db::project(db, required(thread, "projectId")?)?;
        let path = thread["worktreePath"]
            .as_str()
            .unwrap_or(required(&project, "workspaceRoot")?);
        let path = self.roots.resolve(Path::new(path))?;
        ensure!(path.is_dir(), "Workspace does not exist");
        Ok(path)
    }

    pub(crate) fn command(&self, method: &str, input: &Value) -> Result<Value> {
        let launching = method == "orchestration.launchThread";
        let kind = if launching {
            "thread.create"
        } else {
            required(input, "type")?
        };
        if kind == "checkpoint.rollback" {
            return self.rewind(input);
        }
        if matches!(kind, "thread.fork" | "thread.merge_back") {
            return self.database.command(method, input, |db, revision| {
                Projection::transfer(db, input, kind == "thread.fork")?;
                Ok(json!({"sequence":revision}))
            });
        }
        let thread = if launching && input["threadId"].is_null() {
            id()
        } else {
            required(input, "threadId")?.to_owned()
        };
        let result=self.database.command(method,input,|db,revision|{
            if matches!(kind,"thread.visit"|"thread.mark-unread"){
                db::visits::visit(db,&thread,input)?;
                return Ok(json!({"sequence":revision}));
            }
            if kind=="thread.create" {
                let project=required(input,"projectId")?;
                let project_row=db::project(db,project)?;
                ensure!(!crate::forge::clones::running(db,project)?,"This project is still cloning");
                self.roots.resolve(Path::new(required(&project_row,"workspaceRoot")?))?;
                let mut fields=input.clone();
                let strategy=&input["workspaceStrategy"];
                if launching {
                    match required(strategy,"type")?{
                        "root"=>fields["branch"]=strategy["branch"].clone(),
                        "existing_worktree"=>{
                            fields["worktreePath"]=strategy["worktreePath"].clone();
                            fields["branch"]=strategy["branch"].clone();
                        }
                        "worktree"=>ensure!(input["initialMessage"].is_object(),"Worktree creation requires an initial turn"),
                        _=>bail!("Unknown workspace strategy"),
                    }
                }
                if project_row["workspaceRoot"]==json!(self.state.join("scratch"))&&fields["worktreePath"].is_null()&&!flag(input,"reuseExistingThread"){
                    let folder=self.state.join("scratch").join(id());
                    std::fs::create_dir(&folder)?;
                    fields["worktreePath"]=json!(folder);
                }
                let existing=if flag(input,"reuseExistingThread"){Projection::load(db,&thread).ok()}else{None};
                let resumed=existing.is_some();
                let mut p=match existing {
                    Some(p)=>{ensure!(p.0["thread"]["projectId"]==project,"Thread belongs to another project");p}
                    None=>{
                        let p=Projection::new(&thread,project,&fields)?;
                        self.thread_cwd(db,&p)?;
                        p.insert(db)?;
                        p
                    }
                };
                if let Some(message)=fields.get_mut("initialMessage").filter(|m|m.is_object()){
                    if launching && !resumed && direct_mobile_launch(input) {
                        message["creationSource"]=json!("mobile");
                    }
                    p.enqueue(db,message,strategy)?;
                    if !resumed{crate::generation::titles::stage(db,&mut p,input,true)?;}
                    p.save(db)?;
                }
                if launching{return Ok(json!({"threadId":thread,"projection":p.0,"resumed":resumed,"sequence":revision}));}
            }else{
                let mut p=Projection::load(db,&thread)?;
                if crate::peer::handoff::read_only(&p.0["thread"]){
                    ensure!(matches!(kind,"thread.archive"|"thread.unarchive"|"thread.pin"|"thread.unpin"|"thread.visit"|"thread.mark-read"|
                        "thread.mark-unread"|"thread.settle"|"thread.unsettle"|"thread.snooze"|"thread.unsnooze"),"This conversation has moved and is read-only.");
                    ensure!(p.0["thread"]["handoff"]["state"]=="departed"||!matches!(kind,"thread.archive"|"thread.unarchive"),"Wait for the move to finish");
                }
                match kind {
                    "message.dispatch"=>{
                        self.thread_cwd(db,&p)?;
                        let mode=&input["dispatchMode"];
                        if matches!(mode["type"].as_str(),Some("steer_active"|"restart_active")){
                            let target=required(mode,"targetRunId")?;
                            let mut queued=input.clone();
                            queued["dispatchMode"]=json!({"type":"queue_after_active"});
                            if mode["type"]=="steer_active"{
                                let reserved=p.enqueue(db,&queued,&serde_json::Value::Null)?;
                                p.reserve_steer(db,&reserved,target,false)?;
                            }else{
                                let row=p.row("runs",target)?;
                                ensure!(matches!(row["status"].as_str(),Some("running"|"waiting")),"No matching active turn");
                                p.close_session(target,"interrupted");
                                p.finish(db,target,"interrupted",None)?;
                                let run=p.enqueue(db,&queued,&serde_json::Value::Null)?;
                                p.queue_command(db,"queued-run.start",&json!({"runId":run}))?;
                            }
                        }else{
                            p.enqueue(db,input,&mode["workspaceStrategy"])?;
                        }
                    }
                    "thread.guest-share.close"=>crate::guest::close(db,&mut p)?,
                    "thread.guest-message.dismiss"=>crate::guest::dismiss(db,&mut p,input)?,
                    "runtime-request.respond"=>p.respond(input)?,
                    "prepared-run.release"|"queued-run.start"|"queued-run.edit"|"queued-run.reorder"|"queued-run.cancel"|"queue.resume"=>p.queue_command(db,kind,input)?,
                    "queued-message.promote-to-steer"=>p.reserve_steer(db,required(input,"queuedRunId")?,required(input,"targetRunId")?,true)?,
                    "subagent.stop"=>{
                        let key=required(input,"subagentId")?;
                        let run=required(input,"runId")?;
                        let task=p.row("subagents",key)?;
                        ensure!(task["runId"]==run,"Subagent belongs to a different run");
                        if task["origin"]=="provider_native"{p.stop_provider_task(db,key,false)?;}
                        else{crate::mcp::stop_tasks(db,&mut p,Some((run,key)))?;}
                    }
                    "thread.stop"|"run.interrupt"|"prepared-run.fail"=>{
                        let stop=kind=="thread.stop";
                        let hold=stop||flag(input,"holdQueue");
                        if hold&&input["stopDelegatedTasks"]!=false{crate::mcp::stop_tasks(db,&mut p,None)?;}
                        let targets=p.rows("runs").iter().filter(|r|r["completedAt"].is_null() &&
                            (if stop{r["status"]!="queued"}else{r["id"]==input["runId"]})).filter_map(|r|r["id"].as_str().map(String::from)).collect::<Vec<_>>();
                        ensure!(kind=="thread.stop" || !targets.is_empty(),"No matching active turn");
                        for run in targets{
                            let status=if kind=="prepared-run.fail"{"failed"}else{"interrupted"};
                            p.close_session(&run,status);
                            p.finish(db,&run,status,input["failure"]["message"].as_str())?;
                        }
                        if stop{
                            crate::peer::cancel_pending(&mut p)?;
                            crate::peer::handoff::close_cards(&mut p,None,None)?;
                            if p.0["thread"]["handoff"]["state"]=="pending"{
                                p.0["thread"].as_object_mut().unwrap().remove("handoff");
                                db::records::delete(db,"moves",&thread)?;
                            }
                        }
                        if hold{p.hold_queue(db)?;}
                    }
                    "provider-session.detach"=>{
                        ensure!(!p.rows("runs").iter().any(|r|r["completedAt"].is_null()),"Stop the active turn first");
                        db.execute("DELETE FROM native_sessions WHERE thread=?",[&thread])?;
                        p.0["thread"]["activeProviderThreadId"]=Value::Null;
                    }
                    "thread.model-selection.set"|"provider.switch"=>{
                        let instance=required(&input["modelSelection"],"instanceId")?;
                        let settings=crate::config::providers::stored(db)?;
                        let driver=crate::config::providers::driver(&settings,instance)?;
                        let modes=crate::config::providers::modes(&driver);
                        if !modes.contains(&required(&p.0["thread"],"runtimeMode")?){
                            p.0["thread"]["runtimeMode"]=json!("approval-required");
                        }
                        metadata(&mut p,kind,input)?;
                    }
                    _=>metadata(&mut p,kind,input)?,
                }
                if matches!(kind,"thread.metadata.update"|"thread.archive"|"thread.delete"){crate::generation::titles::stage(db,&mut p,input,false)?;}
                if kind=="message.dispatch"&&p.rows("runs").len()==1&&!flag(&p.0["thread"],"titleRenamed")&&flag(input,"generateTitle"){
                    crate::generation::titles::stage(db,&mut p,input,true)?;
                }
                if matches!(kind,"thread.archive"|"thread.delete"|"thread.unarchive"){p.cascade_side_chats(db,kind)?;}
                if input["worktreePath"].is_string(){self.thread_cwd(db,&p)?;}
                p.sync_queue(db)?;
                if matches!(kind,"thread.tag.set"|"thread.unsnooze"|"thread.active.reorder") {
                    p.save_preserving_activity(db)?;
                } else {
                    p.save(db)?;
                }
            }
            Ok(json!({"sequence":revision}))
        })?;
        self.jobs.notify_one();
        if input["type"] == "thread.pull-request.watch" {
            self.forge.watch_ready.notify_one();
        }
        Ok(result)
    }
}

// launchThread carries the mobile client's display origin on the envelope.
// Never infer an actor, override an explicit origin, or relabel internal commands.
fn direct_mobile_launch(input: &Value) -> bool {
    let only = |object: &Value, allowed: &[&str]| {
        object
            .as_object()
            .is_some_and(|fields| fields.keys().all(|key| allowed.contains(&key.as_str())))
    };
    let msg = &input["initialMessage"];
    input["creationSource"] == "mobile"
        && required(input, "threadId").is_ok()
        && input.get("reuseExistingThread").is_none_or(|v| v == false)
        && input.get("generateTitle").is_none_or(Value::is_boolean)
        && only(
            input,
            &[
                "commandId",
                "creationSource",
                "threadId",
                "reuseExistingThread",
                "projectId",
                "title",
                "generateTitle",
                "modelSelection",
                "runtimeMode",
                "interactionMode",
                "workspaceStrategy",
                "initialMessage",
            ],
        )
        && only(msg, &["messageId", "text", "attachments", "context"])
        && required(msg, "messageId").is_ok_and(|id| !id.starts_with("scheduled-task-message:"))
        && msg["text"].is_string()
        && msg["attachments"].is_array()
        && msg.get("context").is_none_or(|ctx| {
            only(ctx, &["version", "records"])
                && ctx["version"].as_f64() == Some(1.0)
                && ctx["records"].is_array()
        })
}

fn metadata(p: &mut Projection, kind: &str, input: &Value) -> Result<()> {
    let in_use = p.rows("runs").iter().any(|r| r["completedAt"].is_null());
    let empty = p.rows("runs").is_empty();
    if matches!(
        kind,
        "thread.settle" | "thread.auto-settle" | "thread.snooze"
    ) {
        crate::settlement::check(p, kind, input)?;
    }
    let t = &mut p.0["thread"];
    let at = json!(now());
    match kind {
        "thread.issue.link"
        | "thread.issue.unlink"
        | "thread.pull-request.link"
        | "thread.pull-request.unlink"
        | "thread.pull-request-link.sync"
        | "thread.pull-request.watch" => crate::forge::update_links(t, kind, input)?,
        "thread.tool-overrides.set" => {
            t["toolOverrides"] = crate::mcp::settings::switches(&input["toolOverrides"])?
        }
        "thread.metadata.update" => {
            crate::forge::update_links(t, kind, input)?;
            ensure!(
                !flag(input, "expectedEmpty") || empty,
                "Thread is no longer empty"
            );
            for (field, expected) in [
                ("worktreePath", "expectedWorktreePath"),
                ("branch", "expectedBranch"),
            ] {
                if let Some(value) = input.get(expected) {
                    ensure!(value == &t[field], "Workspace changed in another client");
                }
                if let Some(value) = input.get(field) {
                    ensure!(
                        !in_use || value == &t[field],
                        "Stop the turn before moving the workspace"
                    );
                    t[field] = value.clone();
                }
            }
            if let Some(title) = input["title"].as_str() {
                ensure!(!title.trim().is_empty(), "Empty title");
                t["title"] = json!(title);
                t["titleRenamed"] = json!(true);
            }
        }
        "thread.runtime-mode.set" => {
            let mode = required(input, "runtimeMode")?;
            crate::policy::check_mode(mode)?;
            ensure!(
                matches!(
                    mode,
                    "approval-required" | "auto-accept-edits" | "auto" | "full-access"
                ),
                "Invalid runtime mode"
            );
            t["runtimeMode"] = json!(mode);
        }
        "thread.interaction-mode.set" => {
            let mode = required(input, "interactionMode")?;
            ensure!(
                matches!(mode, "default" | "plan"),
                "Invalid interaction mode"
            );
            t["interactionMode"] = json!(mode);
        }
        "thread.model-selection.set" | "provider.switch" => {
            required(&input["modelSelection"], "model")?;
            let provider = required(&input["modelSelection"], "instanceId")?;
            if t["providerInstanceId"] != provider {
                t["activeProviderThreadId"] = Value::Null;
            }
            t["modelSelection"] = input["modelSelection"].clone();
            t["providerInstanceId"] = json!(provider);
        }
        "thread.archive" | "thread.delete" => {
            ensure!(!in_use, "Stop the active turn first");
            ensure!(!flag(input, "onlyIfUnused") || empty, "Thread has messages");
            t[if kind == "thread.delete" {
                "deletedAt"
            } else {
                "archivedAt"
            }] = at;
        }
        "thread.unarchive" => t["archivedAt"] = Value::Null,
        "thread.pin"
        | "thread.unpin"
        | "thread.pin.reorder"
        | "thread.active.reorder"
        | "thread.settle"
        | "thread.auto-settle"
        | "thread.unsettle"
        | "thread.auto-settle.set"
        | "thread.snooze"
        | "thread.unsnooze"
        | "thread.tag.set" => crate::settlement::organize(t, kind, input, at)?,
        _ => bail!("Unsupported thread command {kind}"),
    }
    Ok(())
}

#[test]
fn mobile_launch_excludes_other_sources_and_attributed_commands() {
    let base = json!({"threadId":"thread","creationSource":"mobile",
        "initialMessage":{"messageId":"m","text":"hi","attachments":[]}});
    assert!(direct_mobile_launch(&base));
    for source in [
        "web", "desktop", "cli", "mcp", "provider", "server", "Mobile",
    ] {
        let mut other = base.clone();
        other["creationSource"] = json!(source);
        assert!(!direct_mobile_launch(&other));
    }
    for key in [
        "createdBy",
        "scheduledTaskId",
        "senderThreadId",
        "linkedSender",
        "guestMessageId",
        "workflowStep",
        "watchEvent",
        "notification",
        "delegatedCompletion",
        "idleCompaction",
    ] {
        let mut outer = base.clone();
        outer[key] = json!("agent");
        assert!(!direct_mobile_launch(&outer), "{key}");
        let mut inner = base.clone();
        inner["initialMessage"][key] = json!("agent");
        assert!(!direct_mobile_launch(&inner), "{key}");
    }
    for patch in [
        json!({"creationSource":"web"}),
        json!({"creationSource":null}),
        json!({"messageId":"scheduled-task-message:task:1:scheduled"}),
        json!({"context":{"version":1,"records":[],"guest":{"name":"Guest"}}}),
    ] {
        let mut other = base.clone();
        other["initialMessage"]
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(!direct_mobile_launch(&other));
    }
    for key in ["messageId", "text", "attachments"] {
        let mut other = base.clone();
        other["initialMessage"].as_object_mut().unwrap().remove(key);
        assert!(!direct_mobile_launch(&other));
    }
    for key in ["creationSource", "threadId"] {
        let mut other = base.clone();
        other.as_object_mut().unwrap().remove(key);
        assert!(!direct_mobile_launch(&other));
    }
    let mut reuse = base;
    reuse["reuseExistingThread"] = json!(true);
    assert!(!direct_mobile_launch(&reuse));
}
