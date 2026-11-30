use athena_core::EngineError;
use athena_runtime::CancellationToken;
use athena_storage::{publication::Publication, DesktopStore};
use athena_tooling::{measure_matlab_rc, measure_rc_low_pass, RcInput};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::{future::Future, path::PathBuf};
use uuid::Uuid;

const FORMAT: &str = "athena-ngspice-rc-low-pass";
const MATLAB_FORMAT: &str = "athena-matlab-rc-low-pass";
const APPROVAL: &str = "one-time explicit local process approval";

#[derive(Args)]
pub struct Scope {
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

impl Scope {
    fn open(&self) -> Result<DesktopStore, EngineError> {
        let store = DesktopStore::open_existing(&self.db)?;
        store.require_project(&self.project)?;
        Ok(store)
    }
}

#[derive(Args)]
pub struct RcArguments {
    #[arg(long)]
    resistance_ohms: f64,
    #[arg(long)]
    capacitance_farads: f64,
    #[arg(long)]
    frequency_hz: f64,
    /// Approve one bounded invocation of the selected local program.
    #[arg(long)]
    approve_local_process: bool,
}

impl From<&RcArguments> for RcInput {
    fn from(args: &RcArguments) -> Self {
        Self {
            resistance_ohms: args.resistance_ohms,
            capacitance_farads: args.capacitance_farads,
            frequency_hz: args.frequency_hz,
        }
    }
}

#[derive(Subcommand)]
pub enum EngineeringCommand {
    /// Measure gain and phase at one frequency using local ngspice.
    RcLowPass {
        #[command(flatten)]
        scope: Scope,
        #[command(flatten)]
        rc: RcArguments,
    },
    /// Calculate and plot the RC frequency response with local MATLAB R2026a.
    MatlabRcLowPass {
        #[command(flatten)]
        scope: Scope,
        #[command(flatten)]
        rc: RcArguments,
    },
    /// Read a completed project measurement and its immutable publication receipt.
    Receipt {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        run: Uuid,
    },
}

pub(super) async fn cancellable<T, F: Future<Output = Result<T, EngineError>>>(
    start: impl FnOnce(CancellationToken) -> F,
) -> Result<T, EngineError> {
    let cancel = CancellationToken::new();
    let action = start(cancel.clone());
    tokio::pin!(action);
    tokio::select! {
        // Poll the signal listener before synchronous admission work on the CLI thread.
        biased;
        signal = tokio::signal::ctrl_c() => {
            if signal.is_ok() {
                cancel.cancel();
            }
            action.await
        }
        result = &mut action => result,
    }
}

pub async fn execute(command: EngineeringCommand) -> Result<(), EngineError> {
    match command {
        EngineeringCommand::RcLowPass { scope, rc } => {
            let store = scope.open()?;
            let measurement = cancellable(|cancel| {
                measure_rc_low_pass(RcInput::from(&rc), rc.approve_local_process, cancel)
            })
            .await?;
            let run = Uuid::new_v4();
            let record = json!({
                "format": FORMAT, "version": 1, "runId": run.to_string(),
                "operatorApproval": APPROVAL, "measurement": measurement,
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
        EngineeringCommand::MatlabRcLowPass { scope, rc } => {
            let store = scope.open()?;
            let result = cancellable(|cancel| {
                measure_matlab_rc(RcInput::from(&rc), rc.approve_local_process, cancel)
            })
            .await?;
            let run = Uuid::new_v4();
            let curve = format!("matlab-rc-{run}.csv");
            let figure = format!("matlab-rc-{run}.png");
            let record = json!({
                "format": MATLAB_FORMAT, "version": 1, "runId": run.to_string(),
                "operatorApproval": APPROVAL,
                "artifacts": {
                    "curve": {"name": curve, "sha256": result.measurement.curve_sha256},
                    "figure": {"name": figure, "sha256": result.measurement.figure_sha256},
                },
                "measurement": result.measurement,
            });
            let bytes = serde_json::to_vec(&record).map_err(|_| invalid_receipt())?;
            let receipts = store.publish_bundle(
                &scope.project,
                None,
                &[
                    Publication {
                        name: &edition(run),
                        media_type: "application/json",
                        bytes: &bytes,
                    },
                    Publication {
                        name: &curve,
                        media_type: "text/csv",
                        bytes: &result.curve,
                    },
                    Publication {
                        name: &figure,
                        media_type: "image/png",
                        bytes: &result.figure,
                    },
                ],
            )?;
            super::write_json(&json!({
                "receipt": receipts[0], "artifacts": {"curve": receipts[1], "figure": receipts[2]},
                "result": record
            }))
        }
        EngineeringCommand::Receipt { scope, run } => {
            let store = scope.open()?;
            let (receipt, bytes) = store.publication(&scope.project, &edition(run), 1)?;
            let record: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_receipt())?;
            if record["version"] != 1 || record["runId"] != run.to_string() {
                return Err(invalid_receipt());
            }
            match record["format"].as_str() {
                Some(FORMAT) => super::write_json(&json!({ "receipt": receipt, "result": record })),
                Some(MATLAB_FORMAT) => {
                    let artifact = |kind: &str, extension: &str, media_type: &str| {
                        let name = format!("matlab-rc-{run}.{extension}");
                        let (artifact, _) = store.publication(&scope.project, &name, 1)?;
                        let pinned = &record["artifacts"][kind];
                        if pinned["name"] != name
                            || pinned["sha256"] != artifact.sha256
                            || artifact.media_type != media_type
                        {
                            return Err(invalid_receipt());
                        }
                        Ok(artifact)
                    };
                    let curve = artifact("curve", "csv", "text/csv")?;
                    let figure = artifact("figure", "png", "image/png")?;
                    super::write_json(&json!({
                        "receipt": receipt, "result": record, "artifacts": { "curve": curve, "figure": figure },
                    }))
                }
                _ => Err(invalid_receipt()),
            }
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
