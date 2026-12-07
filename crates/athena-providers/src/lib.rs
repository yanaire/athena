//! Rust adapters for the provider-neutral Athena conversation protocol.

#![forbid(unsafe_code)]
mod anthropic;
pub mod antigravity;
mod attached_images;
mod configured;
mod event_stream;
mod gemini;
mod image;
pub mod local_runtime;
mod mistral;
pub mod network;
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
pub use attached_images::WithRunImages;
pub use configured::{desktop_provider, ConfiguredProvider, ProviderCapabilities, ProviderKind};
pub use gemini::Gemini;
pub use ollama::{ModelCapabilities, Ollama};
pub use openai_compatible::{
    BoundBearer, ChatCompletionsPreset, CompatibleCapabilities, OpenAiCompatible,
};
pub use responses::OpenAiResponses;

pub use reasoning::ReasoningEffort;
