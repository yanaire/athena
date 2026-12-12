//! Query the upstream compatibility baseline. Native packages have their
//! own trusted distribution channel and never run the JS installer.
use super::*;
use crate::{Shared, config, events, process};
use semver::Version;
use std::{sync::LazyLock, time::Duration};

static ACCESS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(2));
pub(super) fn version(spec: &str) -> Result<Version> {
    let v = Version::parse(spec)
        .ok()
        .filter(|v| spec.len() <= 64 && v.build.is_empty())
        .context("Invalid release version")?;
    Ok(v)
}
fn parse(spec: &str, data: &Value) -> Result<Value> {
    let manifest = data.as_array().and_then(|v| v.first()).unwrap_or(data);
    if manifest["error"]["code"] == "E404" {
        return Ok(Value::Null);
    }
    let id = manifest
        .as_str()
        .or(manifest["version"].as_str())
        .context("Registry returned invalid release metadata")?;
    version(id)?;
    ensure!(
        matches!(spec, "latest" | "nightly") || id == spec,
        "Registry returned the wrong version"
    );
    let mut out = json!({"version":id});
    if let Some(migration) = manifest["t3code"]["databaseMigration"].as_i64() {
        out["databaseMigration"] = json!(migration);
    }
    Ok(out)
}
async fn fetch(spec: &str) -> Result<Value> {
    let _permit = ACCESS.acquire().await?;
    if let Some(path) = config::executable("npm") {
        let package = format!("t3@{spec}");
        let body = tokio::task::spawn_blocking(move || {
            let mut cmd = std::process::Command::new(path);
            cmd.args(["view", "--global", "--json", &package, "version", "t3code"])
                .env("npm_config_ignore_scripts", "true");
            process::output(&mut cmd, &[], &[0, 1], 15, 256 * 1024, "npm view")
        })
        .await??;
        return parse(
            spec,
            &serde_json::from_slice(&body).context("Invalid registry response")?,
        );
    }
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .get(format!("https://registry.npmjs.org/t3/{spec}"))
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("The registry could not be reached"))?;
    if response.status() == 404 {
        return Ok(Value::Null);
    }
    ensure!(response.status().is_success(), "Release lookup failed");
    parse(spec, &events::json(response, 1024 * 1024).await?)
}
pub(crate) async fn release(host: &Shared, input: &Value) -> Result<Value> {
    let spec = required(input, "spec")?;
    if matches!(spec, "latest" | "nightly") {
        crate::policy::check_update(Some(spec), None)?;
    } else {
        crate::policy::check_update(None, Some(spec))?;
    }
    // A managed mirror must not silently fall back to the public npm registry.
    ensure!(
        crate::policy::feed().is_none(),
        "Use the managed release feed"
    );
    if !matches!(spec, "latest" | "nightly") {
        version(spec)?;
    }
    {
        let cache = host
            .diagnostics
            .npm
            .lock()
            .map_err(|_| anyhow::anyhow!("Registry cache unavailable"))?;
        if let Some((at, value)) = cache.get(spec)
            && at.elapsed() < Duration::from_secs(60)
        {
            return Ok(value.clone());
        }
    }
    let data = fetch(spec).await?;
    if let Ok(mut cache) = host.diagnostics.npm.lock() {
        if cache.len() >= 32 {
            cache.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
        }
        if cache.len() < 32 {
            cache.insert(spec.to_string(), (Instant::now(), data.clone()));
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_and_track() {
        let entry = json!([{"version":"1.0.8-nightly.11","t3code":{"databaseMigration":169}}]);
        assert_eq!(parse("nightly", &entry).unwrap()["databaseMigration"], 169);
        assert!(parse("1.0.9", &entry).is_err());
        assert!(version("https://registry.invalid").is_err());
        assert!(version("1.2.3+build").is_err());
        assert!(
            parse("latest", &json!({"error":{"code":"E404"}}))
                .unwrap()
                .is_null()
        );
    }
}
