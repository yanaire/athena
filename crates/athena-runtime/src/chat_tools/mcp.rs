//! Model-visible tools from an existing project's explicitly pinned loopback MCP servers.
use super::{approval::ApprovalBroker, Call, Output, Scope, Tool};
use athena_core::{EngineError, ToolDefinition};
use athena_storage::{http_mcp::McpRegistration, publication::Receipt, DesktopStore};
use athena_tooling::http_mcp::{self, HttpMcpPin};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

const MAX_TOOLS: usize = 32;
const MAX_DIALOG: usize = 768;
const MAX_MODEL_RESULT: usize = 16 * 1024;

struct RegisteredTool {
    definition: ToolDefinition,
    project: String,
    registration: Arc<McpRegistration>,
    pin: Arc<HttpMcpPin>,
    name: String,
    approve: Arc<dyn ApprovalBroker>,
}

/// Enumerate tools already approved at registration. Individual execution still
/// requires an approval for the selected server, schema and exact arguments.
/// Aliases belong to this catalogue snapshot and may change on rediscovery.
pub fn registered_tools(
    store: &DesktopStore,
    project: &str,
    approve: Arc<dyn ApprovalBroker>,
) -> Result<Vec<Box<dyn Tool>>, EngineError> {
    let mut tools: Vec<Box<dyn Tool>> = Vec::new();
    for registration in store.list_http_mcp(project)? {
        let pin: HttpMcpPin =
            serde_json::from_value(registration.pin.clone()).map_err(|_| invalid())?;
        if !pin.config.is_unauthenticated_loopback_http() || pin.config.endpoint.len() > 240 {
            continue;
        }
        pin.validate()?;
        let registration = Arc::new(registration);
        let pin = Arc::new(pin);
        for (name, tool) in &pin.tools {
            if tools.len() == MAX_TOOLS {
                // shortcut: expose the first 32 registrations by catalog order until chat has a tool selector.
                return Ok(tools);
            }
            let label: String = name
                .chars()
                .take(38)
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            let definition = ToolDefinition {
                name: format!("mcp_{}_{label}", tools.len() + 1),
                description: format!("Use the registered MCP tool {name} on project server {}. Any invocation requires native approval of the exact arguments.", registration.id),
                parameters: tool.input_schema.clone(),
            };
            tools.push(Box::new(RegisteredTool {
                definition,
                project: project.into(),
                registration: Arc::clone(&registration),
                pin: Arc::clone(&pin),
                name: name.clone(),
                approve: Arc::clone(&approve),
            }));
        }
    }
    Ok(tools)
}

fn invalid() -> EngineError {
    EngineError::new(
        "mcp_invalid_record",
        "Could not read the MCP registration or result.",
    )
}

fn preview(arguments: &Value) -> Result<String, EngineError> {
    use std::fmt::Write;
    let mut displayed = String::new();
    for unit in arguments.to_string().encode_utf16() {
        if matches!(unit, 0x20..=0x7e) {
            displayed.push(char::from(unit as u8));
        } else {
            write!(displayed, "\\u{unit:04x}").map_err(|_| invalid())?;
        }
        if displayed.len() > MAX_DIALOG {
            return Err(EngineError::new(
                "mcp_chat_arguments_too_large",
                "The JSON arguments do not fit in the approval dialog.",
            ));
        }
    }
    Ok(displayed)
}

struct DispatchAudit<'a> {
    store: &'a DesktopStore,
    project: &'a str,
    producer: (&'a str, &'a str),
    call_id: &'a str,
    record: Value,
    pending: bool,
}

impl DispatchAudit<'_> {
    fn finish(&mut self, status: &str) -> Result<Receipt, EngineError> {
        self.record["status"] = json!(status);
        let bytes = serde_json::to_vec(&self.record).map_err(|_| invalid())?;
        let receipt = self.store.finish_mcp_audit(
            self.project,
            self.call_id,
            status,
            &bytes,
            Some(self.producer),
        )?;
        self.pending = false;
        Ok(receipt)
    }
}

impl Drop for DispatchAudit<'_> {
    fn drop(&mut self) {
        // Cancellation can drop the transport future after the endpoint received the call.
        if self.pending {
            self.record["errorCode"] = json!("dispatch_interrupted");
            self.record["sessionTermination"] = json!("unknown");
            let _ = self.finish("outcome_unknown");
        }
    }
}

impl Tool for RegisteredTool {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            scope.check_active()?;
            if scope.project != self.project {
                return Err(EngineError::new(
                    "tool_denied",
                    "The MCP tool is not registered in this project.",
                ));
            }
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
            let registration = scope.store.http_mcp(
                scope.project,
                &self.registration.id,
                &self.registration.sha256,
            )?;
            self.pin.validate_arguments(&self.name, arguments)?;
            let displayed = preview(arguments)?;
            let endpoint = &self.pin.config.endpoint;
            let schema = &self.pin.tools[&self.name].schema_sha256;
            scope.approve(self.approve.as_ref(), &self.definition.name, arguments, json!({
                "server": registration.id,"endpoint": endpoint,"tool":self.name,
                "registrationSha256":registration.sha256,"schemaSha256":schema,
            }), format!("Run the registered MCP tool {} once?\n\nEndpoint: {endpoint}\nArguments: {displayed}\n\nThe endpoint receives these arguments and may change its state. Athena saves the invocation and observed outcome.", self.name)).await?;
            scope.check_active()?;
            let call_id = Uuid::new_v4().to_string();
            let mut audit = DispatchAudit {
                store: scope.store,
                project: scope.project,
                producer: (scope.session, scope.run),
                call_id: &call_id,
                pending: false,
                record: json!({"format":"athena-mcp-call","version":1,"source":"registered-tool","operatorApproval":true,
                    "projectId":scope.project,"sessionId":scope.session,"runId":scope.run,"callId":call_id,
                    "server":registration.id,"endpoint":endpoint,"tool":self.name,
                    "registrationSha256":registration.sha256,"schemaSha256":schema,"arguments":arguments}),
            };
            let duration = scope
                .deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(10));
            let invocation = http_mcp::invoke(
                &self.pin,
                &self.name,
                arguments,
                None,
                duration,
                scope.cancel,
                || {
                    scope.check_active()?;
                    scope.store.prepare_model_http_mcp_call(
                        scope.project,
                        &call_id,
                        (
                            scope.session,
                            scope.run,
                            self.approve.requires_foreground_selection(),
                        ),
                        &registration,
                        &self.name,
                        arguments.clone(),
                    )?;
                    audit.pending = true;
                    Ok(())
                },
            )
            .await;
            if !audit.pending {
                return Err(invocation.result.err().unwrap_or_else(invalid));
            }
            audit.record["sessionTermination"] = json!(invocation.termination);
            let status = match &invocation.result {
                Ok(result) => {
                    audit.record["result"] = result.clone();
                    "completed"
                }
                Err(error) => {
                    audit.record["errorCode"] = json!(error.code);
                    if matches!(error.code, "mcp_tool_failed" | "mcp_remote_error") {
                        "remote_failure"
                    } else {
                        "outcome_unknown"
                    }
                }
            };
            let receipt = audit.finish(status)?;
            let result = invocation.result?;
            let result = if result.to_string().len() <= MAX_MODEL_RESULT {
                result
            } else {
                json!({"summary":"The complete response is available in the saved audit."})
            };
            Ok(Output {
                result: json!({"audit":receipt,"result":result}),
                artifacts: Vec::new(),
            })
        })
    }
}
