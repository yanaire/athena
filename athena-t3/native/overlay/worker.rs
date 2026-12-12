//! Both local providers use the same thread binding and one-shot approval.
//! Claude uses the host's existing single-turn MCP channel. The Codex tool
//! lives in the app-server protocol, so it must not also appear in that list.
use super::Turn;
use crate::{Workspace, athena::connect_research};
use anyhow::{Result, ensure};
use athena_t3_native::{ToolResponse, provider};
use serde_json::{Value, json};

fn active(turn: &Turn) -> bool {
    turn.host.origin.is_empty() && turn.interaction == "default" && turn.driver == "codex"
}

pub(super) fn configure(turn: &Turn, thread: &mut Value) {
    if !active(turn) {
        return;
    }
    let instructions = thread["developerInstructions"].as_str().unwrap_or("");
    thread["developerInstructions"] = json!(format!("{instructions}\n{}", provider::INSTRUCTIONS));
    // The app-server carries dynamic tools across session resume. Only
    // thread/start accepts the dynamicTools field.
    if turn.session.is_none() {
        if thread["dynamicTools"].is_null() {
            thread["dynamicTools"] = json!([]);
        }
        if let Some(items) = thread["dynamicTools"].as_array_mut() {
            items.push(provider::definition());
        }
    }
}

async fn invoke(turn: &Turn, params: &Value, native: &str, current: Option<&str>) -> Result<Value> {
    ensure!(
        active(turn)
            && current.is_some_and(|id| !id.is_empty() && params["turnId"] == id)
            && params["threadId"] == native
            && params["tool"] == provider::NAME
            && params["namespace"].is_null()
            && params["callId"].as_str().is_some_and(|id| !id.is_empty()),
        "Athena needs the active local conversation and turn."
    );
    dispatch(turn, &params["arguments"]).await
}

pub(crate) fn for_claude(turn: &Turn) -> bool {
    turn.host.origin.is_empty() && turn.interaction == "default" && turn.driver == "claudeAgent"
}

pub(crate) async fn from_claude(turn: &Turn, input: &Value) -> Result<Value> {
    ensure!(
        for_claude(turn),
        "Athena requires a local Claude conversation in default mode."
    );
    dispatch(turn, input).await
}

async fn dispatch(turn: &Turn, input: &Value) -> Result<Value> {
    let call = provider::parse(input)?;
    let view = connect_research(Workspace(turn.host.clone()), &turn.thread).await?;
    match view.dispatch(&turn.run, call).await? {
        ToolResponse::Complete(value) => Ok(value),
        ToolResponse::AwaitingUser(prompt) => {
            let choice = turn
                .approval(
                    "athena",
                    prompt.message().to_owned(),
                    &[("decline", "거절"), ("accept", "이번 실행 승인")],
                )
                .await?;
            if choice != "accept" {
                prompt.decline();
                anyhow::bail!(
                    "The user declined this research step. Do not repeat it without a new request."
                );
            }
            prompt.approve().await
        }
    }
}

pub(super) async fn answer(
    turn: &Turn,
    params: &Value,
    native: &str,
    current: Option<&str>,
) -> Value {
    let (success, text) = match invoke(turn, params, native, current).await {
        Ok(result) => (true, result.to_string()),
        Err(error) => (false, error.to_string()),
    };
    json!({"success":success,"contentItems":[{"type":"inputText","text":text}]})
}
