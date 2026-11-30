//! Rust adapters for the provider-neutral Athena conversation protocol.

mod ollama;
mod openai_compatible;
mod sse;
mod stream;

pub use ollama::{ModelCapabilities, Ollama};
pub use openai_compatible::{CompatibleCapabilities, OpenAiCompatible};
