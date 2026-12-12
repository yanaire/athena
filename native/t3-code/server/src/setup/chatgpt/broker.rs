//! A managed Codex asks the owning process for access over private local
//! IPC. Arguments contain an identity digest, never a credential. The
//! selector stops matching after sign-out or a change of account.
use super::*;
use std::path::Path;
use tokio::io::AsyncWriteExt;
pub(crate) const ACTION: &str = "__managed-chatgpt-token";

fn selector(saved: &Value) -> String {
    digest(json!([saved["clientId"], saved["subject"], saved["idToken"]]).to_string())
}

pub(crate) fn managed(profile: &Value) -> bool {
    profile["setupMode"] == "managed"
}

pub(crate) fn runtime(state: &Path, instance: &str, profile: &mut Value) {
    if !managed(profile) {
        return;
    }
    let home = state
        .join("managed")
        .join(format!("codex-home-{}", digest(instance)));
    let path = install::current(state, "codex")
        .map(|(_, p)| p)
        .unwrap_or_else(|| state.join("managed/codex/installation-required"));
    *profile = json!({"setupMode":"managed","homePath":home,"binaryPath":path,"customModels":profile["customModels"]});
}

pub(crate) fn args(host: &Host, instance: &str, profile: &Value) -> Result<Vec<String>> {
    if !managed(profile) {
        return Ok(vec![]);
    }
    let (_, executable) = install::current(&host.state, "codex")
        .context("Install managed Codex before starting this session")?;
    ensure!(
        Path::new(required(profile, "binaryPath")?) == executable,
        "Managed executable changed. Try again."
    );
    let home = PathBuf::from(required(profile, "homePath")?);
    ensure!(
        !home.is_symlink() && home.parent() == Some(host.state.join("managed").as_path()),
        "Invalid managed Codex home"
    );
    std::fs::create_dir_all(&home)?;
    let saved = Profiles::load(host, instance)?;
    let account = saved
        .active()
        .context("Sign in to your managed ChatGPT account first")?;
    let args = json!([
        ACTION,
        host.state,
        instance,
        host.database.environment,
        selector(account)
    ]);
    let exe = json!(std::env::current_exe()?);
    let auth = format!("{{command={exe},args={args},timeout_ms=80000,refresh_interval_ms=30000}}");
    let provider = format!(
        "model_providers.openai_token_sharing={{name=\"OpenAI Token Sharing\",base_url=\"https://api.openai.com/v1\",model_catalog_url=\"https://api.openai.com/v1/models\",wire_api=\"responses\",requires_openai_auth=false,supports_websockets=false,auth={auth}}}"
    );
    Ok([
        "model_provider=\"openai_token_sharing\"",
        &provider,
        "features.api_key_model_discovery=true",
        "features.multi_agent=false",
        "features.multi_agent_v2=false",
        "agents.enabled=false",
    ]
    .into_iter()
    .flat_map(|v| ["-c".to_owned(), v.to_owned()])
    .collect())
}

pub(crate) fn isolate(cmd: &mut std::process::Command) {
    for name in [
        "ACCESS_TOKEN",
        "T3CODE_CODEX_LAUNCH_ARGS",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "OPENAI_API_BASE",
        "CODEX_API_KEY",
        "OPENAI_ORGANIZATION",
        "OPENAI_PROJECT",
    ] {
        cmd.env_remove(name);
    }
}

async fn renew(data: &mut Value) -> Result<()> {
    let issuer = Provider::open().await?;
    let issued = oidc::now_ms();
    let token = issuer
        .exchange(&[
            ("grant_type", "refresh_token"),
            ("client_id", registered(data)?),
            ("refresh_token", required(data, "refreshToken")?),
            ("resource", oidc::RESOURCE),
        ])
        .await?;
    required(&token, "refresh_token")?;
    oidc::merge_tokens(data, &token, issued)
}

pub(crate) async fn access(host: &Host, input: &Value) -> Result<Value> {
    let instance = required(input, "instanceId")?;
    ensure!(
        input["environmentId"] == host.database.environment,
        "Environment changed"
    );
    let settings = host.database.settings()?;
    ensure!(
        providers::driver(&settings, instance)? == "codex"
            && managed(&providers::config(&settings, instance)),
        "Managed Codex disabled"
    );
    let _guard = lock(host, instance).await?;
    let mut saved = Profiles::load(host, instance)?;
    let data = saved.active().context("Account signed out")?;
    ensure!(input["profileKey"] == selector(data), "Account changed");
    ensure!(
        data["scopes"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == oidc::SHARING)),
        "Sharing disabled"
    );
    let now = oidc::now_ms();
    let expires = data["expiresAt"].as_i64().unwrap_or_default();
    if expires <= now + 180_000
        && data["earliestRefreshAt"].as_i64().is_none_or(|t| t <= now)
        && data["refreshToken"].is_string()
    {
        let mut refreshed = data.clone();
        match renew(&mut refreshed).await {
            Ok(()) => {
                let entry = saved
                    .sessions
                    .iter_mut()
                    .find(|v| v["clientId"] == refreshed["clientId"])
                    .context("Missing profile")?;
                *entry = refreshed;
                saved.save(host, instance)?;
            }
            Err(_) if expires > oidc::now_ms() => {}
            Err(_) => bail!("Could not renew ChatGPT connection"),
        }
    }
    let profile = saved.active().context("No active profile")?;
    ensure!(
        profile["expiresAt"]
            .as_i64()
            .is_some_and(|t| t > oidc::now_ms()),
        "Account expired"
    );
    Ok(json!({"token":required(profile,"accessToken")?}))
}

pub(crate) async fn helper() -> Result<()> {
    let params: Vec<_> = std::env::args().skip(2).collect();
    ensure!(
        params.len() == 4 && params[3].len() == 64,
        "Missing managed profile selector"
    );
    let result = crate::local::request(
        Path::new(&params[0]),
        "host.managedChatGpt",
        json!({
            "instanceId":params[1],"environmentId":params[2],"profileKey":params[3]
        }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Managed ChatGPT connection unavailable"))?;
    let mut output = tokio::io::stdout();
    output
        .write_all(required(&result, "token")?.as_bytes())
        .await?;
    output.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn scoped_ipc_requires_current_identity_and_stores_only_sealed_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let opts = crate::Options::new(project, temp.path().join("state"));
        let host =
            crate::server::open_host(opts, String::new(), "test", 0, CancellationToken::new())
                .unwrap();
        host.update_config(
            &json!({"patch":{"providers":{"codex":{"enabled":true,"setupMode":"managed"}}}}),
        )
        .unwrap();
        let mut profiles = Profiles::default();
        let client = "oaiapp_demo";
        let entry = json!({"clientId":client,"subject":"user","email":"test@example.invalid","idTokenHint":"do-not-save"});
        let token = "isolated-local-token";
        let credentials = json!({"clientId":client,"subject":"user","email":entry["email"],"scopes":[oidc::SHARING],"accessToken":token,
            "idToken":"test-only","expiresAt":oidc::now_ms()+500_000});
        profiles.adopt(entry.clone(), credentials.clone()).unwrap();
        assert!(profiles.registrations[0].get("idTokenHint").is_none());
        profiles.save(&host, "codex").unwrap();
        assert!(
            !host
                .database
                .list("vault")
                .unwrap()
                .iter()
                .any(|v| v.to_string().contains(token))
        );
        let request = json!({"instanceId":"codex","environmentId":host.database.environment,"profileKey":selector(&credentials)});
        assert_eq!(access(&host, &request).await.unwrap()["token"], token);
        assert!(access(&host,&json!({"instanceId":"codex","environmentId":"foreign","profileKey":selector(&credentials)})).await.is_err());
        let mut other = credentials.clone();
        other["subject"] = json!("other");
        let mut registration = entry.clone();
        registration["subject"] = json!("other");
        assert!(profiles.adopt(registration, other).is_err());
        let mut changed = credentials.clone();
        changed["idToken"] = json!("new-session");
        profiles.adopt(entry, changed).unwrap();
        profiles.save(&host, "codex").unwrap();
        assert!(access(&host, &request).await.is_err());
        assert!(!host.config().unwrap().to_string().contains(token));
        assert!(
            !host
                .provider_setup(
                    "provider.auth.subscribe",
                    &json!({"instanceId":"codex"}),
                    "desktop"
                )
                .unwrap()
                .to_string()
                .contains(token)
        );
    }
}
