//! A dependency-free CAD adapter for machines without a full CAD suite.
//! The fixed Python worker writes one binary STL to stdout. Its three arguments
//! are host-formatted numbers. The model supplies neither a program nor a path.
use athena_core::{EngineError, ToolDefinition};
use athena_runtime::{
    chat_tools::{approval::ApprovalBroker, Artifact, Call, Output, Scope, Tool},
    engineering::{
        policy::{ExecutionPolicy, ResourceLimits},
        process,
    },
};
use athena_tooling::engineering_v2::{verify_box, CadInput, PhysicalQuantity, SiUnit};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};

pub(super) const NAME: &str = "python_cad_box";
const PYTHON: &str = "/usr/bin/python3";
const SCRIPT: &str = include_str!("box.py");

pub(super) struct BoxTool(pub(super) Arc<dyn ApprovalBroker>);

pub(super) fn available() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos"))
        && Path::new(PYTHON).is_file()
        && (!cfg!(target_os = "macos") || Path::new("/usr/bin/sandbox-exec").is_file())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Dimensions {
    length_mm: f64,
    width_mm: f64,
    height_mm: f64,
}

pub(super) fn dimensions(input: &Value) -> super::Result<[f64; 3]> {
    let invalid = || {
        EngineError::new(
            "invalid_cad_model",
            "Supply lengthMm, widthMm and heightMm as numbers from 0.1 to 1000.",
        )
    };
    let d: Dimensions = serde_json::from_value(input.clone()).map_err(|_| invalid())?;
    let sizes = [d.length_mm, d.width_mm, d.height_mm];
    if sizes.iter().all(|v| (0.1..=1000.0).contains(v)) {
        Ok(sizes)
    } else {
        Err(invalid())
    }
}

impl Tool for BoxTool {
    fn definition(&self) -> ToolDefinition {
        let mm = json!({"type":"number","minimum":0.1,"maximum":1000});
        ToolDefinition {
            name: NAME.into(),
            description: "Create a solid rectangular box (dimensions in mm) in local Python. Verify and publish its STL and measurements after approval.".into(),
            parameters: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {"lengthMm": mm, "widthMm": mm, "heightMm": mm},
                "required": ["lengthMm", "widthMm", "heightMm"],
            }),
        }
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            let sizes = dimensions(arguments)?;
            let broker = self.0.as_ref();
            scope.check_approval_scope(broker)?;
            let policy = ExecutionPolicy::for_native_host(ResourceLimits {
                timeout: Duration::from_secs(8),
                max_stream_bytes: 8192,
            });
            let hash = policy.hash();
            let recipe = athena_tooling::plugins::sha256(SCRIPT.as_bytes());
            scope.approve(
                broker,
                NAME,
                arguments,
                json!({
                    "program": PYTHON,
                    "recipeSha256": recipe,
                    "policy": policy,
                    "outputs": ["box.stl", "box_measurements.json"]
                }),
                format!(
                    "Run the local Python CAD plugin to generate a {} × {} × {} mm box and save its STL and measurements?",
                    sizes[0], sizes[1], sizes[2]
                ),
            ).await?;
            scope.check_approval_scope(broker)?;
            let _slot = scope.store.engineering_slot()?;
            let work = tempfile::tempdir().map_err(|_| {
                EngineError::new(
                    "engineering_workspace",
                    "Could not prepare a temporary CAD directory.",
                )
            })?;
            let [x, y, z] = sizes.map(|n| n.to_string());
            let output = process::execute_pinned(
                NAME,
                Path::new(PYTHON),
                &["-I", "-S", "-B", "-c", SCRIPT, &x, &y, &z],
                work.path(),
                &policy,
                &hash,
                scope.cancel,
            )
            .await?;
            scope.check_approval_scope(broker)?;
            let r = output.receipt;
            if r.cancelled || r.timed_out || r.exit_code != Some(0) || !r.streams_complete {
                return Err(EngineError::new(
                    "engineering_failed",
                    "Python did not complete the CAD export.",
                ));
            }
            let verified = measure(&output.stdout, sizes)?;
            let measurements = json!({"lengthMm":sizes[0],"widthMm":sizes[1],"heightMm":sizes[2],
                "volumeMm3":verified["volume_mm3"],"surfaceAreaMm2":verified["area_mm2"], "triangles":verified["triangles"], "verified":true});
            let mut report = measurements.clone();
            report["verification"] = verified;
            report["execution"] = json!(r);
            report["recipeSha256"] = json!(recipe);
            Ok(Output {
                result: measurements,
                artifacts: vec![
                    Artifact {
                        name: "box.stl".into(),
                        media_type: "model/stl",
                        bytes: output.stdout,
                    },
                    Artifact {
                        name: "box_measurements.json".into(),
                        media_type: "application/json",
                        bytes: report.to_string().into_bytes(),
                    },
                ],
            })
        })
    }
}

// Reopen the bytes with the same closed-surface checks as Athena's CAD workflow.
pub(super) fn measure(stl: &[u8], sizes: [f64; 3]) -> super::Result<Value> {
    let input = CadInput {
        dimensions: sizes.map(|value| PhysicalQuantity::new(value, SiUnit::Millimeter)),
    };
    verify_box(input, stl)
}
