//! Native read-only evidence tooling and bounded worker process transports.
#![forbid(unsafe_code)]

mod analysis;
pub mod code_mode;
pub mod compute;
pub mod csv;
mod engineering;
pub mod engineering_rc;
pub mod engineering_v2;
pub mod freecad;
pub mod http_mcp;
mod matlab;
pub mod mcp;
pub mod notebook;
pub mod plugins;

pub use analysis::{run_analysis, AnalysisJob, AnalysisResult, Edition, Language};
pub use engineering::{measure_rc_low_pass, RcInput, RcMeasurement};
pub use matlab::{measure_matlab_rc, MatlabRcMeasurement, MatlabRcRun};
pub use mcp::{calculate_csv, csv_catalog, serve_csv_worker, CsvRun};

use athena_core::EngineError;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const MAX_TEXT_READ: usize = 128 << 10;

pub fn read_contract() -> Value {
    let mut contract = json!({
        "id":"athena.artifacts.read_file",
        "version":1,
        "inputSchema":{"type":"object","properties":{"edition":{"type":"string"},"sha256":{"type":"string"}},"required":["edition","sha256"],"additionalProperties":false},
        "outputSchema":{"type":"object","required":["receipt","text"],"properties":{"receipt":{"type":"object"},"text":{"type":"string"}},"additionalProperties":false},
        "maxBytes":MAX_TEXT_READ
    });
    contract["hash"] = json!(digest(contract.to_string().as_bytes()));
    contract
}

/// Decode text from a project edition already authorized by the host.
pub fn pinned_text(bytes: Vec<u8>, expected_digest: &str) -> Result<String, EngineError> {
    let integrity = || {
        EngineError::new(
            "tool_integrity",
            "The read is invalid UTF-8, exceeds its limit, or differs from the pinned digest.",
        )
    };
    if bytes.len() > MAX_TEXT_READ || digest(&bytes) != expected_digest {
        return Err(integrity());
    }
    String::from_utf8(bytes).map_err(|_| integrity())
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn io_error(_: std::io::Error) -> EngineError {
    EngineError::new("tool_io", "Could not access the bounded tool workspace.")
}

fn cancelled() -> EngineError {
    EngineError::new("cancelled", "Tool was cancelled.")
}

fn timeout() -> EngineError {
    EngineError::new("tool_timeout", "Tool deadline exceeded.")
}
