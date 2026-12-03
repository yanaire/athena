//! Literature retrieval and evidence-bound research workflows for native hosts.
#![forbid(unsafe_code)]
pub mod autonomous;
pub mod budget;
pub mod citations;
pub mod discovery;
pub mod emg;
pub mod intelligence;
pub mod literature_pdf;
pub mod manuscript;
pub mod mission;
pub mod scheduled_measurement;
pub mod trial;
pub mod writing;
pub use athena_storage::fts_index;
