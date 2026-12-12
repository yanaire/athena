//! T3-owned tools. Provider requests are scoped to the authenticated turn.
//! No tool can select its own caller or inherit a newer, broader mode.
use super::*;
use crate::{db::records, digest, id, now, worker::Turn};
use std::time::Duration;

mod issues;
mod projects;
mod pulls;
mod tasks;
mod threads;
mod worktree;
pub(crate) use tasks::delegated::{finish as finish_child, stop_tasks};

const THREADS: &[&str] = &[
    "t3_thread_list",
    "t3_thread_search",
    "t3_thread_read",
    "t3_thread_configure",
    "t3_thread_organize",
    "t3_thread_send",
    "t3_thread_interrupt",
    "t3_thread_update",
    "t3_queue",
    "t3_pending_request",
    "t3_thread_transfer",
];
const PROJECTS: &[&str] = &[
    "t3_project_list",
    "t3_project_read",
    "t3_project_create",
    "t3_project_update",
    "t3_project_delete",
    "t3_project_clone",
    "t3_environment_read",
    "t3_environment_preferences_update",
    "t3_mcp_servers_read",
    "t3_mcp_server_update",
    "t3_theme_read",
    "t3_theme_set",
    "t3_worktree_status",
    "t3_worktree_list",
];
const TASKS: &[&str] = &[
    "orchestrator_capabilities",
    "t3_thread_launch",
    "create_threads",
    "schedule_task",
    "list_scheduled_tasks",
    "delete_scheduled_task",
    "run_scheduled_task_now",
    "t3_workflow",
    "delegate_task",
    "task_status",
    "task_cancel",
];

pub(super) fn available(turn: &Turn, name: &str) -> bool {
    if let Some(session) = &turn.external {
        return remote::available(session, turn, name);
    }
    if name.starts_with("device_") {
        return turn.tools.device;
    }
    if name.starts_with("preview_") {
        return turn.tools.browser;
    }
    if matches!(name, "html_render" | "html_preview") {
        return true;
    }
    match name {
        "t3_thread_handoff"
        | "t3_environment_links"
        | "t3_environment_link"
        | "t3_environment_unlink" => turn.host.links_enabled(),
        "t3_submit_output" => turn.intent["outputSchema"].is_object(),
        "t3_background_wait" => turn.driver == "claudeAgent",
        "t3_workflow_stop"
        | "tool_search"
        | "send_to_user"
        | "t3_thread_wait"
        | "request_secret"
        | "t3_feedback"
        | "t3_worktree_handoff" => true,
        _ => {
            THREADS.contains(&name)
                || PROJECTS.contains(&name)
                || TASKS.contains(&name)
                || issues::NAMES.contains(&name)
                || pulls::NAMES.contains(&name)
                || http::UPLOADS.contains(&name)
        }
    }
}
fn rank(value: &str) -> Result<usize> {
    [
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access",
    ]
    .iter()
    .position(|v| *v == value)
    .context("Invalid runtime mode")
}
fn pick(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|k| v.get(*k).map(|v| ((*k).to_owned(), v.clone())))
            .collect(),
    )
}
fn merged(mut base: Value, extra: Value) -> Value {
    if !base.is_object() {
        base = json!({});
    }
    if let Some(map) = extra.as_object() {
        base.as_object_mut().unwrap().extend(map.clone());
    }
    base
}
fn derived_id(key: &str, tag: &str) -> String {
    let hash = digest(json!([key, tag]).to_string());
    format!(
        "{}-{}-4{}-a{}-{}",
        &hash[..8],
        &hash[8..12],
        &hash[13..16],
        &hash[17..20],
        &hash[20..32]
    )
}
fn small_u64(v: &Value, field: &str, fallback: u64, max: u64) -> usize {
    v[field].as_u64().unwrap_or(fallback).clamp(1, max) as usize
}
fn cursor(v: &Value) -> usize {
    v["cursor"].as_u64().unwrap_or_default() as usize
}
fn paged(name: &str, values: &[Value], input: &Value) -> Value {
    let from = cursor(input).min(values.len());
    let to = (from + small_u64(input, "limit", 40, 100)).min(values.len());
    json!({(name):&values[from..to],"nextCursor":(to<values.len()).then_some(to)})
}
fn link(host: &Host, t: &Value) -> String {
    let label = s(t, "title").replace(['[', ']', '\n', '\r', '\\'], " ");
    let thread = url::form_urlencoded::byte_serialize(s(t, "id").as_bytes()).collect::<String>();
    let environment = url::form_urlencoded::byte_serialize(host.database.environment.as_bytes())
        .collect::<String>();
    format!("[{label}](t3-thread://v2/{environment}/{thread})")
}

struct Call<'a> {
    turn: &'a Turn,
    host: &'a Host,
    caller: Value,
    input: &'a Value,
    name: &'a str,
    key: String,
    ceiling: usize,
    plan: bool,
}
impl<'a> Call<'a> {
    fn new(turn: &'a Turn, name: &'a str, input: &'a Value) -> Result<Self> {
        let host = &*turn.host;
        if let Some(env) = input["environmentId"].as_str() {
            ensure!(env == host.database.environment, "Unknown environment");
        }
        if let Some(session) = &turn.external {
            ensure!(
                session.permits("orchestration:read") && remote::available(session, turn, name),
                "External client lacks permission"
            );
            ensure!(
                !session.peer() || host.links_enabled(),
                "Linked environments disabled"
            );
            let project = input["projectId"]
                .as_str()
                .or(input["target"]["projectId"].as_str())
                .or(host.database.initial["bootstrapProjectId"].as_str())
                .context("Choose a project")?;
            let mut caller = json!({"projectId":project,"runtimeMode":turn.mode,"interactionMode":turn.interaction,"modelSelection":turn.selection});
            if let Some(origin) = session.link_origin(&turn.intent["linkLabel"]) {
                caller["linkOrigin"] = origin;
            }
            let ceiling = rank(&turn.mode)?;
            let plan = turn.interaction == "plan" || session.level() == "read-only";
            let key = if let Some(client) = input["clientRequestId"].as_str() {
                digest(json!([session.id, name, client]).to_string())
            } else {
                id()
            };
            let call = Self {
                turn,
                host,
                caller,
                input,
                name,
                key,
                ceiling,
                plan,
            };
            call.guard()?;
            return Ok(call);
        }
        let caller = host.database.read(|db| {
            let row = Projection::load(db, &turn.thread)?;
            ensure!(
                row.row("runs", &turn.run)?["completedAt"].is_null()
                    && row.0["thread"]["archivedAt"].is_null()
                    && row.0["thread"]["providerInstanceId"] == turn.provider,
                "This caller is no longer active"
            );
            Ok(row.0["thread"].clone())
        })?;
        let mut ceiling = rank(&turn.mode)?.min(rank(required(&caller, "runtimeMode")?)?);
        if remote::fenced(&caller) {
            ceiling = ceiling.min(rank(s(&caller["linkOrigin"], "access")).unwrap_or(0));
        }
        let plan = turn.interaction == "plan" || caller["interactionMode"] == "plan";
        let key = if let Some(client) = input["clientRequestId"].as_str() {
            digest(json!([turn.thread, name, client]).to_string())
        } else {
            id()
        };
        let call = Self {
            turn,
            host,
            caller,
            input,
            name,
            key,
            ceiling,
            plan,
        };
        call.guard()?;
        Ok(call)
    }
    fn guard(&self) -> Result<()> {
        if remote::fenced(&self.caller) {
            ensure!(
                !matches!(
                    self.name,
                    "t3_project_create"
                        | "t3_project_update"
                        | "t3_project_delete"
                        | "t3_project_clone"
                        | "t3_theme_set"
                        | "t3_environment_preferences_update"
                        | "t3_mcp_server_update"
                        | "schedule_task"
                        | "delete_scheduled_task"
                        | "run_scheduled_task_now"
                        | "t3_environment_link"
                        | "t3_environment_unlink"
                        | "t3_thread_handoff"
                        | "create_issue"
                        | "comment_on_issue"
                        | "set_issue_state"
                        | "pull_request_create"
                        | "pull_request_update"
                        | "pull_request_respond"
                        | "pull_request_review"
                        | "pull_request_merge"
                        | "ci_rerun"
                ),
                "The linked environment cannot change shared resources at this access level"
            );
        }
        Ok(())
    }
    fn full(&self) -> Result<()> {
        ensure!(
            self.ceiling == 3 && !self.plan,
            "This operation requires full access and default interaction mode"
        );
        Ok(())
    }
    fn may_write(&self) -> Result<()> {
        ensure!(!self.plan, "Unavailable in plan mode");
        Ok(())
    }
    fn limits(&self, mode: &str, interaction: &str) -> Result<()> {
        ensure!(
            rank(mode)? <= self.ceiling
                && matches!(interaction, "default" | "plan")
                && (!self.plan || interaction == "plan"),
            "The target exceeds this caller's permissions"
        );
        Ok(())
    }
    fn thread_id(&self) -> &str {
        self.input["threadId"].as_str().unwrap_or(&self.turn.thread)
    }
    fn project_id(&self) -> Result<&str> {
        self.input["projectId"]
            .as_str()
            .or(self.caller["projectId"].as_str())
            .context("Missing project")
    }
    fn projection(&self, id: &str, write: bool) -> Result<Projection> {
        let p = self.host.database.read(|db| Projection::load(db, id))?;
        if write {
            let t = &p.0["thread"];
            if remote::fenced(&self.caller) {
                ensure!(
                    remote::fenced(t)
                        && t["linkOrigin"]["sessionId"] == self.caller["linkOrigin"]["sessionId"],
                    "A linked caller may only change threads started by the same link"
                );
            }
            self.limits(required(t, "runtimeMode")?, required(t, "interactionMode")?)?;
        }
        Ok(p)
    }
    fn dispatch(&self, target: &str, kind: &str, fields: Value) -> Result<Value> {
        self.host.command(
            "orchestration.dispatchCommand",
            &merged(
                fields,
                json!({"threadId":target,"type":kind,"commandId":self.key}),
            ),
        )
    }
    fn answer(&self) -> Result<Value> {
        self.host.database.transaction(|db, _| {
            let mut p = Projection::load(db, &self.turn.thread)?;
            let row = p.row("runs", &self.turn.run)?;
            ensure!(row["completedAt"].is_null(), "Run ended");
            let result = if self.name == "send_to_user" {
                let text = required(self.input, "message")?;
                p.assistant(&self.turn.run, &id(), text, false)?;
                json!({"sentMessage":text,"message":"Shown to the user. Don't repeat it."})
            } else {
                let value: Value = serde_json::from_str(required(self.input, "json")?)?;
                p.submit_output(&self.turn.run, &value)?;
                json!({"runId":self.turn.run})
            };
            p.save(db)?;
            Ok(result)
        })
    }
    fn run(&self) -> Result<Value> {
        match self.name {
            "tool_search" => Ok(catalog::search(self.turn, required(self.input, "query")?)),
            "send_to_user" | "t3_submit_output" => self.answer(),
            "t3_workflow_stop" => {
                self.may_write()?;
                self.projection(self.thread_id(), true)?;
                self.host.stop_workflow(self.input)?;
                Ok(json!({"stopped":true}))
            }
            "t3_background_wait" => self.host.await_background(self.turn, self.input),
            "t3_feedback" => self.host.submit_feedback(Some(self.turn), self.input),
            name if THREADS.contains(&name) => self.threads(),
            name if PROJECTS.contains(&name) => self.projects(),
            name if TASKS.contains(&name) => self.tasks(),
            name if issues::NAMES.contains(&name) => self.issues(),
            name if pulls::NAMES.contains(&name) => self.pulls(),
            _ => bail!("Unknown T3 Code tool"),
        }
    }
}
pub(super) fn check_caller(turn: &Turn) -> Result<()> {
    Call::new(turn, "", &Value::Null)?;
    Ok(())
}
pub(super) fn send_files(turn: &Turn, input: &Value) -> Result<Value> {
    let call = Call::new(turn, "t3_thread_send_attachments", input)?;
    let p = call.projection(required(input, "threadId")?, true)?;
    call.send(&p, rows(input, "attachments"))
}
pub(super) async fn invoke(turn: &Turn, name: &str, input: Value) -> Result<Value> {
    if name.starts_with("device_") {
        let call = Call::new(turn, name, &input)?;
        ensure!(
            turn.external.is_none()
                && turn.tools.device
                && crate::device::available(&turn.host.database.settings()?, &call.caller),
            "Device access is disabled"
        );
        if matches!(name, "device_open" | "device_close") {
            call.may_write()?;
        }
        let result = crate::device::invoke(turn, name, &input).await?;
        let live = Call::new(turn, name, &input)?;
        ensure!(
            crate::device::available(&turn.host.database.settings()?, &live.caller),
            "Device access revoked"
        );
        return Ok(result);
    }
    if matches!(name, "html_render" | "html_preview") {
        let call = Call::new(turn, name, &input)?;
        ensure!(
            turn.external.is_none() && !remote::fenced(&call.caller),
            "HTML tools are unavailable to linked callers"
        );
        return crate::preview::html::invoke(turn, name, &input, call.ceiling == 3 && !call.plan)
            .await;
    }
    if name.starts_with("preview_") {
        let call = Call::new(turn, name, &input)?;
        ensure!(
            turn.external.is_none()
                && turn.tools.browser
                && crate::preview::agent::enabled(&turn.host.database.settings()?, &call.caller),
            "Browser tools disabled for this turn"
        );
        return crate::preview::agent::invoke(turn, name, &input, call.ceiling == 3 && !call.plan)
            .await;
    }
    let links = matches!(
        name,
        "t3_thread_handoff"
            | "t3_environment_links"
            | "t3_environment_link"
            | "t3_environment_unlink"
    );
    let target = input["environmentId"]
        .as_str()
        .filter(|id| *id != turn.host.database.environment);
    if links || target.is_some() {
        ensure!(
            turn.external.is_none(),
            "External clients cannot use this environment's links"
        );
        let mut local = input.clone();
        local
            .as_object_mut()
            .context("Invalid arguments")?
            .remove("environmentId");
        let call = Call::new(turn, name, &local)?;
        ensure!(
            call.caller["linkOrigin"].is_null() || call.caller["linkOrigin"]["adopted"] == true,
            "A linked thread cannot use other links"
        );
        let host = &turn.host;
        ensure!(host.links_enabled(), "Linked environments disabled");
        match name {
            "t3_thread_handoff" => {
                call.may_write()?;
                return crate::peer::handoff::propose(turn, &input, &call.key);
            }
            "t3_environment_links" => return crate::peer::tools::overview(host).await,
            "t3_environment_link" => {
                call.full()?;
                return crate::peer::ask(turn, &input, &call.key);
            }
            "t3_environment_unlink" => {
                call.full()?;
                let id = required(&input, "environmentId")?;
                return Ok(merged(
                    crate::peer::unlink(host, id).await?,
                    json!({"environmentId":id}),
                ));
            }
            _ => {}
        }
        let limit = [
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ][call.ceiling];
        let env = target.context("Missing environment")?;
        let interaction = if call.plan { "plan" } else { "default" };
        let mut sent = crate::peer::tools::invoke(
            host,
            env,
            name,
            local.clone(),
            limit,
            interaction,
            Some(&call.caller),
        )
        .await?;
        if name == "t3_thread_send" {
            crate::peer::delegate::follow_up(turn, env, &local, &mut sent, limit, interaction)?;
        }
        return Ok(sent);
    }
    if let Some(session) = &turn.external {
        let call = Call::new(turn, name, &input)?;
        if matches!(
            name,
            "t3_attachment_prepare_upload" | "t3_attachment_discard"
        ) {
            return crate::peer::import::upload(turn, name, &input);
        }
        if name == "t3_thread_import" {
            call.limits(
                input["runtimeMode"].as_str().unwrap_or(&turn.mode),
                input["interactionMode"]
                    .as_str()
                    .unwrap_or(&turn.interaction),
            )?;
            let worker = turn.clone();
            return tokio::task::spawn_blocking(move || {
                crate::peer::import::receive(&worker, &input)
            })
            .await?;
        }
        for attachment in rows(&input, "attachments").iter().chain(
            rows(&input, "threads")
                .iter()
                .flat_map(|v| rows(v, "attachments")),
        ) {
            crate::peer::import::verify_upload(&turn.host, session, required(attachment, "id")?)?;
        }
        if name == "t3_thread_send_attachments" {
            return send_files(turn, &input);
        }
    }
    if name == "delegate_task"
        && input["target"]["environmentId"]
            .as_str()
            .is_some_and(|env| env != turn.host.database.environment)
    {
        let call = Call::new(turn, name, &input)?;
        ensure!(turn.host.links_enabled(), "Linked environments disabled");
        let mode = [
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ][call.ceiling];
        let interaction = if call.plan { "plan" } else { "default" };
        call.limits(
            input["runtimeMode"]
                .as_str()
                .filter(|v| *v != "inherit")
                .unwrap_or(mode),
            input["interactionMode"]
                .as_str()
                .filter(|v| *v != "inherit")
                .unwrap_or(interaction),
        )?;
        return crate::peer::delegate::launch(
            turn,
            &call.caller,
            &input,
            &derived_id(&call.key, "task-0"),
            mode,
            interaction,
        )
        .await;
    }
    if name == "t3_worktree_handoff" {
        return worktree::move_thread(turn, input).await;
    }
    if name == "request_secret" {
        let call = Call::new(turn, name, &input)?;
        return crate::secrets::request(turn, &input, &call.key).await;
    }
    if name == "pull_request_create" {
        return pulls::create(turn, input).await;
    }
    if name == "t3_thread_wait" {
        return threads::wait(turn, &input).await;
    }
    let (worker, method) = (turn.clone(), name.to_owned());
    let wait = if name == "delegate_task" && input["mode"] == "wait" {
        Some(input.clone())
    } else {
        None
    };
    let result =
        tokio::task::spawn_blocking(move || Call::new(&worker, &method, &input)?.run()).await??;
    if let Some(options) = wait {
        let request = json!({"threadId":result["childThreadId"],"runId":result["childRunId"],"timeoutMs":options["timeoutMs"]});
        let waited = threads::wait(turn, &request).await?;
        let status = json!({"taskId":result["taskId"]});
        if flag(&waited, "timedOut") || flag(&waited, "needsInput") {
            tasks::delegated::wait_timeout(
                &turn.host,
                required(&result, "childThreadId")?,
                &turn.thread,
            )?;
        }
        let mut outcome = Call::new(turn, "task_status", &status)?.tasks()?;
        outcome["waitTimedOut"] = waited["timedOut"].clone();
        return Ok(outcome);
    }
    Ok(result)
}
