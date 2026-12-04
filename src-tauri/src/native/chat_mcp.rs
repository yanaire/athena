//! Explicit operator calls to previously approved loopback MCP tools.
use super::{emit_to_native, host, research_api::workflow, Reservation, Result};
use athena_core::EngineError;
use athena_storage::{http_mcp::McpRegistration, publication::Receipt, DesktopStore};
use athena_tooling::http_mcp::{self, HttpMcpPin};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fmt::Write, future::Future, time::Duration};
use tauri::AppHandle;

const MAX_PREVIEW_ARGUMENTS: usize = 768;
const MAX_PREVIEW_ENDPOINT: usize = 240;
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolChoice {
    server_id: String,
    registration_sha256: String,
    endpoint: String,
    tool: String,
    input_schema: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CallRequest {
    server_id: String,
    registration_sha256: String,
    tool: String,
    arguments: Value,
}

#[derive(Serialize)]
pub(crate) struct Published {
    receipt: Receipt,
}

struct RegisteredTarget {
    registration: McpRegistration,
    pin: HttpMcpPin,
}

fn out_of_scope() -> EngineError {
    EngineError::new(
        "mcp_chat_endpoint_unsupported",
        "Chat can call approved local HTTP MCP tools without credentials.",
    )
}

fn encoding() -> EngineError {
    EngineError::new(
        "mcp_invalid_record",
        "Could not read the MCP registration or result.",
    )
}

fn target(registration: McpRegistration) -> Result<RegisteredTarget> {
    let pin: HttpMcpPin =
        serde_json::from_value(registration.pin.clone()).map_err(|_| encoding())?;
    let config = &pin.config;
    if config.endpoint.len() > MAX_PREVIEW_ENDPOINT || !config.is_unauthenticated_loopback_http() {
        return Err(out_of_scope());
    }
    Ok(RegisteredTarget { registration, pin })
}

fn tools(store: &DesktopStore, project: &str, session: &str) -> Result<Vec<ToolChoice>> {
    workflow::require_selection(store, project, session)?;
    let mut choices = Vec::new();
    for registration in store.list_http_mcp(project)? {
        let target = match target(registration) {
            Ok(target) => target,
            Err(error) if error.code == "mcp_chat_endpoint_unsupported" => continue,
            Err(error) => return Err(error),
        };
        choices.extend(
            target
                .pin
                .tools
                .into_iter()
                .map(|(tool, definition)| ToolChoice {
                    server_id: target.registration.id.clone(),
                    registration_sha256: target.registration.sha256.clone(),
                    endpoint: target.pin.config.endpoint.clone(),
                    tool,
                    input_schema: definition.input_schema,
                }),
        );
    }
    Ok(choices)
}

fn confirmation(endpoint: &str, request: &CallRequest) -> Result<String> {
    let arguments_too_large = || {
        EngineError::new(
            "mcp_chat_arguments_too_large",
            "Enter arguments that fit in the native approval dialog (at most 768 displayed JSON bytes).",
        )
    };
    if !request.arguments.is_object() {
        return Err(EngineError::new(
            "mcp_invalid_arguments",
            "Enter a JSON arguments object.",
        ));
    }
    let json = request.arguments.to_string();
    if json.len() > MAX_PREVIEW_ARGUMENTS {
        return Err(arguments_too_large());
    }
    // Represent Unicode as reversible JSON escapes so invisible and bidirectional characters stay visible.
    let mut displayed = String::new();
    for unit in json.encode_utf16() {
        if matches!(unit, 0x20..=0x7e) {
            displayed.push(char::from(unit as u8));
        } else {
            write!(displayed, "\\u{unit:04x}").map_err(|_| encoding())?;
        }
    }
    if displayed.len() > MAX_PREVIEW_ARGUMENTS {
        return Err(arguments_too_large());
    }
    Ok(format!(
        "Run the MCP tool {} once?\n\nEndpoint: {endpoint}\nArguments: {displayed}\n\nThis sends these arguments to the endpoint and can change its state. The arguments and observed result are saved in this conversation.",
        request.tool
    ))
}

async fn approve<F: Future<Output = Result<()>>>(
    store: &DesktopStore,
    project: &str,
    session: &str,
    request: &CallRequest,
    confirm: impl FnOnce(String) -> F,
) -> Result<RegisteredTarget> {
    workflow::require_selection(store, project, session)?;
    let target =
        target(store.http_mcp(project, &request.server_id, &request.registration_sha256)?)?;
    let message = confirmation(&target.pin.config.endpoint, request)?;
    target
        .pin
        .validate_arguments(&request.tool, &request.arguments)?;
    confirm(message).await?;
    Ok(target)
}

#[tauri::command]
pub(crate) async fn native_chat_mcp_tools(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<Vec<ToolChoice>> {
    tools(&host(&app)?.store, &project_id, &session_id)
}

#[tauri::command]
pub(crate) async fn native_chat_mcp_call(
    app: AppHandle,
    project_id: String,
    session_id: String,
    request: CallRequest,
) -> Result<Published> {
    let owner = host(&app)?;
    let _approval = owner.chat_mcp_approval.try_lock().map_err(|_| {
        EngineError::new(
            "mcp_chat_busy",
            "Finish the current MCP action before starting another.",
        )
    })?;
    let target = approve(
        &owner.store,
        &project_id,
        &session_id,
        &request,
        |message| workflow::confirm(&app, message),
    )
    .await?;
    let label = format!("Run MCP tool {}", request.tool);
    let task = workflow::start(&app, &owner, &project_id, &session_id, &label)?;
    let audit_id = task.run.clone();
    // The transport's borrowing protocol future stays on one worker after Tauri hands off the action.
    tauri::async_runtime::spawn_blocking(move || {
        let result = tauri::async_runtime::block_on(invoke_confirmed(
            &task.host.store,
            &project_id,
            &task,
            target,
            request,
        ));
        match result {
            Ok((receipt, event, outcome)) => {
                emit_to_native(app)(&project_id, &event);
                outcome.map(|_| Published { receipt })
            }
            Err(error) => workflow::finish(&app, &project_id, &task, &label, Err(error)),
        }
    })
    .await
    .map_err(|_| {
        EngineError::new(
            "mcp_chat_worker_failed",
            format!(
                "The local MCP worker stopped. Review dispatch audit {audit_id} before retrying."
            ),
        )
    })?
}

async fn invoke_confirmed(
    store: &DesktopStore,
    project: &str,
    task: &Reservation,
    target: RegisteredTarget,
    request: CallRequest,
) -> Result<(Receipt, athena_core::Event, Result<()>)> {
    let session = &task.session;
    let run = &task.run;
    workflow::require_selection(store, project, session)?;
    store.http_mcp(
        project,
        &target.registration.id,
        &target.registration.sha256,
    )?;
    let mut prepared = false;
    let invocation = http_mcp::invoke(
        &target.pin,
        &request.tool,
        &request.arguments,
        None,
        CALL_TIMEOUT,
        &task.cancel,
        || {
            store.prepare_chat_http_mcp_call(
                project,
                session,
                run,
                &target.registration,
                &request.tool,
                request.arguments.clone(),
            )?;
            prepared = true;
            Ok(())
        },
    )
    .await;
    if !prepared {
        return Err(invocation.result.err().unwrap_or_else(encoding));
    }
    let mut record = json!({
        "format":"athena-mcp-call", "version":1, "source":"chat", "projectId":project,
        "sessionId":session, "callId":run, "server":target.registration.id,
        "endpoint":target.pin.config.endpoint, "serverIdentity":{
            "name":target.pin.server_name, "version":target.pin.server_version
        }, "protocolVersion":target.pin.protocol_version, "tool":request.tool,
        "registrationSha256":target.registration.sha256,
        "schemaSha256":target.pin.tools[&request.tool].schema_sha256, "arguments":request.arguments,
        "sessionTermination":invocation.termination, "operatorApproval":true,
    });
    let (status, outcome) = match invocation.result {
        Ok(result) => {
            record["result"] = result;
            ("completed", Ok(()))
        }
        Err(mut error) => {
            record["errorCode"] = json!(error.code);
            let status = if matches!(error.code, "mcp_tool_failed" | "mcp_remote_error") {
                "remote_failure"
            } else {
                error.message.push_str(" The remote outcome is unknown.");
                "outcome_unknown"
            };
            error.message.push_str(&format!(" Call audit {run}."));
            (status, Err(error))
        }
    };
    record["status"] = json!(status);
    let summary = format!("MCP tool {} completed", request.tool);
    let bytes = serde_json::to_vec(&record).map_err(|_| encoding())?;
    let (receipt, event) = store
        .finish_chat_http_mcp_call(
            project,
            session,
            run,
            status,
            &bytes,
            outcome.as_ref().map(|()| summary.as_str()),
        )
        .map_err(|mut error| {
            error
                .message
                .push_str(&format!(" Review dispatch audit {run} before retrying."));
            error
        })?;
    Ok((receipt, event, outcome))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::native::{test_http, NativeHost};
    use athena_runtime::CancellationToken;
    use athena_tooling::http_mcp::HttpMcpConfig;
    use std::{io::Write, net::TcpListener, thread};

    fn request(arguments: Value) -> CallRequest {
        CallRequest {
            server_id: "fixture".into(),
            registration_sha256: "a".repeat(64),
            tool: "double".into(),
            arguments,
        }
    }

    #[test]
    fn approval_preview_contains_reversible_arguments_and_rejects_oversized_values() {
        let endpoint = "http://127.0.0.1:8080/mcp";
        let original = json!({"unicode": "가😀\u{202e}", "newline": "hello\nworld"});
        let message = confirmation(endpoint, &request(original.clone())).unwrap();
        assert!(message.contains(endpoint) && message.contains("tool double"));
        let displayed = message
            .lines()
            .find_map(|line| line.strip_prefix("Arguments: "))
            .unwrap();
        assert!(displayed.is_ascii());
        assert_eq!(serde_json::from_str::<Value>(displayed).unwrap(), original);
        assert_eq!(
            confirmation(endpoint, &request(json!({"value":"가".repeat(200)})))
                .unwrap_err()
                .code,
            "mcp_chat_arguments_too_large"
        );
        assert_eq!(
            confirmation(endpoint, &request(json!([5])))
                .unwrap_err()
                .code,
            "mcp_invalid_arguments"
        );
        assert!(serde_json::from_value::<CallRequest>(json!({
            "serverId":"fixture", "registrationSha256":"a".repeat(64), "tool":"double",
            "arguments":{}, "operatorApproved":true
        }))
        .is_err());
    }

    #[test]
    fn approved_loopback_call_publishes_validated_content_and_journal_atomically() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for method in [
                "initialize",
                "notifications/initialized",
                "tools/list",
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/call",
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/call",
            ] {
                let (mut socket, bytes) = test_http::request(&listener, "/mcp");
                let request: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(request["method"], method);
                let result = match method {
                    "initialize" => {
                        json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"Local fixture","version":"1"}})
                    }
                    "notifications/initialized" => {
                        socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                        continue;
                    }
                    "tools/list" => json!({"tools":[{"name":"double","inputSchema":{
                        "type":"object","properties":{"value":{"type":"integer"}},
                        "required":["value"],"additionalProperties":false
                    }}]}),
                    "tools/call" => {
                        let value = request["params"]["arguments"]["value"].as_i64().unwrap();
                        assert_eq!(
                            request["params"],
                            json!({"name":"double","arguments":{"value":value}})
                        );
                        if value == 23 {
                            // The server received the call and lost its response.
                            continue;
                        }
                        assert_eq!(value, 17);
                        json!({"content":[{"type":"text","text":(value * 2).to_string()}]})
                    }
                    _ => unreachable!(),
                };
                let body = json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let host = NativeHost::open(
            &dir.path().join("private/workspace.sqlite"),
            None,
            "http://127.0.0.1:1",
        )
        .unwrap();
        let store = &host.store;
        store.create_project("p", "Project").unwrap();
        store.create_session("p", "other", "Other").unwrap();
        store.create_session("p", "s", "Selected").unwrap();
        tauri::async_runtime::block_on(async {
            let pin = http_mcp::discover(
                HttpMcpConfig {
                    endpoint: endpoint.clone(),
                    tool_names: vec!["double".into()],
                    bearer_origin: None,
                },
                None,
                CALL_TIMEOUT,
                &CancellationToken::new(),
            )
            .await
            .result
            .unwrap();
            let registration = store
                .save_http_mcp("p", "fixture", json!(pin), None)
                .unwrap();
            let mut remote = pin.clone();
            remote.config.endpoint = "https://example.invalid/mcp".into();
            store
                .save_http_mcp("p", "remote", json!(remote), None)
                .unwrap();
            let listed = tools(store, "p", "s").unwrap();
            assert_eq!(
                serde_json::to_value(listed).unwrap(),
                json!([{
                    "serverId":"fixture", "registrationSha256":registration.sha256,
                    "endpoint":endpoint, "tool":"double", "inputSchema":pin.tools["double"].input_schema,
                }])
            );
            let snapshot = host.snapshot(store.selection().unwrap()).unwrap();
            assert_eq!(
                serde_json::to_value(snapshot).unwrap()["capabilities"]["chatMcp"],
                true
            );
            assert_eq!(
                tools(store, "p", "other").err().unwrap().code,
                "research_selection_changed"
            );
            assert_eq!(
                target(
                    store
                        .http_mcp("p", "remote", &store.list_http_mcp("p").unwrap()[1].sha256)
                        .unwrap()
                )
                .err()
                .unwrap()
                .code,
                "mcp_chat_endpoint_unsupported"
            );
            assert_eq!(
                pin.validate_arguments("double", &json!({"unknown":17}))
                    .unwrap_err()
                    .code,
                "mcp_invalid_arguments"
            );
            let mut submitted = request(json!({"value":17}));
            submitted
                .registration_sha256
                .clone_from(&registration.sha256);
            let refused = approve(store, "p", "s", &submitted, |_| {
                std::future::ready(Err(EngineError::new("approval_declined", "Declined")))
            })
            .await;
            assert_eq!(refused.err().unwrap().code, "approval_declined");
            assert_eq!(store.journal().last_seq("s").unwrap(), 0);
            let target = approve(store, "p", "s", &submitted, |message| {
                assert!(message.contains(&endpoint));
                assert!(message.contains("{\"value\":17}"));
                std::future::ready(Ok(()))
            })
            .await
            .unwrap();

            let task = host.reserve("s").unwrap();
            store
                .journal()
                .begin_run("s", &task.run, "Call approved MCP tool")
                .unwrap();
            let failed_commit = store.finish_chat_http_mcp_call(
                "p",
                "s",
                &task.run,
                "completed",
                b"{}",
                Ok("No audit"),
            );
            assert_eq!(failed_commit.unwrap_err().code, "mcp_invalid_record");
            assert_eq!(store.journal().last_seq("s").unwrap(), 1);
            assert!(store
                .publications_page("p", None)
                .unwrap()
                .editions
                .is_empty());
            store.select_session("p", "other").unwrap();
            assert_eq!(
                store
                    .prepare_chat_http_mcp_call(
                        "p",
                        "s",
                        &task.run,
                        &registration,
                        "double",
                        json!({"value":17})
                    )
                    .unwrap_err()
                    .code,
                "research_selection_changed"
            );
            assert_eq!(
                store.http_mcp_audit("p", &task.run).err().unwrap().code,
                "mcp_audit_not_found"
            );
            store.select_session("p", "s").unwrap();

            let (receipt, terminal, outcome) =
                invoke_confirmed(store, "p", &task, target, submitted)
                    .await
                    .unwrap();
            outcome.unwrap();
            assert_eq!(terminal.kind, "run.completed");
            assert_eq!(
                serde_json::to_value(Published {
                    receipt: receipt.clone()
                })
                .unwrap(),
                json!({"receipt":receipt})
            );
            assert_eq!(
                terminal.payload["workflowReceipt"]["editions"],
                json!([receipt])
            );
            assert_eq!(receipt.session.as_deref(), Some("s"));
            assert_eq!(receipt.run.as_deref(), Some(task.run.as_str()));
            assert_eq!(
                store
                    .http_mcp_audit("p", &task.run)
                    .unwrap()
                    .receipt
                    .as_ref(),
                Some(&receipt)
            );
            let (saved, bytes) = store
                .publication("p", &receipt.name, receipt.version)
                .unwrap();
            assert_eq!(saved, receipt);
            let record: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(record["endpoint"], endpoint);
            assert_eq!(record["arguments"], json!({"value":17}));
            assert_eq!(record["operatorApproval"], true);
            assert_eq!(record["result"]["content"][0]["text"], "34");
            assert_eq!(
                store.journal().replay("s", 0).unwrap()[1].payload,
                terminal.payload
            );
            drop(task);

            let mut submitted = request(json!({"value":23}));
            submitted
                .registration_sha256
                .clone_from(&registration.sha256);
            let target = approve(store, "p", "s", &submitted, |_| std::future::ready(Ok(())))
                .await
                .unwrap();
            let task = host.reserve("s").unwrap();
            store
                .journal()
                .begin_run("s", &task.run, "Call approved MCP tool")
                .unwrap();
            let (receipt, terminal, outcome) =
                invoke_confirmed(store, "p", &task, target, submitted)
                    .await
                    .unwrap();
            assert!(outcome
                .unwrap_err()
                .message
                .contains("remote outcome is unknown"));
            assert_eq!(terminal.kind, "run.failed");
            let audit = store.http_mcp_audit("p", &task.run).unwrap();
            assert_eq!(audit.status, "outcome_unknown");
            assert_eq!(audit.receipt, Some(receipt));
        });
        server.join().unwrap();
    }
}
