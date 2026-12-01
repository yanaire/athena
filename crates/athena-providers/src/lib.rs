//! Rust adapters for the provider-neutral Athena conversation protocol.

mod anthropic;
mod configured;
mod event_stream;
mod gemini;
mod mistral;
mod ollama;
mod openai_compatible;
mod reasoning;
mod responses;
mod retry;
mod secret;
mod sse;
mod stream;
mod vendor;
#[cfg(test)]
mod vendor_fixture;

pub use anthropic::Anthropic;
pub use configured::{desktop_provider, ConfiguredProvider, ProviderCapabilities, ProviderKind};
pub use gemini::Gemini;
pub use ollama::{ModelCapabilities, Ollama};
pub use openai_compatible::{
    BoundBearer, ChatCompletionsPreset, CompatibleCapabilities, OpenAiCompatible,
};
pub use responses::OpenAiResponses;

pub use reasoning::ReasoningEffort;
