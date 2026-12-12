//! Management requests run separately from chat. Scope a session operation to
//! the selected project, provider instance, and authenticated client.
use super::*;
use crate::vault;
use std::path::Path;
mod auth;
mod catalog;
mod client;
mod install;
mod management;
pub(crate) use auth::{discover, load_credentials};
pub(super) use auth::{methods, run};
use client::Client;
pub(crate) use install::runtime;

#[derive(Debug)]
struct Failure(&'static str);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ACP {}", self.0.replace('_', " "))
    }
}
impl std::error::Error for Failure {}
pub(crate) fn reason(method: &str, error: &anyhow::Error) -> &'static str {
    if let Some(kind) = error.downcast_ref::<Failure>() {
        return kind.0;
    }
    match method {
        "server.prepareAcpRegistryAgent" | "server.uninstallAcpRegistryManagedBinary" => {
            "install_failed"
        }
        "server.importAcpRegistrySession" => "session_import_failed",
        "server.deleteAcpRegistrySession" => "session_delete_failed",
        "server.logoutAcpRegistry" => "logout_failed",
        "server.listAcpRegistryProviders" => "providers_list_failed",
        "server.setAcpRegistryProvider" | "server.disableAcpRegistryProvider" => {
            "provider_configuration_failed"
        }
        "server.searchAcpRegistry" => "registry_unavailable",
        _ => "probe_failed",
    }
}

fn profile(host: &Host, instance: &str) -> Result<Value> {
    let settings = host.database.settings()?;
    ensure!(
        providers::driver(&settings, instance).as_deref().ok() == Some("acpRegistry"),
        Failure("instance_not_found")
    );
    let profile = providers::runtime(&host.state, &settings, instance);
    ensure!(
        providers::binary("acpRegistry", &profile).is_some(),
        Failure("agent_not_configured")
    );
    Ok(profile)
}

pub(super) async fn probe(
    host: &Host,
    instance: &str,
    profile: &Value,
    folder: &Path,
) -> Result<()> {
    let mut conn = Client::open(host, profile, folder, false).await?;
    let result = conn.verify(host, instance, folder).await;
    let account = match result {
        Ok(data) => data,
        Err(e) if reason("", &e) == "authentication_failed" => {
            json!({"status":"unauthenticated","canLogout":conn.can_logout()})
        }
        Err(e) => return Err(e),
    };
    host.database
        .put("provider-auth", &identity("acpRegistry", profile), &account)?;
    Ok(())
}

pub(crate) async fn request(
    host: &Shared,
    method: &str,
    input: &Value,
    owner: &str,
) -> Result<Value> {
    match method {
        "server.searchAcpRegistry" => return catalog::search(host, input).await,
        "server.prepareAcpRegistryAgent" => {
            return install::prepare(host, required(input, "agentId")?, input).await;
        }
        "server.uninstallAcpRegistryManagedBinary" => {
            return install::uninstall(host, required(input, "agentId")?).await;
        }
        _ => {}
    }
    let instance = required(input, "instanceId")?;
    if method == "server.acceptAcpRegistryUrlAuth" {
        let consent = required(input, "elicitationId")?;
        let state = host.provider_setup("provider.auth.subscribe", input, owner)?;
        if state["interaction"]["type"] != "browser" || state["interaction"]["id"] != consent {
            return Ok(json!({"accepted":false}));
        }
        let event = json!({"instanceId":instance,"interactionId":consent,"flowId":state["flowId"],"response":{"type":"browser","action":"accept"}});
        return Ok(
            json!({"accepted":host.provider_setup("provider.auth.respond",&event,owner).is_ok()}),
        );
    }
    let profile = profile(host, instance)?;
    let operation = async {
        if method == "server.logoutAcpRegistry" {
            auth::logout(host, &profile).await?;
            host.database.put(
                "provider-auth",
                &identity("acpRegistry", &profile),
                &json!({"status":"unauthenticated","canLogout":false}),
            )?;
            host.database.config_changes.send_modify(|n| *n += 1);
            return Ok(json!({"loggedOut":true}));
        }
        let project = required(input, "projectId")?;
        let cwd = host.project_root(
            &host
                .project(project)
                .context(Failure("project_not_found"))?,
        )?;
        let conn = Client::open(host, &profile, &cwd, false).await?;
        management::request(host, conn, &cwd, &profile, method, input).await
    };
    tokio::time::timeout(Duration::from_secs(90), operation)
        .await
        .context("ACP operation timed out")?
}
