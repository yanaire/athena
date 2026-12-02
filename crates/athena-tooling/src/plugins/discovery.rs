//! Observe SDK installations without installing packages or trusting ambient PATH.
use super::{Adapter, ExecutionAdapter, InstalledKind, Plugin};
use athena_core::EngineError;
use serde::Serialize;
use std::path::Path;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Ready,
    NotInstalled,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Discovery {
    pub availability: Availability,
    pub reason: &'static str,
    pub executable_sha256: Option<String>,
}

impl Discovery {
    fn unavailable(availability: Availability, reason: &'static str) -> Self {
        Self {
            availability,
            reason,
            executable_sha256: None,
        }
    }
}

pub async fn discover(
    plugin: &'static Plugin,
    root: &Path,
    cancel: &CancellationToken,
) -> Result<Discovery, EngineError> {
    use Availability::*;
    if cancel.is_cancelled() {
        return Err(crate::cancelled());
    }
    if !plugin.supported() {
        return Ok(Discovery::unavailable(
            Unsupported,
            "platform_or_launcher_unavailable",
        ));
    }
    let installed = match plugin.installed(root) {
        Ok(Some(adapter)) => adapter,
        Ok(None) => {
            let reason = match plugin.adapter {
                Adapter::Local(kind) if kind.system_executable().is_some() => {
                    "system_candidate_requires_registration"
                }
                Adapter::Local(_) => "no_registered_executable",
                Adapter::Python(_) => "no_managed_environment",
            };
            return Ok(Discovery::unavailable(NotInstalled, reason));
        }
        Err(err) => return Ok(Discovery::unavailable(Unsupported, err.code)),
    };
    let result = match &installed.kind {
        InstalledKind::Python(package, python) => {
            python
                .verify_packages(*package, &plugin.manifest.dependencies, cancel)
                .await
        }
        InstalledKind::Local(local) => local.probe(cancel).await,
    };
    match result {
        Ok(()) => Ok(Discovery {
            availability: Ready,
            reason: "live_probe_and_executable_digest",
            executable_sha256: Some(installed.environment().executable_sha256),
        }),
        Err(err) if err.code == "cancelled" => Err(err),
        Err(err) => Ok(Discovery::unavailable(Unsupported, err.code)),
    }
}

pub(super) fn freecad() -> Discovery {
    if crate::freecad::installation().is_some() {
        Discovery::unavailable(
            Availability::Unsupported,
            "system_candidate_without_sdk_adapter",
        )
    } else {
        Discovery::unavailable(Availability::NotInstalled, "no_system_freecad_runtime")
    }
}
