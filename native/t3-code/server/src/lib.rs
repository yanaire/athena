//! The local T3 protocol host shared by the command-line and desktop applications.
#![forbid(unsafe_code)]

mod archive;
mod assets;
mod auth;
#[path = "../../common/awareness.rs"]
pub mod awareness;
mod config;
mod db;
mod device;
mod diagnostics;
mod events;
mod peer;
pub mod policy;
mod settlement;
mod voice;
pub use voice::Dictation;
mod cloud;
mod guest;
mod network;
mod web;
pub use device::{run as run_device_command, selected as device_command_selected};
pub use web::BUNDLED as WEB_BUNDLED;
mod files;
mod git;
mod mcp;
pub use mcp::bridge;
mod forge;
mod generation;
mod local;
mod native;
mod orchestration;
pub use local::{ConnectControl, request as local_request};
mod feedback;
mod preview;
mod process;
mod rpc;
mod schedule;
mod secrets;
mod server;
pub mod service;
mod sessions;
mod setup;
mod snapshots;
mod terminal;
#[cfg(test)]
mod test_support;
mod vault;
mod worker;
mod workflow;
mod workspace;

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

pub use diagnostics::distribution::launch_selected_release;
pub use native::{NativeHost, Workspace};
pub use preview::{BrowserEvent, BrowserView, agent::PRESETS as BROWSER_PRESETS};
pub use server::{LocalServer, start};

#[derive(Clone, Debug)]
pub struct Options {
    pub project: PathBuf,
    pub state: PathBuf,
    pub web: Option<PathBuf>,
    pub import_t3: Option<PathBuf>,
    pub roots: Vec<PathBuf>,
    pub port: u16,
    /// Keep the same origin when serving an optional web client.
    pub persistent_port: bool,
    /// An explicitly selected local address, or 0.0.0.0 to enumerate private interfaces.
    pub lan: Option<std::net::Ipv4Addr>,
    pub always_on: bool,
}

impl Options {
    pub fn new(project: PathBuf, state: PathBuf) -> Self {
        Self {
            project,
            state,
            web: None,
            import_t3: None,
            roots: Vec::new(),
            port: 0,
            persistent_port: false,
            lan: None,
            always_on: false,
        }
    }
}

struct Host {
    network: network::Network,
    always_on: bool,
    roots: files::Roots,
    preview: preview::Preview,
    devices: device::Devices,
    connect: cloud::Connect,
    voice: voice::Voice,
    suggestions: worker::suggestions::Suggestions,
    state: PathBuf,
    database: db::Database,
    auth: auth::Auth,
    remote: mcp::remote::Connections,
    link_answers: tokio::sync::Mutex<()>,
    grants: assets::Grants,
    origin: String,
    shutdown: tokio_util::sync::CancellationToken,
    terminals: terminal::Terminals,
    jobs: tokio::sync::Notify,
    focus: tokio::sync::watch::Sender<Option<String>>,
    hooks: schedule::listener::Listener,
    access: server::AccessListener,
    workflows: workflow::Workflows,
    forge: forge::Forge,
    apps: worker::apps::Registry,
    gateway: mcp::gateway::Gateway,
    setup: setup::Registry,
    config_lock: std::sync::Mutex<()>,
    diagnostics: diagnostics::Diagnostics,
    git_lock: std::sync::Mutex<()>,
    worktree_lock: std::sync::Mutex<()>,
}

type Shared = Arc<Host>;

static WIRE: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../contracts/wire.json")).expect("generated T3 contract")
});

fn timestamp(time: OffsetDateTime) -> String {
    time.format(&Rfc3339).expect("valid UTC date")
}

fn now() -> String {
    timestamp(OffsetDateTime::now_utc())
}

fn id() -> String {
    Uuid::new_v4().to_string()
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    let text = value[key]
        .as_str()
        .with_context(|| format!("Missing {key}"))?;
    ensure!(
        !text.trim().is_empty() && !text.contains('\0'),
        "Invalid {key}"
    );
    Ok(text)
}

fn flag(input: &Value, name: &str) -> bool {
    input[name].as_bool().unwrap_or(false)
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
