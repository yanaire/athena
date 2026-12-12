//! Move the live thread as a single transaction once Git has a complete
//! checkout. Detach the old provider and never resume it with a different cwd.
use super::*;
use crate::git::Repo;

impl Call<'_> {
    fn handoff_strategy(&self) -> Result<Value> {
        self.may_write()?;
        ensure!(
            self.caller["worktreePath"].is_null(),
            "This thread already has a worktree"
        );
        let repo = Repo::new(&self.turn.cwd);
        let branch = required(self.input, "branch")?;
        repo.check_branch(branch)?;
        let base = self.input["baseRef"]
            .as_str()
            .map(String::from)
            .or_else(|| repo.head())
            .context("Specify a base branch")?;
        let remote = repo.run(&["remote", "get-url", "origin"]).is_ok();
        let settings = self.host.database.settings()?;
        let fetch = self.input["startFromOrigin"]
            .as_bool()
            .unwrap_or(remote && settings["newWorktreesStartFromOrigin"] != false);
        ensure!(!fetch || remote, "No origin remote for this project");
        if fetch {
            repo.check_branch(base.strip_prefix("origin/").unwrap_or(&base))?;
        } else {
            repo.commit(&base)?;
        }
        let project = self.host.project(required(&self.caller, "projectId")?)?;
        let setup = self.input["runSetupScript"] != false;
        let scripts = rows(&project, "scripts")
            .iter()
            .filter(|v| setup && flag(v, "runOnWorktreeCreate"))
            .collect::<Vec<_>>();
        Ok(
            json!({"type":"worktree","branch":branch,"baseRef":base,"startFromOrigin":fetch,"runSetupScript":setup,
            "scripts":scripts,"workspaceRoot":project["workspaceRoot"],"projectId":project["id"]}),
        )
    }

    fn handoff(&self, strategy: Value, full: bool) -> Result<Value> {
        ensure!(
            strategy == self.handoff_strategy()?,
            "The project settings changed while awaiting approval"
        );
        if full {
            self.full()?;
        }
        let turn = self.turn;
        let mut creation = turn.clone();
        creation.intent["strategy"] = strategy.clone();
        creation.intent["handoff"] = json!(true);
        let path = self.host.prepare_task(&creation)?;
        let progress = self
            .host
            .database
            .record("worktree-setup", &turn.thread)?
            .context("Missing checkout status")?;
        let setup = if !flag(&strategy, "runSetupScript") {
            json!({"status":"skipped"})
        } else if progress["setupScript"].is_object() {
            json!({"status":"started","scriptName":progress["setupScript"]["name"],
                "terminalId":progress["setupScript"]["terminalId"]})
        } else {
            json!({"status":"no-script"})
        };
        let result=self.host.database.transaction(|db,_|{
            let mut p=Projection::load(db,&turn.thread)?;
            ensure!(p.0["thread"]["worktreePath"].is_null()&&p.0["thread"]["projectId"]==strategy["projectId"]&&
                p.row("runs",&turn.run)?["completedAt"].is_null(),"The calling thread changed during worktree setup");
            p.0["thread"]["worktreePath"]=json!(path);
            p.0["thread"]["branch"]=strategy["branch"].clone();
            ensure!(self.host.thread_cwd(db,&p)?==path,"Worktree path could not be verified");
            p.0["thread"]["activeProviderThreadId"]=Value::Null;
            db.execute("DELETE FROM native_sessions WHERE thread=?",[&turn.thread])?;
            let text=format!("Moved this thread to {} on branch {}.",path.display(),s(&strategy,"branch"));
            p.assistant(&turn.run,&id(),&text,false)?;
            let mut continuation=json!({"status":"skipped"});
            if let Some(prompt)=self.input["continuationPrompt"].as_str().filter(|v|!v.trim().is_empty()){
                let followup=json!({"text":prompt,"attachments":[],"messageId":id(),"creationSource":"mcp","createdBy":"agent",
                    "dispatchMode":{"type":"queue_after_active"}});
                let pending=p.rows("runs").iter().filter(|r|r["completedAt"].is_null()).count()>1;
                match p.enqueue(db,&followup,&Value::Null){
                    Ok(run)=>{
                        // Delivery belongs to the new run when a delegated child moves.
                        if let Some(mut link)=records::read(db,"agent-children",&turn.thread)?&&link["run"]==turn.run{
                            link["run"]=json!(run);
                            records::put(db,"agent-children",&turn.thread,&link)?;
                        }
                        continuation=json!({"status":"scheduled","delivery":if pending{"queued"}else{"started"}});
                    }
                    Err(error)=>continuation=json!({"status":"failed","detail":error.to_string()}),
                }
            }
            p.close_session(&turn.run,"completed");
            p.finish(db,&turn.run,"completed",None)?;
            p.save(db)?;
            Ok(json!({"worktreePath":path,"branch":strategy["branch"],"baseRef":strategy["baseRef"],
                "startedFromOrigin":strategy["startFromOrigin"],"setupScript":setup,"continuation":continuation,"note":text}))
        }).with_context(||format!("Checkout prepared at {}. The thread could not be moved.",path.display()))?;
        self.host.jobs.notify_one();
        Ok(result)
    }
}
pub(super) async fn move_thread(turn: &Turn, input: Value) -> Result<Value> {
    let worker = turn.clone();
    let args = input.clone();
    let (strategy, full) = tokio::task::spawn_blocking(move || {
        let call = Call::new(&worker, "t3_worktree_handoff", &args)?;
        Ok::<_, anyhow::Error>((call.handoff_strategy()?, call.full().is_ok()))
    })
    .await??;
    if !full {
        let scripts = rows(&strategy, "scripts")
            .iter()
            .filter_map(|v| v["command"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Create a worktree and move this thread\n{} → {}\n{}{}",
            s(&strategy, "baseRef"),
            s(&strategy, "branch"),
            if flag(&strategy, "startFromOrigin") {
                "Fetch from origin\n"
            } else {
                ""
            },
            scripts
        );
        let choice = turn
            .approval(
                "command",
                prompt,
                &[("accept", "Move thread"), ("decline", "Decline")],
            )
            .await?;
        ensure!(choice == "accept", "Worktree declined");
    }
    let worker = turn.clone();
    tokio::task::spawn_blocking(move || {
        Call::new(&worker, "t3_worktree_handoff", &input)?.handoff(strategy, full)
    })
    .await?
}
