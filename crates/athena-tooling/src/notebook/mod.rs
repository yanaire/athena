//! Trusted, local scientific notebooks. WASI jobs use crate::run_analysis.
#![forbid(unsafe_code)]

pub mod kernel;
pub mod model;

pub use kernel::*;
pub use model::*;
