//! Only the explicit desktop status response carries a launch diagnostic.
//! Do not make this a startup probe or let a failed check remove a model.
use super::*;
use crate::{Options, Workspace};

fn query() -> Value {
    json!({"instanceId":"codex","fresh":true,"refreshModels":true})
}

fn codex(config: &Value) -> &Value {
    config["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["instanceId"] == "codex")
        .unwrap()
}

#[test]
fn check_is_bound_to_one_explicit_profile() {
    let mut p = Instance {
        id: "codex".into(),
        driver: "codex".into(),
        profile: json!({"binaryPath":"-fixture","homePath":"first"}),
        identity: "first".into(),
        usage: false,
        managed: false,
    };
    assert!(p.explicit_check(&query()));
    for (name, value) in [
        ("instanceId", Value::Null),
        ("instanceId", json!("other")),
        ("cwd", json!("project")),
        ("fresh", json!(false)),
        ("refreshModels", json!(false)),
        ("limitsOnly", json!(true)),
        ("modelCatalogOnly", json!(true)),
        ("omitProviders", json!(true)),
        ("reloadSecrets", json!(true)),
    ] {
        let mut input = query();
        input[name] = value;
        assert!(!p.explicit_check(&input), "{name}");
    }
    let key = p.check_key();
    p.id = "alternate".into();
    assert_ne!(key, p.check_key());
    p.id = "codex".into();
    p.profile["homePath"] = json!("second");
    assert_ne!(key, p.check_key());
    p.profile["homePath"] = json!("first");
    p.profile["binaryPath"] = json!("-replacement");
    assert_ne!(key, p.check_key());
    p.managed = true;
    assert!(!p.explicit_check(&query()));
    p.managed = false;
    p.driver = "claudeAgent".into();
    assert!(!p.explicit_check(&query()));
}

#[test]
fn failed_checks_do_not_display_cached_account_or_process_details() {
    for fault in [
        CheckFailure::Launch,
        CheckFailure::Initialize,
        CheckFailure::Timeout,
        CheckFailure::Unavailable,
    ] {
        let mut row = json!({"installed":true,"status":"ready","message":"placeholder",
            "auth":{"status":"authenticated","email":"stale@example.invalid"},
            "usageLimits":{"windows":[1]},"models":[{"slug":"kept"}],"version":"1.2.3"});
        let failure = anyhow::anyhow!("never return this CLI output").context(fault);
        failure
            .downcast_ref::<CheckFailure>()
            .unwrap()
            .apply(&mut row);
        assert_eq!(row["installed"], fault != CheckFailure::Launch);
        assert_eq!(row["status"], "error");
        assert_eq!(row["message"], fault.to_string());
        assert_eq!(row["auth"], json!({"status":"unknown"}));
        assert!(row.get("usageLimits").is_none());
        assert_eq!(row["models"][0]["slug"], "kept");
        assert_eq!(
            row["version"].is_string(),
            fault == CheckFailure::Initialize
        );
    }
}

#[tokio::test]
async fn desktop_explicit_check_does_not_cache_a_launch_failure() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    let home = root.join("home");
    std::fs::create_dir(&project)?;
    std::fs::create_dir(&home)?;
    // An inert, non-executable file exists, so discovery succeeds but spawning
    // fails. Use an absolute path to avoid invoking an installed provider.
    let file = root.join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&file, b"fixture")?;
    let host = crate::server::open_control(
        Options::new(project, root.join("state")),
        String::new(),
        &crate::auth::secret(),
        0,
        Default::default(),
    )?;
    let ui = Workspace(host.clone());
    ui.call(
        "server.updateSettings",
        json!({"patch":{"providers":{"codex":{
            "setupMode":"existing","binaryPath":file,"homePath":home
        }}}}),
    )
    .await?;
    let action = "server.refreshProviders";
    let before = ui.call("server.getConfig", json!({})).await?;
    assert_eq!(codex(&before)["status"], "ready");
    let read = request(&host, action, &query(), false).await?;
    assert_eq!(codex(&read)["status"], "ready");
    let checked = ui.call(action, query()).await?;
    let row = codex(&checked);
    assert_eq!(row["status"], "error");
    assert_eq!(row["installed"], false);
    assert_eq!(row["message"], CheckFailure::Launch.to_string());
    assert_eq!(row["auth"]["status"], "unknown");
    assert_eq!(row["skills"], json!([]));
    let after = ui.call("server.getConfig", json!({})).await?;
    for key in ["installed", "enabled", "status", "models", "auth", "setup"] {
        assert_eq!(codex(&after)[key], codex(&before)[key], "{key}");
    }
    assert_eq!(
        host.database.read(|db| Ok(
            db.query_row("SELECT count(*) FROM outbox", [], |r| r.get::<_, i64>(0))?
        ))?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn desktop_explicit_check_distinguishes_local_setup_failure_from_discovery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("PRIVATE-host");
    let project = root.join("project");
    let home = root.join("home");
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir(&home)?;
    let file = root.join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&file, b"inert fixture")?;
    let host = crate::server::open_control(
        Options::new(project, root.join("state")),
        String::new(),
        &crate::auth::secret(),
        0,
        Default::default(),
    )?;
    let ui = Workspace(host.clone());
    ui.call(
        "server.updateSettings",
        json!({"patch":{"providers":{"codex":{
            "setupMode":"existing","binaryPath":file,"homePath":home
        }}}}),
    )
    .await?;
    // A plain file where the work folder should be stops status() before
    // any version or app-server command. No platform-specific permissions.
    let blocker = host.state.join("provider-setup");
    std::fs::File::create_new(&blocker)?;
    let action = "server.refreshProviders";
    let before = ui.call("server.getConfig", json!({})).await?;
    assert_eq!(codex(&before)["status"], "ready");
    let read = request(&host, action, &query(), false).await?;
    assert_eq!(codex(&read)["status"], "ready");
    let checked = ui.call(action, query()).await?;
    let row = codex(&checked);
    assert_eq!(row["status"], "error");
    assert_eq!(row["installed"], true);
    assert_eq!(row["auth"], json!({"status":"unknown"}));
    assert_eq!(
        row["message"],
        "Could not complete the Codex provider status check."
    );
    assert_eq!(row["skills"], json!([]));
    assert_eq!(row["slashCommands"], json!([]));
    assert!(row["version"].is_null() && row.get("usageLimits").is_none());
    assert!(!checked.to_string().contains("PRIVATE-host"));
    assert!(!checked.to_string().contains("provider-setup"));
    assert!(blocker.is_file());
    let after = ui.call("server.getConfig", json!({})).await?;
    for key in ["installed", "enabled", "status", "models", "auth", "setup"] {
        assert_eq!(codex(&after)[key], codex(&before)[key], "{key}");
    }
    Ok(())
}
