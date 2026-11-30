//! Rust adapters for the provider-neutral Athena conversation protocol.

mod ollama;
mod stream;

pub use ollama::{ModelCapabilities, Ollama};
