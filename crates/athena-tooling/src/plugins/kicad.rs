//! KiCad ERC/DRC reads a frozen document with fixed arguments and collects JSON.
use super::{local, read_local_file, Artifact, Execution, ExecutionReceipt, Outcome};
use crate::io_error;
use athena_core::{engineering::Verification, EngineError};
use serde_json::{json, Value};
use std::fs;

fn invalid() -> EngineError {
    EngineError::new(
        "kicad_invalid_report",
        "KiCad did not return a consistent ERC or DRC report.",
    )
}

pub(super) async fn execute(
    adapter: &local::Installed,
    request: Execution<'_>,
    receipt: &mut Option<ExecutionReceipt>,
) -> Result<Outcome, EngineError> {
    let (domain, action, source, prefix, schema) = match request.tool.id.as_str() {
        "pcb_drc" => (
            "pcb",
            "drc",
            "input.kicad_pcb",
            b"(kicad_pcb".as_slice(),
            "https://schemas.kicad.org/drc.v1.json",
        ),
        "schematic_erc" => (
            "sch",
            "erc",
            "input.kicad_sch",
            b"(kicad_sch".as_slice(),
            "https://schemas.kicad.org/erc.v1.json",
        ),
        _ => return Err(invalid()),
    };
    let bytes = request
        .input
        .filter(|bytes| bytes.trim_ascii_start().starts_with(prefix))
        .ok_or_else(invalid)?;
    let root = tempfile::Builder::new()
        .prefix("athena-kicad-")
        .tempdir()
        .map_err(io_error)?;
    fs::write(root.path().join(source), bytes).map_err(io_error)?;
    let output = adapter
        .run(
            root.path(),
            &[
                domain,
                action,
                "--format",
                "json",
                "--output",
                "rules.json",
                "--exit-code-violations",
                source,
            ],
            &request,
            receipt,
        )
        .await?;
    let raw = read_local_file(root.path(), "rules.json", 1 << 20)?;
    let report: Value = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    if report["$schema"] != schema
        || report["source"] != source
        || report["kicad_version"] != adapter.environment().executable_version
    {
        return Err(invalid());
    }
    let count = |value: &Value| value.as_array().map(Vec::len).ok_or_else(invalid);
    let issues = if action == "drc" {
        count(&report["violations"])?
            + count(&report["unconnected_items"])?
            + count(&report["schematic_parity"])?
    } else {
        let sheets = report["sheets"].as_array().ok_or_else(invalid)?;
        sheets
            .iter()
            .map(|sheet| count(&sheet["violations"]))
            .sum::<Result<usize, _>>()?
    };
    // KiCad uses 5 for a completed check that found rule violations.
    let expected = if issues == 0 { 0 } else { 5 };
    if output.code() != expected {
        return Err(invalid());
    }
    Ok(Outcome {
        data: json!({"violations":issues,"rulesPassed":issues==0}),
        verification: vec![Verification {
            metric: "KiCad CLI exit consistency".into(),
            actual: output.code().into(),
            expected: expected.into(),
            absolute_tolerance: 0.0,
            passed: true,
        }],
        files: vec![Artifact {
            file: request.tool.outputs[0].clone(),
            bytes: raw,
        }],
        log: output.log(),
        receipt: output.receipt,
    })
}
