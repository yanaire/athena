//! Agent steps use ordinary runs and the same durable outbox. Replaying the
//! workflow observes the recorded turn, never starts a second copy of it.
use super::*;

pub fn interrupt(db: &Connection, state: &Value, reason: &str) -> Result<()> {
    if let (Some(thread), Some(turn)) = (state["threadId"].as_str(), state["turnId"].as_str())
        && let Ok(mut p) = Projection::load(db, thread)
        && p.rows("runs")
            .iter()
            .any(|r| r["id"] == turn && r["completedAt"].is_null())
    {
        p.finish(db, turn, "interrupted", Some(reason))?;
        p.save(db)?;
    }
    Ok(())
}

fn enqueue(
    host: &Host,
    db: &Connection,
    doc: &mut Value,
    name: &str,
    correction: Option<&str>,
) -> Result<()> {
    let state = &doc["states"][name];
    let options = &state["options"];
    let run = &doc["run"];
    let run_id = required(run, "runId")?;
    let workflow = required(run, "workflow")?;
    let environment = options["environment"]
        .as_str()
        .or(options["thread"]["environmentId"].as_str());
    ensure!(
        environment.is_none_or(|id| id == host.database.environment),
        "Linked execution environment is unavailable"
    );
    let bound = state["threadId"]
        .as_str()
        .or(options["thread"]["threadId"].as_str())
        .or(options["thread"].as_str());
    let thread = bound.map(str::to_owned).unwrap_or_else(id);
    let mut p = if bound.is_some() {
        if correction.is_none() {
            for k in [
                "project",
                "runtimeMode",
                "workspace",
                "model",
                "interactionMode",
                "title",
            ] {
                ensure!(
                    options[k].is_null(),
                    "Cannot change {k} on a continued agent thread"
                );
            }
        }
        let p = Projection::load(db, &thread)?;
        ensure!(
            p.0["thread"]["workflowRun"]["runId"] == run_id,
            "Use a thread from this workflow run"
        );
        p
    } else {
        let project = required(options, "project")?;
        let project = if Path::new(project).is_absolute() {
            let path = host.roots.resolve(Path::new(project))?;
            db.query_row("SELECT id FROM projects WHERE data->>'workspaceRoot'=? AND data->>'deletedAt' IS NULL",
                [path.to_str().context("Invalid project path")?],|r|r.get::<_,String>(0)).context("Project is not registered")?
        } else {
            project.to_owned()
        };
        let info = db::project(db, &project)?;
        host.project_root(&info)?;
        let settings = crate::config::providers::stored(db)?;
        let mut selection = [
            &options["model"],
            &info["defaultModelSelection"],
            &settings["defaultModelSelection"],
        ]
        .into_iter()
        .find(|v| v.is_object())
        .cloned()
        .unwrap_or_else(crate::config::selection);
        if let Some(opts) = selection["options"].as_array() {
            let mut converted = json!({});
            for item in opts {
                converted[required(item, "id")?] = item["value"].clone();
            }
            selection["options"] = converted;
        }
        let title = options["title"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{workflow} · {name}"));
        let interaction = options["interactionMode"].as_str().unwrap_or("default");
        ensure!(
            matches!(interaction, "default" | "plan"),
            "Invalid interaction mode"
        );
        let mut p = Projection::new(
            &thread,
            &project,
            &json!({"title":title,"createdBy":"system","creationSource":"server",
            "modelSelection":selection,"interactionMode":interaction,
            "runtimeMode":options["runtimeMode"].as_str().or(settings["defaultRuntimeMode"].as_str()).unwrap_or("approval-required")}),
        )?;
        p.0["thread"]["lineage"]["workflowStep"] = json!(true);
        p.0["thread"]["workflowRun"] = json!({"environmentId":host.database.environment,"runId":run_id,"workflow":workflow,"step":name});
        p.insert(db)?;
        p
    };
    host.thread_cwd(db, &p)?;
    let strategy = if bound.is_none() {
        options
            .get("workspace")
            .cloned()
            .unwrap_or_else(|| json!({"type":"root"}))
    } else {
        Value::Null
    };
    ensure!(
        strategy.is_null() || matches!(strategy["type"].as_str(), Some("root" | "worktree")),
        "Invalid agent workspace"
    );
    let mut text = correction
        .unwrap_or(required(options, "brief")?)
        .to_string();
    let mut input = json!({"type":"message.dispatch","messageId":id(),"attachments":[],"creationSource":"server",
        "workflowStep":name,"dispatchMode":{"type":"queue_after_active"}});
    if options["returns"].is_object() {
        let provider = required(&p.0["thread"]["modelSelection"], "instanceId")?;
        if crate::config::providers::driver(&crate::config::providers::stored(db)?, provider)?
            == "codex"
            && options["returns"]["type"] == "object"
        {
            input["outputSchema"] = options["returns"].clone();
        }
        text.push_str("\n\nReturn only JSON matching this schema:\n");
        text.push_str(&options["returns"].to_string());
    }
    input["text"] = json!(text);
    let turn = p.enqueue(db, &input, &strategy)?;
    p.save(db)?;
    let project = p.0["thread"]["projectId"].clone();
    let state = &mut doc["states"][name];
    state["threadId"] = json!(thread);
    state["turnId"] = json!(turn);
    state["projectId"] = project;
    let step = journal::step_mut(doc, name)?;
    step["threadId"] = json!(thread);
    journal::reference(
        doc,
        journal::subject(&json!({"threadId":thread,"title":p.0["thread"]["title"]}))?,
        name,
    );
    Ok(())
}

pub fn failed(doc: &mut Value, name: &str, def: &Value, message: &str) -> Result<()> {
    if doc["states"][name]["op"] == "agent.try" {
        let mut result = json!({"outcome":"failed","reason":message});
        if let Some(thread) = doc["states"][name]["threadId"].as_str() {
            result["thread"] = json!({"threadId":thread});
        }
        journal::complete(doc, name, result.clone(), result)
    } else {
        journal::fail(doc, name, message)?;
        journal::pause(doc, &format!("{name}: {message}"), false, def);
        Ok(())
    }
}
pub fn launch(
    host: &Host,
    db: &Connection,
    doc: &mut Value,
    name: &str,
    def: &Value,
    correction: Option<&str>,
) -> Result<()> {
    db.execute_batch("SAVEPOINT workflow_agent")?;
    let mut next = doc.clone();
    match enqueue(host, db, &mut next, name, correction) {
        Ok(()) => {
            db.execute_batch("RELEASE workflow_agent")?;
            *doc = next;
        }
        Err(e) => {
            db.execute_batch("ROLLBACK TO workflow_agent; RELEASE workflow_agent")?;
            failed(doc, name, def, &e.to_string())?;
        }
    }
    Ok(())
}

pub fn poll(
    host: &Host,
    db: &Connection,
    doc: &mut Value,
    name: &str,
    def: &Value,
) -> Result<bool> {
    let state = &doc["states"][name];
    let Some(thread) = state["threadId"].as_str() else {
        return Ok(false);
    };
    let turn = required(state, "turnId")?;
    let Ok(p) = Projection::load(db, thread) else {
        failed(doc, name, def, "Agent thread was removed")?;
        return Ok(true);
    };
    let Some(row) = p.rows("runs").iter().find(|r| r["id"] == turn) else {
        failed(doc, name, def, "Agent turn was removed")?;
        return Ok(true);
    };
    if row["completedAt"].is_null() {
        return Ok(false);
    }
    if row["status"] != "completed" {
        let detail = p
            .rows("turnItems")
            .iter()
            .rev()
            .find(|i| i["runId"] == turn && i["type"] == "error")
            .and_then(|i| i["message"].as_str())
            .or(row["status"].as_str())
            .unwrap_or("Agent failed");
        failed(doc, name, def, detail)?;
        return Ok(true);
    }
    let said = p
        .rows("messages")
        .iter()
        .rev()
        .find(|m| m["runId"] == turn && m["role"] == "assistant")
        .and_then(|m| m["text"].as_str())
        .unwrap_or("");
    let contract = &state["options"]["returns"];
    let value = if contract.is_object() {
        let raw = said
            .trim()
            .trim_start_matches("\x60\x60\x60json")
            .trim_start_matches("\x60\x60\x60")
            .trim_end_matches("\x60\x60\x60")
            .trim();
        let decoded = serde_json::from_str::<Value>(raw)
            .context("Expected valid JSON")
            .and_then(|v| {
                schema::check(contract, &v, "output")?;
                Ok(v)
            });
        match decoded {
            Ok(v) => v,
            Err(e) => {
                let attempts = state["corrections"].as_u64().unwrap_or_default();
                if attempts >= 2 {
                    failed(doc, name, def, &e.to_string())?;
                } else {
                    doc["states"][name]["corrections"] = json!(attempts + 1);
                    launch(
                        host,
                        db,
                        doc,
                        name,
                        def,
                        Some(&format!(
                            "The response did not match the required schema ({e}). Correct just the JSON output."
                        )),
                    )?;
                }
                return Ok(true);
            }
        }
    } else {
        json!(said)
    };
    let mut result = json!({"value":value,"thread":{"threadId":thread}});
    if state["op"] == "agent.try" {
        result["outcome"] = json!("done");
    }
    if contract.is_object() {
        journal::step_mut(doc, name)?["said"] = json!(said);
    }
    journal::complete(doc, name, result, value)?;
    Ok(true)
}
