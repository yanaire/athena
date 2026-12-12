use super::*;
use tokio::task::JoinSet;

fn conversation(p: &Value) -> Vec<Value> {
    let mut total = 0;
    let mut history = vec![];
    for message in rows(p, "messages").iter().rev().take(2000) {
        if flag(message, "streaming")
            || !message["notification"].is_null()
            || !message["delegatedCompletion"].is_null()
            || message["createdBy"] == "system"
            || s(message, "text").trim().is_empty()
            || !matches!(s(message, "role"), "user" | "assistant")
        {
            continue;
        }
        let row = json!({"role":message["role"],"text":s(message,"text").chars().take(200000).collect::<String>(),"createdAt":message["createdAt"]});
        total += row.to_string().len() + 1;
        if total > 4 * 1024 * 1024 - 64 * 1024 {
            break;
        }
        history.push(row);
    }
    history.reverse();
    history
}
fn mode<'a>(t: &'a Value, link: &'a Value) -> Result<&'a str> {
    let modes = [
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access",
    ];
    let rank = |value: &str| {
        modes
            .iter()
            .position(|&m| m == value)
            .context("The destination link needs permission to run threads.")
    };
    Ok(modes[rank(s(t, "runtimeMode"))?.min(rank(s(link, "access"))?)])
}

async fn upload(host: &Host, t: &Value, env: &str, mut pack: git::Package) -> Result<Value> {
    let name = format!("{}.bundle", &s(&pack.meta, "snapshot")[..12]);
    let grant = tools::invoke(
        host,
        env,
        "t3_attachment_prepare_upload",
        json!({"upload":{"type":"file","name":name,
        "mimeType":"application/x-git-bundle","sizeBytes":pack.bytes.len()}}),
        s(t, "runtimeMode"),
        s(t, "interactionMode"),
        Some(t),
    )
    .await?;
    let path = required(&grant, "relativeUrl")?;
    ensure!(
        path.starts_with("/api/attachments/upload/")
            && !path.contains(['?', '#', '\\'])
            && !path.contains(".."),
        incompatible()
    );
    let remote = resolve(host, env).await?;
    let url = Url::parse(&format!("{}{path}", remote.base))?;
    ensure!(
        url.origin().ascii_serialization() == remote.base && url.path() == path,
        incompatible()
    );
    let response = remote
        .client
        .post(url)
        .timeout(Duration::from_secs(120))
        .header("content-type", "application/x-git-bundle")
        .body(pack.bytes)
        .send()
        .await
        .map_err(|_| unreachable())?;
    ensure!(
        response.status() == StatusCode::NO_CONTENT,
        "The destination refused the Git bundle"
    );
    pack.meta["attachmentId"] = json!(required(&grant, "attachmentId")?);
    Ok(pack.meta)
}

fn checked(db: &rusqlite::Connection, record: &Value) -> Result<Projection> {
    let p = Projection::load(db, required(record, "thread")?)?;
    ensure!(
        p.0["thread"]["handoff"]["handoffId"] == record["handoffId"],
        "Move cancelled"
    );
    Ok(p)
}

fn transition(host: &Host, record: &Value, state: &str, value: Value) -> Result<()> {
    host.database.transaction(|db,_|{
        let mut p=checked(db,record)?;
        let old=&p.0["thread"]["handoff"];
        ensure!(matches!(s(old,"state"),"pending"|"departing"),"Move already completed");
        let mut next=json!({"state":state,"handoffId":old["handoffId"],"environmentId":old["environmentId"],"label":old["label"]});
        if state=="failed"{next["lastError"]=value;}else{next["threadId"]=value;}
        p.0["thread"]["handoff"]=next;
        p.save(db)?;
        records::delete(db,"moves",required(record,"thread")?)?;
        Ok(())
    })
}

fn activate(host: &Host, record: &Value) -> Result<bool> {
    let p = host.database.read(|db| checked(db, record))?;
    if p.0["thread"]["handoff"]["state"] != "pending" {
        return Ok(true);
    }
    if busy(&p) {
        return Ok(false);
    }
    host.database.transaction(|db, _| {
        let mut p = checked(db, record)?;
        ensure!(!busy(&p), "New work arrived during handoff");
        ensure!(!children(&p), "A delegated task is still running");
        let state = &mut p.0["thread"]["handoff"];
        state["state"] = json!("departing");
        state.as_object_mut().unwrap().remove("acceptedAt");
        p.save(db)?;
        Ok(true)
    })
}

async fn prepare(
    host: &Shared,
    t: &Value,
    projection: &Value,
    record: &Value,
    link: &Value,
) -> Result<Value> {
    let handoff = &t["handoff"];
    let env = required(handoff, "environmentId")?;
    let id = required(handoff, "handoffId")?;
    let thread = required(t, "id")?;
    let remote = resolve(host, env).await?;
    ensure!(
        remote.descriptor["capabilities"]["threadImport"] == true,
        "Update the linked environment to support thread import."
    );
    let cwd_host = host.clone();
    let (source, transfer) = (thread.to_owned(), id.to_owned());
    let package =
        tokio::task::spawn_blocking(move || git::pack(&cwd_host, &source, &transfer)).await??;
    let prompt = handoff["continuationPrompt"]
        .as_str()
        .unwrap_or(if package.is_some() {
            "This conversation and its Git work were moved here. Continue where the user left off."
        } else {
            "This conversation was moved here. Continue where the user left off."
        });
    let mut input = json!({"source":{"environmentId":host.database.environment,"threadId":thread,"handoffId":id},
        "projectId":handoff["projectId"],"title":t["title"],"modelSelection":t["modelSelection"],"runtimeMode":mode(t,link)?,
        "interactionMode":t["interactionMode"],"messages":conversation(projection),"continuationPrompt":prompt});
    if let Some(bundle) = package {
        // A destination may give the same instance name a different driver.
        // Confirm that mapping before the first transfer, not only on import.
        managed::check_call(
            host,
            env,
            "t3_thread_import",
            &input,
            mode(t, link)?,
            s(t, "interactionMode"),
        )
        .await?;
        input["bundle"] = upload(host, t, env, bundle).await?;
    }
    host.database.transaction(|db, _| {
        let mut p = checked(db, record)?;
        ensure!(
            p.0["thread"]["handoff"]["state"] == "departing",
            "Move is no longer active"
        );
        ensure!(
            records::read(db, LINKS, env)?.is_some_and(|r| r["linkedAt"] == record["linkedAt"]),
            "Link changed during transfer"
        );
        p.0["thread"]["handoff"]["confirmingImport"] = json!(true);
        let mut pending = record.clone();
        pending["request"] = input.clone();
        records::put(db, "moves", thread, &pending)?;
        p.save(db)
    })?;
    Ok(input)
}

async fn move_once(host: &Shared, record: &Value) -> Result<()> {
    if !activate(host, record)? {
        return Ok(());
    }
    let p = host.database.read(|db| checked(db, record))?;
    let t = &p.0["thread"];
    // Recheck restored handoffs before contacting a peer or packing files.
    managed::check_selection(host, t)?;
    let env = required(&t["handoff"], "environmentId")?;
    let link = stored(host, env)?;
    ensure!(
        link["linkedAt"] == record["linkedAt"],
        "The destination link changed. Check the destination before retrying."
    );
    let request = if let Some(saved) = record.get("request") {
        saved.clone()
    } else {
        prepare(host, t, &p.0, record, &link).await?
    };
    let id = import::import_id(&request["source"])?;
    let reply = tools::invoke(
        host,
        env,
        "t3_thread_import",
        request,
        s(t, "runtimeMode"),
        s(t, "interactionMode"),
        Some(t),
    )
    .await?;
    ensure!(
        reply["threadId"] == id && reply["projectId"] == t["handoff"]["projectId"],
        "Unexpected handoff response"
    );
    transition(host, record, "departed", json!(id))
}

async fn process(host: Shared, record: Value) -> (String, bool) {
    let thread = s(&record, "thread").to_owned();
    if let Err(error) = move_once(&host, &record).await {
        let current = host.database.record("moves", &thread).ok().flatten();
        if let Some(row) = current.filter(|r| r["handoffId"] == record["handoffId"]) {
            // Before the network call the move can fail normally. Once sent,
            // a lost reply must be confirmed with the exact same request.
            let uncertain = row["request"].is_object()
                && (error.downcast_ref::<Problem>().is_some_and(|e| {
                    matches!(e.reason, "unreachable" | "incompatible" | "disabled")
                }) || error.to_string().contains("Unexpected handoff response")
                    || record["request"].is_object()
                        && !error.to_string().starts_with("Linked environment: "));
            if uncertain {
                return (thread, true);
            }
            let message = error.to_string().chars().take(540).collect::<String>();
            let _ = transition(&host, &record, "failed", json!(message));
        }
    }
    (thread, false)
}

pub(crate) async fn service(host: Shared) {
    let mut events = host.database.changes.subscribe();
    let mut workers = JoinSet::new();
    let mut active = HashSet::new();
    let mut retries = std::collections::HashMap::new();
    let mut clock = tokio::time::interval(Duration::from_secs(10));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_cleanup = None;
    loop {
        events.borrow_and_update();
        if let Ok(pending) = host.database.list("moves") {
            for record in pending {
                let thread = s(&record, "thread").to_owned();
                if active.len() >= 3 || active.contains(&thread) {
                    continue;
                }
                if retries
                    .get(&thread)
                    .is_some_and(|at| *at > tokio::time::Instant::now())
                {
                    continue;
                }
                if record["request"].is_object() && !host.links_enabled() {
                    continue;
                }
                active.insert(thread);
                workers.spawn(process(host.clone(), record));
            }
        }
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            Some(outcome)=workers.join_next(),if !workers.is_empty()=>{
                if let Ok((thread,retry))=outcome{
                    active.remove(&thread);
                    if retry{retries.insert(thread,tokio::time::Instant::now()+Duration::from_secs(20));}
                    else{retries.remove(&thread);}
                }
            }
            changed=events.changed()=>if changed.is_err(){break;},
            _=clock.tick()=>{
                if last_cleanup.is_none_or(|ts:std::time::Instant|ts.elapsed()>Duration::from_secs(3600)){
                    last_cleanup=Some(std::time::Instant::now());
                    let _=import::cleanup(&host);
                }
            }
        }
    }
}
