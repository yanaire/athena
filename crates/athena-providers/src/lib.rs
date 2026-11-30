//! Rust adapters for the provider-neutral Athena conversation protocol.

mod anthropic;
mod event_stream;
mod gemini;
mod ollama;
mod openai_compatible;
mod responses;
mod retry;
mod sse;
mod stream;
mod vendor;
#[cfg(test)]
mod vendor_fixture;

pub use anthropic::Anthropic;
pub use gemini::Gemini;
pub use ollama::{ModelCapabilities, Ollama};
pub use openai_compatible::{
    BoundBearer, ChatCompletionsPreset, CompatibleCapabilities, OpenAiCompatible,
};
pub use responses::OpenAiResponses;
