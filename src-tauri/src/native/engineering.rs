//! Operator-approved, fixed local engineering operations.
use super::{host, research_api::workflow, Result};
use athena_storage::publication::{Publication, Receipt};
use athena_tooling::{freecad, measure_rc_low_pass, RcInput};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::AppHandle;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    FreecadBlock(freecad::Block),
    #[serde(rename_all = "camelCase")]
    RcLowPass {
        resistance_ohms: f64,
        capacitance_farads: f64,
        frequency_hz: f64,
    },
}

#[derive(Serialize)]
pub(crate) struct Published {
    files: Vec<Receipt>,
}

#[tauri::command]
pub(crate) async fn native_engineering_run(
    app: AppHandle,
    project_id: String,
    session_id: String,
    operation: Operation,
) -> Result<Published> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let (label, description) = match &operation {
        Operation::FreecadBlock(b) => (
            "Create and verify a FreeCAD block",
            format!("Create a {} × {} × {} mm block with a {} mm through-hole and verify the native and STEP files.",
                b.length, b.width, b.height, b.diameter),
        ),
        Operation::RcLowPass { resistance_ohms, capacitance_farads, frequency_hz } => (
            "Measure an RC low-pass filter",
            format!("Run ngspice at {frequency_hz} Hz with {resistance_ohms} Ω and {capacitance_farads} F."),
        ),
    };
    workflow::confirm(
        &app,
        format!("{description}\nPublish the result in the selected project?"),
    )
    .await?;
    let task = workflow::start(&app, &owner, &project_id, &session_id, label)?;
    let result = async {
        let key = &task.run;
        let check = || {
            if task.cancel.is_cancelled() {
                return Err(athena_core::EngineError::new("cancelled", "Engineering operation cancelled."));
            }
            workflow::require_selection(&owner.store, &project_id, &session_id)
        };
        let files = match operation {
            Operation::FreecadBlock(block) => {
                let part = freecad::create_block(block, true, task.cancel.clone()).await?;
                check()?;
                let report = part.report.to_string();
                owner.store.publish_bundle(&project_id, None, &[
                    Publication {
                        name: &format!("part-{key}.FCStd"), media_type: "application/x-extension-fcstd", bytes: &part.document
                    },
                    Publication {
                        name: &format!("part-{key}.step"), media_type: "model/step", bytes: &part.step
                    },
                    Publication {
                        name: &format!("part-{key}.json"), media_type: "application/json", bytes: report.as_bytes()
                    },
                ])?
            }
            Operation::RcLowPass { resistance_ohms, capacitance_farads, frequency_hz } => {
                let input = RcInput { resistance_ohms, capacitance_farads, frequency_hz };
                let measurement = measure_rc_low_pass(input, true, task.cancel.clone()).await?;
                check()?;
                let report = json!({
                    "format": "athena-ngspice-rc-low-pass", "version": 1, "runId": key, "measurement": measurement
                }).to_string();
                let receipt = owner.store.publish(
                    &project_id, &format!("rc-low-pass-{key}.json"), "application/json", None, report.as_bytes()
                )?;
                vec![receipt]
            }
        };
        Ok(Published { files })
    }.await;
    workflow::finish(&app, &project_id, &task, label, result)
}
