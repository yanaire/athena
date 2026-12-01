use super::{signal_cancellation, write_json, Scope};
use athena_core::EngineError;
use athena_storage::DesktopStore;
use athena_tooling::http_mcp::{self, HttpMcpConfig, HttpMcpPin};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    time::Duration,
};
use uuid::Uuid;

#[derive(Args)]
struct Authorization {
    /// Exact non-loopback HTTPS origin for the token.
    #[arg(long, requires = "token_env")]
    token_origin: Option<String>,
    /// Environment variable explicitly authorized for this request only.
    #[arg(long, requires = "token_origin")]
    token_env: Option<String>,
}

impl Authorization {
    fn resolve(&self, config: &HttpMcpConfig) -> Result<Option<String>, EngineError> {
        if self.token_origin != config.bearer_origin {
            return Err(EngineError::new(
                "mcp_credential_origin",
                "Select the exact bearer authentication origin from the registration.",
            ));
        }
        let read = |name: &str| {
            std::env::var(name).map_err(|_| {
                EngineError::new(
                    "mcp_credentials",
                    "The explicit MCP bearer token variable is unavailable.",
                )
            })
        };
        self.token_env.as_deref().map(read).transpose()
    }
}

#[derive(Args)]
pub(crate) struct Approval {
    /// Approve the selected external operation and authorize this connection.
    #[arg(long)]
    approve: bool,
    #[arg(long, default_value_t = 5000, value_parser = clap::value_parser!(u64).range(100..=30_000))]
    timeout_ms: u64,
    #[command(flatten)]
    auth: Authorization,
}

impl Approval {
    fn duration(&self) -> Result<Duration, EngineError> {
        if !self.approve {
            return Err(EngineError::new(
                "mcp_approval_required",
                "Explicitly approve the external MCP operation.",
            ));
        }
        Ok(Duration::from_millis(self.timeout_ms))
    }
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Approve one exact endpoint and list only selected tool schemas. Runs no tool.
    Register {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        id: String,
        #[arg(long)]
        url: String,
        #[arg(long, required = true)]
        tool: Vec<String>,
        /// Previous registration digest when replacing an existing pin.
        #[arg(long)]
        replace_pin: Option<String>,
        #[command(flatten)]
        approval: Approval,
    },
    /// List the project's approved endpoints and pinned tool schemas.
    List {
        #[command(flatten)]
        scope: Scope,
    },
    /// Invoke one approved tool. Read the JSON arguments object from standard input.
    Call {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        id: String,
        #[arg(long)]
        pin: String,
        #[arg(long)]
        tool: String,
        #[command(flatten)]
        approval: Approval,
    },
    /// Verify a prior project call and read its immutable result or failure receipt.
    Audit {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        call: Uuid,
    },
}

fn invalid() -> EngineError {
    EngineError::new(
        "mcp_invalid_input",
        "Expected a bounded JSON arguments object on standard input.",
    )
}

fn arguments() -> Result<Value, EngineError> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > 256 * 1024 {
        return Err(invalid());
    }
    let parsed: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !parsed.is_object() {
        return Err(invalid());
    }
    Ok(parsed)
}

fn encoding() -> EngineError {
    EngineError::new(
        "mcp_local_record",
        "Could not encode the native MCP record.",
    )
}

pub(super) async fn execute(command: Command) -> Result<(), EngineError> {
    match command {
        Command::Register {
            scope,
            id,
            url,
            tool,
            replace_pin,
            approval,
        } => {
            let duration = approval.duration()?;
            let store = DesktopStore::open_existing(&scope.db)?;
            store.require_project(&scope.project)?;
            let config = HttpMcpConfig {
                endpoint: url,
                tool_names: tool,
                bearer_origin: approval.auth.token_origin.clone(),
            }
            .normalized()?;
            let token = approval.auth.resolve(&config)?;
            let (cancel, signal) = signal_cancellation();
            let outcome = http_mcp::discover(config, token.as_deref(), duration, &cancel).await;
            signal.abort();
            let pin = serde_json::to_value(outcome.result?).map_err(|_| encoding())?;
            let registration =
                store.save_http_mcp(&scope.project, &id, pin, replace_pin.as_deref())?;
            write_json(
                &json!({"projectId":scope.project,"registration":registration,"sessionTermination":outcome.termination}),
            )
        }
        Command::List { scope } => {
            let registrations =
                DesktopStore::open_existing(&scope.db)?.list_http_mcp(&scope.project)?;
            write_json(&json!({"projectId":scope.project,"registrations":registrations}))
        }
        Command::Call {
            scope,
            id,
            pin,
            tool,
            approval,
        } => {
            let duration = approval.duration()?;
            let store = DesktopStore::open_existing(&scope.db)?;
            let registration = store.http_mcp(&scope.project, &id, &pin)?;
            let configuration: HttpMcpPin =
                serde_json::from_value(registration.pin.clone()).map_err(|_| encoding())?;
            let token = approval.auth.resolve(&configuration.config)?;
            let args = arguments()?;
            if token
                .as_ref()
                .is_some_and(|token| args.to_string().contains(token))
            {
                return Err(invalid());
            }
            let call = Uuid::new_v4().to_string();
            let mut prepared = false;
            let (cancel, signal) = signal_cancellation();
            let outcome = http_mcp::invoke(
                &configuration,
                &tool,
                &args,
                token.as_deref(),
                duration,
                &cancel,
                || {
                    store.prepare_http_mcp_call(
                        &scope.project,
                        &call,
                        &registration,
                        &tool,
                        args.clone(),
                    )?;
                    prepared = true;
                    Ok(())
                },
            )
            .await;
            signal.abort();
            if !prepared {
                return Err(outcome.result.err().unwrap_or_else(encoding));
            }
            let mut record = json!({
                "format":"athena-mcp-call","version":1,"projectId":scope.project,"callId":call,
                "server":id,"registrationSha256":pin,"tool":tool,"sessionTermination":outcome.termination,
                "operatorApproval":true,
            });
            let status = match &outcome.result {
                Ok(result) => {
                    record["result"] = result.clone();
                    "completed"
                }
                Err(error) => {
                    record["errorCode"] = json!(error.code);
                    match error.code {
                        "mcp_tool_failed" | "mcp_remote_error" => "remote_failure",
                        _ => "outcome_unknown",
                    }
                }
            };
            record["status"] = json!(status);
            let bytes = serde_json::to_vec(&record).map_err(|_| encoding())?;
            let receipt = store
                .finish_http_mcp_call(&scope.project, &call, status, &bytes)
                .map_err(|mut error| {
                    error
                        .message
                        .push_str(&format!(" Dispatch audit {call} remains unresolved."));
                    error
                })?;
            if let Err(mut error) = outcome.result {
                error.message.push_str(&format!(" Call audit {call}."));
                return Err(error);
            }
            write_json(
                &json!({"receipt":receipt,"audit":store.http_mcp_audit(&scope.project, &call)?,"outcome":record}),
            )
        }
        Command::Audit { scope, call } => {
            let store = DesktopStore::open_existing(&scope.db)?;
            let audit = store.http_mcp_audit(&scope.project, &call.to_string())?;
            let outcome = if let Some(expected) = &audit.receipt {
                let (receipt, bytes) =
                    store.publication(&scope.project, &expected.name, expected.version)?;
                if receipt != *expected {
                    return Err(EngineError::new(
                        "mcp_audit_integrity",
                        "The MCP call edition differs from its recorded receipt.",
                    ));
                }
                serde_json::from_slice::<Value>(&bytes).map_err(|_| encoding())?
            } else {
                Value::Null
            };
            write_json(&json!({"audit":audit,"outcome":outcome}))
        }
    }
}
