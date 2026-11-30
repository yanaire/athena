//! Public, read-only records projected from a verified Pi session tree.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PiArchiveBranch {
    pub session_id: String,
    pub ordinal: usize,
    pub leaf_sha256: String,
    pub messages: usize,
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PiArchivePage {
    pub read_only: bool,
    pub source_session_sha256: String,
    pub source_sha256: String,
    pub branch: PiArchiveBranch,
    pub high_water: u64,
    pub entries: Vec<PiArchiveEntry>,
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PiArchiveEntry {
    pub seq: u64,
    pub source_entry_sha256: String,
    #[serde(flatten)]
    pub message: PiArchiveMessage,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PiArchiveMessage {
    pub role: PiArchiveRole,
    pub text: String,
    pub timestamp: Option<String>,
    pub stop_reason: Option<PiStopReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PiArchiveRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PiStopReason {
    Pending,
    Stop,
    Length,
    ToolUse,
    Error,
    Aborted,
    Deferred,
}
