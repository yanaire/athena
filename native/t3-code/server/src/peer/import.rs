//! Receiving side of a move. The source triple deterministically names one
//! checkout, one transcript and at most one continuation run across retries.
use super::*;
use crate::{db::Projection, worker::Turn};
use std::path::Path;
const UPLOADS: &str = "external-uploads";

pub(crate) fn import_id(source: &Value) -> Result<String> {
    let sender = required(source, "environmentId")?;
    let thread = required(source, "threadId")?;
    let handoff = required(source, "handoffId")?;
    ensure!(
        [sender, thread, handoff]
            .iter()
            .all(|id| !id.contains(char::is_control) && id.len() <= 512)
            && handoff.len() <= 128,
        "Invalid handoff origin"
    );
    Ok(format!(
        "thread:import:{}",
        &crate::digest(format!("{sender}\n{thread}\n{handoff}"))[..32]
    ))
}
pub(crate) fn verify_upload(host: &Host, session: &Session, id: &str) -> Result<()> {
    let entry = host
        .database
        .record(UPLOADS, id)?
        .context("Missing upload")?;
    ensure!(
        entry["owner"] == session.id
            && entry["expires"]
                .as_i64()
                .is_some_and(|end| end > OffsetDateTime::now_utc().unix_timestamp()),
        "Upload has expired or belongs to another session"
    );
    Ok(())
}

pub(crate) fn discard(host: &Host, id: &str) -> Result<()> {
    host.assets("attachments.delete", &json!({"attachmentId":id}))?;
    host.database.delete(UPLOADS, id)?;
    Ok(())
}

pub(crate) fn upload(turn: &Turn, name: &str, input: &Value) -> Result<Value> {
    let host = &turn.host;
    let session = turn.external.as_ref().context("No external client")?;
    ensure!(
        session.permits("orchestration:operate"),
        "Cannot upload files"
    );
    if name == "t3_attachment_discard" {
        let id = required(input, "attachmentId")?;
        verify_upload(host, session, id)?;
        discard(host, id)?;
        return Ok(json!({}));
    }
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let mut upload = host.assets("attachments.createUploadUrl", &input["upload"])?;
    let id = required(&upload, "attachmentId")?;
    host.database.edit_records(|db| {
        let pending = records::list(db, UPLOADS)?;
        ensure!(
            pending
                .iter()
                .filter(|v| v["owner"] == session.id
                    && v["expires"].as_i64().is_some_and(|end| end > now))
                .count()
                < 32,
            "Too many pending uploads"
        );
        records::put(
            db,
            UPLOADS,
            id,
            &json!({"id":id,"owner":session.id,"expires":now+3600}),
        )
    })?;
    if let Some(base) = host.connection_origin() {
        upload["uploadUrl"] = json!(format!("{base}{}", s(&upload, "relativeUrl")));
    }
    Ok(upload)
}

pub(super) fn cleanup(host: &Host) -> Result<()> {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    for row in host.database.list(UPLOADS)? {
        if row["expires"].as_i64().is_none_or(|end| end <= now) {
            discard(host, required(&row, "id")?)?;
        }
    }
    Ok(())
}

pub(crate) fn receive(turn: &Turn, input: &Value) -> Result<Value> {
    let host = &turn.host;
    let session = turn
        .external
        .as_ref()
        .filter(|s| s.peer() && s.permits("orchestration:operate"))
        .context("An active peer link is required")?;
    ensure!(host.links_enabled(), disabled());
    let source = &input["source"];
    let thread = import_id(source)?;
    if let Some(sender) = turn.intent.get("sender") {
        ensure!(
            sender["threadId"] == source["threadId"]
                && sender["environmentId"] == source["environmentId"],
            "Linked sender does not match the import"
        );
    }
    let project = required(input, "projectId")?;
    let _lock = host.worktree_lock.lock().map_err(|_| storage())?;
    if let Ok(existing) = host.database.detail(&thread) {
        let p = &existing["projection"];
        ensure!(
            p["thread"]["projectId"] == project
                && p["thread"]["linkOrigin"]["sessionId"] == session.id,
            "Existing handoff belongs to a different link or project"
        );
        return Ok(
            json!({"threadId":thread,"projectId":project,"created":false,"runId":p["runs"][0]["id"]}),
        );
    }
    let name = required(input, "title")?;
    ensure!(name.chars().count() <= 512, "Title is too long");
    let root = host.project_root(&host.project(project)?)?;
    let mut fields = json!({"createdBy":"agent","creationSource":"mcp","title":name,"modelSelection":input["modelSelection"],
        "interactionMode":input["interactionMode"].as_str().unwrap_or(&turn.interaction),
        "runtimeMode":input["runtimeMode"].as_str().unwrap_or(&turn.mode),"branch":input["branch"]});
    managed::check_selection(host, &fields)?;
    let mut checkout = None;
    let mut consumed = None;
    if let Some(bundle) = input.get("bundle") {
        ensure!(
            input["worktreePath"].is_null(),
            "A bundle needs a fresh worktree"
        );
        let id = required(bundle, "attachmentId")?;
        verify_upload(host, session, id)?;
        let (file, metadata) = host.attachment(id)?;
        ensure!(
            metadata["type"] == "file" && metadata["mimeType"] == "application/x-git-bundle",
            "Expected a Git bundle"
        );
        let _git = host.git_lock.lock().map_err(|_| storage())?;
        let result = git::unpack(
            &root,
            &host.state.join("worktrees"),
            required(source, "handoffId")?,
            &file,
            bundle,
        )?;
        fields["worktreePath"] = json!(result.path);
        fields["branch"] = json!(result.branch);
        checkout = Some(result);
        consumed = Some(id);
    } else if let Some(path) = input["worktreePath"].as_str() {
        let dir = host.roots.resolve(Path::new(path))?;
        let worktrees = crate::git::Repo::new(&root).run(&["worktree", "list", "--porcelain"])?;
        ensure!(
            worktrees
                .lines()
                .filter_map(|s| s.strip_prefix("worktree "))
                .any(|p| Path::new(p) == dir),
            "This checkout is outside the selected repository"
        );
        fields["worktreePath"] = json!(dir);
    }
    let mut p = Projection::new(&thread, project, &fields)?;
    p.0["thread"]["linkOrigin"] = session
        .link_origin(&turn.intent["linkLabel"])
        .context("Missing link")?;
    crate::sessions::populate_import(
        &mut p,
        &thread,
        input["messages"]
            .as_array()
            .context("Missing message history")?,
    )?;
    ensure!(
        host.links_enabled() && session.permits("orchestration:operate"),
        "Link access revoked"
    );
    let result=host.database.transaction(|db,_|{
        ensure!(host.project_root(&crate::db::project(db,project)?)?==root,"Project changed");
        let settings=crate::config::providers::stored(db)?;
        let driver=crate::config::providers::driver(&settings,required(&p.0["thread"],"providerInstanceId")?)?;
        ensure!(crate::config::providers::modes(&driver).contains(&required(&fields,"runtimeMode")?),"Unsupported provider mode");
        p.insert(db)?;
        let mut run=None;
        if let Some(prompt)=input["continuationPrompt"].as_str().filter(|s|!s.trim().is_empty()){
            run=Some(p.enqueue(db,&json!({"messageId":format!("{thread}:continue"),"text":prompt,"createdBy":"agent","creationSource":"mcp",
                "linkedSender":{"environmentId":source["environmentId"],"threadId":source["threadId"],"title":name},"attachments":[]}),&Value::Null)?);
            p.save(db)?;
        }
        Ok(json!({"threadId":thread,"projectId":project,"created":true,"runId":run}))
    })?;
    if let Some(mut landing) = checkout {
        landing.keep();
    }
    if let Some(id) = consumed {
        let _ = discard(host, id);
    }
    host.jobs.notify_one();
    Ok(result)
}
