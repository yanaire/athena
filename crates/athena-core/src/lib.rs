//! Transport-independent types shared by the native runtime, adapters and hosts.
#![forbid(unsafe_code)]

pub mod desktop;
pub mod engineering;
pub mod image;
pub mod network;
pub mod pi_archive;
pub mod public_text;
pub mod research_events;
pub mod surface;
pub mod v040;

pub use image::ImagePart;

/// Shared limit for a native Team lead's serialized message history.
pub const TEAM_CHIEF_CONTEXT_BYTES: usize = 128 * 1024;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{any::Any, fmt};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Message {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl Message {
    pub fn text(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_name: None,
            tool_call_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct ModelRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelDelta {
    Text(String),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnEnd {
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Event {
    #[schemars(range(min = 1, max = 1))]
    pub version: u16,
    #[schemars(length(min = 1))]
    pub session_id: String,
    #[schemars(length(min = 1))]
    pub run_id: String,
    #[schemars(length(min = 1))]
    pub bot_id: String,
    #[schemars(length(min = 1))]
    pub task_id: String,
    #[schemars(range(min = 1))]
    pub seq: u64,
    #[schemars(length(min = 1))]
    pub kind: String,
    pub payload: Value,
}

/// Codes are stable identifiers. Messages may reach the CLI and must omit secrets.
#[derive(Debug, Clone, Serialize)]
pub struct EngineError {
    pub code: &'static str,
    pub message: String,
}

impl EngineError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for EngineError {}

/// In-memory provider state owned by one admitted runtime execution.
#[derive(Default)]
pub struct ProviderRunState(Option<Box<dyn Any + Send>>);

impl ProviderRunState {
    pub fn state<T: Any + Default + Send>(&mut self) -> Result<&mut T, EngineError> {
        self.0
            .get_or_insert_with(|| Box::<T>::default())
            .downcast_mut()
            .ok_or_else(|| {
                EngineError::new("provider_state", "Provider changed during a native run.")
            })
    }
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> &str;

    /// Providers may associate opaque continuation state with this run only.
    async fn stream_in_run(
        &self,
        request: &ModelRequest,
        _state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.stream(request, emit).await
    }

    /// Image payloads are scoped to the current user message and never enter the journal.
    async fn stream_with_images_in_run(
        &self,
        request: &ModelRequest,
        images: &[ImagePart],
        state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        if !images.is_empty() {
            return Err(EngineError::new(
                "unsupported_capability",
                "The selected model is not verified for image input.",
            ));
        }
        self.stream_in_run(request, state, emit).await
    }

    async fn stream_with_images(
        &self,
        request: &ModelRequest,
        images: &[ImagePart],
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.stream_with_images_in_run(request, images, &mut ProviderRunState::default(), emit)
            .await
    }

    /// Return only after a verified terminal frame. Dropping the future cancels the request.
    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError>;
}
