//! User approval owns the destination and project. A durable flag on the
//! source projection excludes new work before the import leaves this host.
use super::*;
use crate::{db::Projection, mcp::remote::fenced, worker::Turn};
use std::collections::HashSet;
mod transfer;
pub(crate) use transfer::service;

fn refuse(message: &str) -> Problem {
    problem("refused", message)
}
fn missing() -> Problem {
    problem("not_found", "Thread not found")
}
fn required_project() -> Problem {
    problem("project_required", "Choose the destination project.")
}
fn can_move(t: &Value) -> Result<()> {
    ensure!(
        t["archivedAt"].is_null(),
        refuse("Unarchive the thread before moving it.")
    );
    ensure!(
        !fenced(t),
        refuse("Adopt this linked thread before moving it.")
    );
    ensure!(
        !matches!(
            s(&t["handoff"], "state"),
            "pending" | "departing" | "departed"
        ),
        refuse("This thread is already moving or has moved.")
    );
    Ok(())
}
fn busy(p: &Projection) -> bool {
    p.rows("runs").iter().any(|r| r["completedAt"].is_null())
}
fn children(p: &Projection) -> bool {
    p.rows("subagents")
        .iter()
        .any(|r| r["completedAt"].is_null())
}
pub(crate) fn read_only(t: &Value) -> bool {
    matches!(s(&t["handoff"], "state"), "departing" | "departed")
}

pub(crate) fn close_cards(
    p: &mut Projection,
    selected: Option<&str>,
    state: Option<&Value>,
) -> Result<()> {
    let open = p
        .rows("turnItems")
        .iter()
        .filter(|i| i["handoffStatus"] == "pending")
        .map(|i| (s(i, "id").to_owned(), s(i, "runId").to_owned()))
        .collect::<Vec<_>>();
    ensure!(
        selected.is_none_or(|id| open.iter().any(|r| r.0 == id)),
        refuse("This handoff request was already answered.")
    );
    for (key, run) in open {
        let fields = if selected == Some(&key) {
            if let Some(v) = state {
                json!({"handoffStatus":"accepted","acceptedLabel":v["label"],"acceptedEnvironmentId":v["environmentId"]})
            } else {
                json!({"handoffStatus":"declined"})
            }
        } else {
            json!({"handoffStatus":"cancelled"})
        };
        p.item(&run, &key, "completed", fields)?;
    }
    Ok(())
}
pub(crate) fn propose(turn: &Turn, input: &Value, key: &str) -> Result<Value> {
    let host = &turn.host;
    ensure!(host.links_enabled() && turn.external.is_none(), disabled());
    let id = input["environmentId"].as_str();
    let label = id
        .and_then(|id| stored(host, id).ok())
        .map(|v| v["label"].clone());
    let key = format!("handoff-request:{}", crate::digest(key));
    host.database.transaction(|db, _| {
        let mut p = Projection::load(db, &turn.thread)?;
        can_move(&p.0["thread"])?;
        ensure!(
            p.row("runs", &turn.run)?["completedAt"].is_null(),
            "Turn ended"
        );
        close_cards(&mut p, None, None)?;
        let mut fields = json!({"type":"handoff_request","handoffStatus":"pending"});
        if let Some(env) = id {
            fields["environmentId"] = json!(env);
            if let Some(v) = label.as_ref() {
                fields["label"] = v.clone();
            }
            if let Some(pid) = input.get("projectId") {
                fields["projectId"] = pid.clone();
            }
        }
        if let Some(prompt) = input.get("continuationPrompt") {
            fields["continuationPrompt"] = prompt.clone();
        }
        p.item(&turn.run, &key, "waiting", fields)?;
        p.save(db)
    })?;
    Ok(json!({"state":"proposed","environmentId":id,"label":label,
        "message":"The user can now review the move. End this turn and wait for their decision."}))
}

pub(super) async fn projects(host: &Host, t: &Value, id: &str) -> Result<Vec<Value>> {
    let mut all = Vec::new();
    let mut cursor = 0;
    loop {
        let page = tools::invoke(
            host,
            id,
            "t3_project_list",
            json!({"limit":100,"cursor":cursor}),
            s(t, "runtimeMode"),
            s(t, "interactionMode"),
            Some(t),
        )
        .await?;
        all.extend_from_slice(rows(&page, "projects"));
        let Some(next) = page["nextCursor"].as_u64() else {
            break;
        };
        ensure!(next > cursor && next <= 20000, "Invalid project page");
        cursor = next;
    }
    Ok(all)
}
pub(super) async fn identify(host: &Shared, t: &Value) -> Result<Option<String>> {
    let mut project = host.project(required(t, "projectId")?)?;
    let h = host.clone();
    tokio::task::spawn_blocking(move || {
        h.identify_project(&mut project);
        Ok(project["repositoryIdentity"]["canonicalKey"]
            .as_str()
            .map(String::from))
    })
    .await?
}
fn choices(all: &[Value], identity: Option<&str>) -> Vec<Value> {
    let matches = all
        .iter()
        .filter(|p| identity.is_some_and(|key| p["repositoryIdentity"]["canonicalKey"] == key))
        .collect::<Vec<_>>();
    let matching = !matches.is_empty();
    let source = if matching {
        matches
    } else {
        all.iter().collect()
    };
    source
        .into_iter()
        .filter(|p| p["id"].is_string() && p["title"].is_string() && p["workspaceRoot"].is_string())
        .map(|p| json!({"id":p["id"],"title":p["title"],"workspaceRoot":p["workspaceRoot"]}))
        .collect()
}
pub(super) fn automatic(all: &[Value], identity: Option<&str>) -> Option<String> {
    let key = identity?;
    let mut projects = all
        .iter()
        .filter(|p| p["repositoryIdentity"]["canonicalKey"] == key);
    let first = projects.next()?;
    projects
        .next()
        .is_none()
        .then(|| first["id"].as_str().map(String::from))?
}
async fn options(host: &Shared, thread: &str) -> Result<Value> {
    let detail = host.database.detail(thread).map_err(|_| missing())?;
    let t = &detail["projection"]["thread"];
    let identity = identify(host, t).await?;
    let mut options = vec![];
    let links = list(host).await?;
    for link in rows(&links, "links") {
        let mut row = json!({"environmentId":link["environmentId"],"label":link["label"],"projectId":null,"reason":null});
        if link["status"] != "reachable" {
            row["reason"] = json!("The linked environment is unavailable.");
        } else if link["access"] == "read-only" {
            row["reason"] = json!("This link is read-only.");
        } else if fenced(t) {
            row["reason"] = json!("Adopt this thread first.");
        } else {
            match projects(host, t, s(link, "environmentId")).await {
                Ok(all) => {
                    if let Some(pid) = automatic(&all, identity.as_deref()) {
                        row["projectId"] = json!(pid);
                    } else {
                        row["reason"] = json!("Choose a destination project.");
                        row["projectSelectionRequired"] = json!(true);
                        row["projectChoices"] = json!(choices(&all, identity.as_deref()));
                    }
                }
                Err(error) => row["reason"] = json!(error.to_string()),
            }
        }
        options.push(row);
    }
    Ok(json!({"options":options}))
}

async fn start(host: &Shared, input: &Value) -> Result<Value> {
    ensure!(host.links_enabled(), disabled());
    let thread = required(input, "threadId")?;
    let env = required(input, "environmentId")?;
    let card = input["turnItemId"].as_str();
    let previous = host.database.detail(thread).map_err(|_| missing())?;
    let t = &previous["projection"]["thread"];
    can_move(t)?;
    managed::check_selection(host, t)?;
    let link = stored(host, env)?;
    ensure!(
        active(&link) && link["access"] != "read-only",
        refuse("A current link with write access is required.")
    );
    let identity = identify(host, t).await?;
    let all = projects(host, t, env).await?;
    let selected = card.and_then(|id| {
        rows(&previous["projection"], "turnItems")
            .iter()
            .find(|v| v["id"] == id && v["handoffStatus"] == "pending")
    });
    ensure!(
        card.is_none() || selected.is_some(),
        refuse("Request has closed.")
    );
    let hint = selected
        .filter(|r| r["environmentId"] == env)
        .and_then(|v| v["projectId"].as_str());
    let project = input["projectId"]
        .as_str()
        .or(hint)
        .map(String::from)
        .or_else(|| automatic(&all, identity.as_deref()))
        .ok_or_else(required_project)?;
    ensure!(all.iter().any(|p| p["id"] == project), required_project());
    let handoff = crate::id().replace('-', "");
    let mut changes = host.database.changes.subscribe();
    let moving=host.database.transaction(|db,_|{
        let mut p=Projection::load(db,thread)?;
        can_move(&p.0["thread"])?;
        ensure!(p.0["thread"]["projectId"]==t["projectId"]&&p.0["thread"]["worktreePath"]==t["worktreePath"],refuse("Workspace changed. Review the destination again."));
        ensure!(records::read(db,LINKS,env)?.is_some_and(|r|r["linkedAt"]==link["linkedAt"]),refuse("The destination link changed."));
        let pending=busy(&p);
        ensure!(!pending||card.is_some(),refuse("Stop the active turn and finish queued work before moving."));
        ensure!(!p.rows("runs").iter().any(|r|r["status"]=="queued"),refuse("Finish or remove queued work before moving."));
        ensure!(pending||!children(&p),refuse("Wait for delegated work before moving."));
        let mut state=json!({"environmentId":env,"label":link["label"],"projectId":project,"handoffId":handoff,
            "state":if pending{"pending"}else{"departing"}});
        if pending{state["acceptedAt"]=json!(now());}
        if let Some(v)=selected.and_then(|c|c["continuationPrompt"].as_str()){state["continuationPrompt"]=json!(v);}
        close_cards(&mut p,card,Some(&state))?;
        p.0["thread"]["handoff"]=state.clone();
        records::put(db,"moves",thread,&json!({"thread":thread,"handoffId":handoff,"linkedAt":link["linkedAt"]}))?;
        p.save(db)?;
        Ok(state)
    })?;
    if moving["state"] == "pending" {
        return Ok(moving);
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        changes.borrow_and_update();
        let current = host.database.detail(thread)?["projection"]["thread"]["handoff"].clone();
        if current["state"] != "departing" || current["handoffId"] != handoff {
            return Ok(current);
        }
        if tokio::time::timeout_at(deadline, changes.changed())
            .await
            .is_err()
        {
            return Ok(current);
        }
    }
}

pub(super) async fn request(host: &Shared, method: &str, input: &Value) -> Result<Value> {
    let thread = required(input, "threadId")?;
    match method {
        "threadHandoff.options" => options(host, thread).await,
        "threadHandoff.start" => start(host, input).await,
        "threadHandoff.cancel" | "threadHandoff.adopt" => host.database.transaction(|db, _| {
            let mut p = Projection::load(db, thread).map_err(|_| missing())?;
            let t = &mut p.0["thread"];
            if method == "threadHandoff.adopt" {
                ensure!(
                    thread.starts_with("thread:import:") && t["linkOrigin"].is_object(),
                    refuse("Only moved threads can be adopted.")
                );
                t["linkOrigin"]["adopted"] = json!(true);
            } else if let Some(card) = input["turnItemId"].as_str() {
                close_cards(&mut p, Some(card), None)?;
            } else {
                ensure!(
                    t["handoff"]["state"] == "pending",
                    refuse("No pending move to cancel.")
                );
                t.as_object_mut().unwrap().remove("handoff");
                records::delete(db, "moves", thread)?;
            }
            p.save(db)?;
            Ok(json!({}))
        }),
        _ => bail!("Unknown handoff operation"),
    }
}
