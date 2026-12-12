//! Repository discovery, hosting APIs, issue routing and code review.
use crate::{
    Host, Shared, config, db::records, digest, flag, git::Repo, id, now, process, required, vault,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

mod client;
pub(crate) use client::provider as remote_provider;
mod address;
pub(crate) mod clones;
mod documents;
mod issues;
mod login;
mod pr;
mod repositories;
mod routing;
mod trackers;
pub(crate) use routing::update_links;

pub(crate) async fn service(host: Shared) {
    tokio::join!(
        clones::service(host.clone()),
        pr::guide::service(host.clone()),
        pr::watch::service(host)
    );
}

#[derive(Default)]
pub(crate) struct Forge {
    clones: Mutex<HashMap<String, CancellationToken>>,
    changed: tokio::sync::Notify,
    pub(crate) watch_ready: tokio::sync::Notify,
    guide_ready: tokio::sync::Notify,
    signins: Mutex<HashMap<String, login::SignIn>>,
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}
fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

impl Host {
    pub(crate) fn forge_api(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "server.discoverSourceControl" => self.discover_source_control(),
            "sourceControl.cloneRepository"
            | "projectClone.start"
            | "projectClone.retry"
            | "projectClone.cancel"
            | "subscribeProjectClones" => self.clone_request(method, input),
            "sourceControl.lookupRepository"
            | "sourceControl.publishRepository"
            | "sourceControl.star"
            | "sourceControl.starred"
            | "sourceControl.appAccess" => self.repository_action(method, input),
            "sourceControl.signInStart"
            | "sourceControl.signInWait"
            | "sourceControl.signInCancel" => self.sign_in(method, input),
            "issues.linkedThreads" | "pullRequests.linkedThreads" => {
                self.linked_threads(input, method.starts_with("issues."))
            }
            s if s.starts_with("issueTrackers.") => self.tracker_request(method, input),
            s if s.starts_with("issues.") => self.issue_request(method, input),
            s if s.starts_with("pullRequests.") => self.pull_request(method, input),
            _ => bail!("Unsupported source control operation"),
        }
    }
}
