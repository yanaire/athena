//! Provider-owned tasks keep their native id, independent of T3-owned
//! child threads. All commands are tied to their original session and run.
use super::*;
use crate::{db::records, digest, flag};
use std::io::Read;

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn active(v: &Value) -> bool {
    v["origin"] == "provider_native" && v["completedAt"].is_null()
}

fn script(root: PathBuf, path: &str) -> Result<Value> {
    const LIMIT: usize = 256 * 1024;
    let path = std::path::Path::new(path);
    ensure!(path.is_absolute(), "invalid-path");
    ensure!(path.extension().is_some_and(|v| v == "js"), "not-js");
    let root = root.canonicalize().context("root-unavailable")?;
    let actual = path.canonicalize().context("not-found")?;
    let relative = actual.strip_prefix(&root).context("outside-root")?;
    ensure!(actual.extension().is_some_and(|v| v == "js"), "not-js");
    let dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    ensure!(
        dir.symlink_metadata(relative)?.is_file(),
        "not-regular-file"
    );
    let opened = dir.open(relative)?;
    ensure!(opened.metadata()?.is_file(), "not-regular-file");
    let mut bytes = Vec::new();
    opened.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > LIMIT;
    bytes.truncate(LIMIT);
    Ok(
        json!({"scriptPath":actual,"contents":String::from_utf8_lossy(&bytes),"truncated":truncated}),
    )
}
impl Host {
    pub(crate) fn workflow_script(&self, input: &Value) -> Result<Value> {
        let path = required(input, "scriptPath")?;
        let id = required(input, "threadId")?;
        let profile = self.database.read(|db| {
            let p = Projection::load(db, id)?;
            let data = crate::config::providers::stored(db)?;
            let instance = required(&p.0["thread"], "providerInstanceId")?;
            Ok(crate::config::providers::config(&data, instance))
        })?;
        let dir = profile["configDir"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
            .or_else(|| std::env::home_dir().map(|h| h.join(".claude")))
            .context("root-unavailable")?;
        script(dir.join("projects"), path)
    }
    pub(crate) fn stop_workflow(&self, input: &Value) -> Result<Value> {
        self.database.transaction(|db, _| {
            let p = Projection::load(db, required(input, "threadId")?)?;
            p.stop_provider_task(db, required(input, "subagentId")?, true)?;
            Ok(Value::Null)
        })
    }
    pub(crate) fn await_background(&self, turn: &Turn, input: &Value) -> Result<Value> {
        self.database.transaction(|db, _| {
            let mut p = Projection::load(db, &turn.thread)?;
            let mut yes = Vec::new();
            let mut no = Vec::new();
            for value in input["taskIds"]
                .as_array()
                .context("Missing background tasks")?
            {
                if yes.contains(value) || no.contains(value) {
                    continue;
                }
                if let Some(entry) = p.rows_mut("turnItems").iter_mut().find(|v| {
                    v["runId"] == turn.run
                        && v["backgroundTaskId"] == *value
                        && v["completedAt"].is_null()
                }) {
                    entry["awaited"] = json!(input["waiting"] != false);
                    yes.push(value.clone());
                } else {
                    no.push(value.clone());
                }
            }
            if !yes.is_empty() {
                p.save(db)?;
            }
            Ok(json!({"matched":yes,"unmatched":no}))
        })
    }
}

impl Projection {
    pub(crate) fn stop_provider_task(
        &self,
        db: &Connection,
        key: &str,
        workflow: bool,
    ) -> Result<()> {
        let row = self.row("subagents", key).context("not-running")?;
        ensure!(
            active(row) && (!workflow || row["workflow"].is_object()),
            "not-running"
        );
        ensure!(row["driver"] == "claudeAgent", "unsupported");
        let run = self.row("runs", required(row, "runId")?)?;
        ensure!(
            run["completedAt"].is_null() && run["providerThreadId"] == row["providerThreadId"],
            "unavailable"
        );
        records::put(
            db,
            "provider-stops",
            key,
            &json!({"task":required(&row["nativeTaskRef"],"nativeId")?,"id":key,
            "thread":row["threadId"],"run":run["id"]}),
        )
    }
    pub(crate) fn end_provider_tasks(
        &mut self,
        db: &Connection,
        run: &str,
        status: &str,
    ) -> Result<()> {
        let at = json!(now());
        for task in self
            .rows_mut("subagents")
            .iter_mut()
            .filter(|v| active(v) && v["runId"] == run)
        {
            records::delete(db, "provider-stops", required(task, "id")?)?;
            task["status"] = json!(if status == "completed" {
                "interrupted"
            } else {
                status
            });
            task["completedAt"] = at.clone();
            task["updatedAt"] = at.clone();
        }
        Ok(())
    }
}

struct Event {
    task: String,
    title: String,
    prompt: String,
    status: &'static str,
    result: Option<String>,
    progress: Option<String>,
    model: Option<String>,
    workflow: Option<Value>,
    start: bool,
}
fn small(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.chars().take(32768).collect())
}
fn id_for(run: &str, task: &str) -> String {
    format!("task:{}", digest(json!([run, task]).to_string()))
}
impl Turn {
    async fn task(&self, event: Event) -> Result<()> {
        let turn = self.clone();
        self.update(move|p,db|{
            let run=p.row("runs",&turn.run)?;
            let key=id_for(&turn.run,&event.task);
            let clock=json!(now());
            let mut row=if let Ok(previous)=p.row("subagents",&key){
                if !event.start&&!active(previous){return Ok(());}
                previous.clone()
            }else{
                json!({"id":key,"threadId":turn.thread,"runId":turn.run,"parentNodeId":run["rootNodeId"],
                    "origin":"provider_native","createdBy":"agent","driver":turn.driver,"providerInstanceId":turn.provider,
                    "providerThreadId":run["providerThreadId"],"childThreadId":null,
                    "nativeTaskRef":{"driver":turn.driver,"nativeId":event.task,"strength":"strong"},
                    "prompt":event.prompt,"title":event.title,"model":event.model,"startedAt":clock,"result":null})
            };
            if event.start&&!event.prompt.is_empty(){row["prompt"]=json!(event.prompt);}
            if !event.title.is_empty(){row["title"]=json!(event.title);}
            if let Some(wf)=event.workflow{
                if row["workflow"].is_object(){row["workflow"].as_object_mut().unwrap().extend(wf.as_object().unwrap().clone());}
                else{row["workflow"]=wf;}
            }
            row["status"]=json!(event.status);row["updatedAt"]=clock.clone();
            if let Some(text)=event.result{row["result"]=json!(text);}
            let done=!matches!(event.status,"running"|"waiting"|"pending");
            row["completedAt"]=if done{clock}else{Value::Null};
            if done{records::delete(db,"provider-stops",&key)?;}
            let mut fields=json!({"type":"subagent","origin":"provider_native","subagentId":key,"childThreadId":null,
                "providerInstanceId":turn.provider,"driver":turn.driver,"prompt":row["prompt"],"title":row["title"],"result":row["result"]});
            if let Some(progress)=event.progress{fields["progress"]=json!(progress);row["progress"]=json!(progress);}
            if let Some(entry)=p.rows_mut("subagents").iter_mut().find(|v|v["id"]==key){*entry=row;}
            else{p.add("subagents",row);}
            p.item(&turn.run,&format!("turn-item:{key}"),event.status,fields)
        }).await
    }
    pub(super) async fn codex_agents(&self, data: &Value) -> Result<()> {
        let mut ids = data["receiverThreadIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        if let Some(map) = data["agentsStates"].as_object() {
            ids.extend(map.keys().map(String::as_str));
        }
        for id in ids.into_iter().filter(|v| !v.is_empty()).take(128) {
            let state = &data["agentsStates"][id];
            let status = match s(state, "status") {
                "errored" | "notFound" => "failed",
                "interrupted" | "shutdown" => "interrupted",
                "completed" => "completed",
                _ if data["status"] == "failed" => "failed",
                _ if data["tool"] == "closeAgent" && data["status"] == "completed" => "interrupted",
                _ => "running",
            };
            let spawn = data["tool"] == "spawnAgent";
            self.task(Event {
                task: id.to_owned(),
                title: if spawn {
                    "Codex".to_string()
                } else {
                    String::new()
                },
                prompt: small(&data["prompt"]).unwrap_or_default(),
                model: small(&data["model"]),
                result: small(&state["message"]),
                progress: None,
                workflow: None,
                status,
                start: spawn || matches!(s(data, "tool"), "resumeAgent" | "followupTask"),
            })
            .await?;
        }
        Ok(())
    }
    pub(super) fn claude_waiting(&self) -> Result<bool> {
        self.host.database.read(|db| {
            let p = Projection::load(db, &self.thread)?;
            Ok(p.rows("subagents")
                .iter()
                .any(|v| v["runId"] == self.run && active(v))
                || p.rows("turnItems").iter().any(|v| {
                    v["runId"] == self.run && v["completedAt"].is_null() && flag(v, "awaited")
                }))
        })
    }
    pub(super) fn stop_signals(&self) -> Result<Vec<Value>> {
        self.host.database.read(|db| {
            let mut commands = Vec::new();
            for item in records::list(db, "provider-stops")?
                .into_iter()
                .filter(|v| v["thread"] == self.thread && v["run"] == self.run)
            {
                records::delete(db, "provider-stops", required(&item, "id")?)?;
                commands.push(item);
            }
            Ok(commands)
        })
    }
    pub(super) async fn claude_task(&self, frame: &Value) -> Result<()> {
        let Some(task) = small(&frame["task_id"]) else {
            return Ok(());
        };
        let kind = s(frame, "subtype");
        if !matches!(
            kind,
            "task_started" | "task_updated" | "task_notification" | "task_progress"
        ) {
            return Ok(());
        }
        let start = kind == "task_started";
        let native = id_for(&self.run, &task);
        let previous = if start {
            None
        } else {
            self.host.database.read(|db| {
                Ok(Projection::load(db, &self.thread)?
                    .row("subagents", &native)
                    .ok()
                    .cloned())
            })?
        };
        let detail = if kind == "task_updated" {
            &frame["patch"]
        } else {
            frame
        };
        let status = match s(detail, "status") {
            "completed" => "completed",
            "stopped" | "killed" => "interrupted",
            "failed" => "failed",
            "paused" => "waiting",
            _ => "running",
        };
        let title = small(&detail["description"]).unwrap_or_default();
        let progress = small(&frame["summary"]).or_else(|| small(&detail["description"]));
        let result = if matches!(status, "running" | "waiting") {
            None
        } else {
            small(&frame["summary"]).or_else(|| small(&detail["error"]))
        };
        if previous.is_none()
            && !matches!(
                s(frame, "task_type"),
                "local_agent" | "remote_agent" | "local_workflow" | "in_process_teammate"
            )
            && !frame["subagent_type"].is_string()
        {
            let run = self.run.clone();
            let key = format!("turn-item:command:{native}");
            let command = detail["description"]
                .as_str()
                .unwrap_or("Background task")
                .to_string();
            let track = !flag(frame, "ambient");
            return self.update(move|p,_|{
                let mut fields=if let Ok(row)=p.row("turnItems",&key){
                    if row["completedAt"].is_string()&&!start{return Ok(());}
                    json!({})
                }else{
                    json!({"type":"command_execution","title":command,"input":command,"backgroundTaskId":task,"awaited":false})
                };
                if !track{fields["ambient"]=json!(true);}
                if let Some(text)=result.or(progress){fields["output"]=json!(text);}
                p.item(&run,&key,status,fields)
            }).await;
        }
        let workflow = if frame["task_type"] == "local_workflow"
            || previous.as_ref().is_some_and(|v| v["workflow"].is_object())
        {
            let mut info = previous
                .as_ref()
                .map(|v| v["workflow"].clone())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({"phases":[],"agents":[]}));
            if let Some(name) = small(&frame["workflow_name"]) {
                info["name"] = json!(name);
            }
            for (dst, src) in [
                ("totalTokens", "total_tokens"),
                ("toolCalls", "tool_uses"),
                ("durationMs", "duration_ms"),
            ] {
                if let Some(n) = frame["usage"][src].as_u64() {
                    info[dst] = json!(n);
                }
            }
            for (dst, src) in [
                ("scriptPath", "script_path"),
                ("transcriptDir", "transcript_dir"),
                ("runId", "run_id"),
            ] {
                if let Some(v) = small(&frame[src]) {
                    info["runHandles"][dst] = json!(v);
                }
            }
            Some(info)
        } else {
            None
        };
        self.task(Event {
            task,
            title,
            prompt: small(&frame["prompt"]).unwrap_or_default(),
            status,
            result,
            progress,
            workflow,
            start,
            model: None,
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scripts_are_limited_to_claude_projects() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("projects");
        std::fs::create_dir(&dir).unwrap();
        let js = dir.join("review.js");
        std::fs::write(&js, vec![b'x'; 300000]).unwrap();
        let v = script(dir.clone(), js.to_str().unwrap()).unwrap();
        assert_eq!(v["truncated"], true);
        assert_eq!(s(&v, "contents").len(), 256 * 1024);
        assert!(script(dir.clone(), "../review.js").is_err());
        #[cfg(unix)]
        {
            std::fs::write(tmp.path().join("out.js"), "other").unwrap();
            let link = dir.join("link.js");
            std::os::unix::fs::symlink(tmp.path().join("out.js"), &link).unwrap();
            assert!(script(dir, link.to_str().unwrap()).is_err());
        }
    }
}
