use athena_core::EngineError;
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use athena_tooling::{measure_rc_low_pass, RcInput};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;
use uuid::Uuid;

const FORMAT: &str = "athena-ngspice-rc-low-pass";

#[derive(Args)]
pub struct Scope {
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

#[derive(Subcommand)]
pub enum EngineeringCommand {
    /// Measure the transfer gain and phase of a fixed first-order RC low-pass circuit.
    RcLowPass {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        resistance_ohms: f64,
        #[arg(long)]
        capacitance_farads: f64,
        #[arg(long)]
        frequency_hz: f64,
        /// Give one-time approval to start the installed ngspice process.
        #[arg(long)]
        approve_local_process: bool,
    },
    /// Read a completed project measurement and its immutable publication receipt.
    Receipt {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        run: Uuid,
    },
}

pub async fn execute(command: EngineeringCommand) -> Result<(), EngineError> {
    match command {
        EngineeringCommand::RcLowPass {
            scope,
            resistance_ohms,
            capacitance_farads,
            frequency_hz,
            approve_local_process,
        } => {
            let store = DesktopStore::open_existing(&scope.db)?;
            store.require_project(&scope.project)?;
            let cancel = CancellationToken::new();
            let signal_cancel = cancel.clone();
            let signal = tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    signal_cancel.cancel();
                }
            });
            let result = measure_rc_low_pass(
                RcInput {
                    resistance_ohms,
                    capacitance_farads,
                    frequency_hz,
                },
                approve_local_process,
                cancel,
            )
            .await;
            signal.abort();
            let run = Uuid::new_v4();
            let record = json!({
                "format": FORMAT,
                "version": 1,
                "runId": run.to_string(),
                "operatorApproval": "one-time explicit local process approval",
                "measurement": result?,
            });
            let bytes = serde_json::to_vec(&record).map_err(|_| invalid_receipt())?;
            let receipt = store.publish(
                &scope.project,
                &edition(run),
                "application/json",
                None,
                &bytes,
            )?;
            super::write_json(&json!({ "receipt": receipt, "result": record }))
        }
        EngineeringCommand::Receipt { scope, run } => {
            let store = DesktopStore::open_existing(&scope.db)?;
            let (receipt, bytes) = store.publication(&scope.project, &edition(run), 1)?;
            let record: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_receipt())?;
            if record["format"] != FORMAT
                || record["version"] != 1
                || record["runId"] != run.to_string()
            {
                return Err(invalid_receipt());
            }
            super::write_json(&json!({ "receipt": receipt, "result": record }))
        }
    }
}

fn edition(run: Uuid) -> String {
    format!("rc-low-pass-{run}.json")
}

fn invalid_receipt() -> EngineError {
    EngineError::new(
        "invalid_engineering_receipt",
        "The RC measurement receipt is invalid.",
    )
}
