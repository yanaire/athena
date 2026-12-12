//! Only local, temporary settings stores. No provider or network required.
use super::*;
use crate::{Options, Workspace, auth, server};

fn open(root: &Path) -> Result<Workspace> {
    let work = root.join("project");
    std::fs::create_dir_all(&work)?;
    Ok(Workspace(server::open_control(
        Options::new(work, root.join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?))
}
async fn write(ui: &Workspace, patch: Value) -> Result<Value> {
    ui.call("server.updateSettings", json!({"patch":patch}))
        .await
}
async fn read(ui: &Workspace) -> Result<Value> {
    ui.call("server.getSettings", json!({})).await
}
fn change(provider: &str, model: &str, favorite: bool) -> Value {
    json!({"setModelFavorites":[{"provider":provider,"model":model,"favorite":favorite}]})
}

#[tokio::test]
async fn model_favorites_are_ordered_exact_instance_edits_not_provider_defaults() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ui = open(dir.path())?;
    let mut updates = ui.config_changes();
    assert!(read(&ui).await?["favorites"].is_null());
    let set = change(" codex_team ", "  sol\u{feff}", true);
    let first = write(&ui, set.clone()).await?;
    assert_eq!(
        first["favorites"],
        json!([{"provider":"codex_team","model":"sol"}])
    );
    assert!(first.get("setModelFavorites").is_none());
    assert!(updates.has_changed()?);
    updates.borrow_and_update();
    assert_eq!(write(&ui, set).await?, first);
    let result = write(
        &ui,
        json!({"promptSuggestionsEnabled":true,
        "setModelFavorites":[
            {"provider":"codex","model":"sol","favorite":true},
            {"provider":"codex_team","model":"Sol","favorite":true},
            {"provider":"codex_team","model":"sol","favorite":false},
            {"provider":"codex_team","model":"sol","favorite":true},
            {"provider":"codex_team","model":"missing","favorite":false}
        ]}),
    )
    .await?;
    assert_eq!(
        result["favorites"],
        json!([
        {"provider":"codex","model":"sol"},
        {"provider":"codex_team","model":"Sol"},
        {"provider":"codex_team","model":"sol"}])
    );
    assert_eq!(result["promptSuggestionsEnabled"], true);
    assert!(result.get("providerInstances").is_none());
    assert!(result.get("defaultModelSelection").is_none());
    assert_eq!(read(&ui).await?, result);
    let other = tempfile::tempdir()?;
    assert!(read(&open(other.path())?).await?["favorites"].is_null());
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, || open(dir.path())).await?;
    assert_eq!(read(&ui).await?, result);
    Ok(())
}

#[tokio::test]
async fn favorite_migration_is_one_shot_even_after_clearing_the_list() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ui = open(dir.path())?;
    let legacy = json!({"favorites":[{"provider":"codex","model":"legacy"}],
        "providerModelPreferences":{"codex":{"hiddenModels":["stale"]}}});
    let first = write(
        &ui,
        json!({"migrateModelPreferences":legacy,"setModelFavorites":[
        {"provider":"codex","model":"sol","favorite":true}]}),
    )
    .await?;
    assert_eq!(
        first["favorites"],
        json!([{"provider":"codex","model":"legacy"},{"provider":"codex","model":"sol"}])
    );
    assert_eq!(
        first["providerModelPreferences"],
        json!({"codex":{"hiddenModels":["stale"],"modelOrder":[]}})
    );
    assert!(first.get("migrateModelPreferences").is_none());
    let next=write(&ui,json!({"favorites":[{"provider":"codex","model":"saved"},{"provider":"codex","model":"saved"}],
        "setModelFavorites":[{"provider":"codex","model":"saved","favorite":false}]})).await?;
    assert_eq!(next["favorites"], json!([]));
    assert_eq!(
        write(&ui, json!({"migrateModelPreferences":legacy})).await?,
        next
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_favorite_changes_keep_independent_client_updates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ui = open(dir.path())?;
    write(&ui, change("codex", "old", true)).await?;
    let mut jobs = tokio::task::JoinSet::new();
    let gate = std::sync::Arc::new(tokio::sync::Barrier::new(9));
    for index in 0..9 {
        let gate = gate.clone();
        let client = ui.clone();
        jobs.spawn(async move {
            gate.wait().await;
            let patch = if index == 8 {
                change("codex", "old", false)
            } else {
                change("codex", &format!("m{index}"), true)
            };
            write(&client, patch).await
        });
    }
    while let Some(result) = jobs.join_next().await {
        result??;
    }
    let settings = read(&ui).await?;
    let rows = settings["favorites"]
        .as_array()
        .context("missing favorites")?;
    assert_eq!(rows.len(), 8);
    for index in 0..8 {
        assert!(rows.contains(&json!({"provider":"codex","model":format!("m{index}")})));
    }
    Ok(())
}

#[tokio::test]
async fn invalid_favorite_changes_reject_the_whole_patch_without_notifications() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ui = open(dir.path())?;
    let first = write(&ui, change("codex", "sol", true)).await?;
    let updates = ui.config_changes();
    for patch in [
        json!({"setModelFavorites":null}),
        json!({"favorites":{}}),
        json!({"setModelFavorites":[{"provider":"ok","model":"a","favorite":true},
            {"provider":"ok","model":"b","favorite":"false"}],"promptSuggestionsEnabled":true}),
        json!({"setModelFavorites":[{"instanceId":"codex","slug":"sol","favorite":true}]}),
        change("bad id", "sol", false),
        change("1invalid", "sol", true),
        change(&"a".repeat(65), "sol", true),
        change("codex", " \u{feff}", true),
        json!({"projectSettingsOverrides":{"demo":{"favorites":[]}}}),
    ] {
        assert!(write(&ui, patch.clone()).await.is_err(), "{patch}");
    }
    assert!(
        ui.0.database
            .update_settings(&ui.0, &change("codex", "sol", false), Some("demo"))
            .is_err()
    );
    assert_eq!(read(&ui).await?, first);
    assert!(!updates.has_changed()?);
    Ok(())
}

#[test]
fn favorite_changes_use_the_normal_settings_write_permission() -> Result<()> {
    let now = time::OffsetDateTime::now_utc();
    let input = json!({"patch":change("codex","sol",true)});
    for (scopes, allowed) in [
        (&["orchestration:read"][..], false),
        (&["providers:manage"][..], false),
        (&["settings:write"][..], true),
    ] {
        let session: auth::Session = serde_json::from_value(
            json!({"id":id(),"subject":"fixture","permissions":scopes,
            "issued":now,"expires":now+time::Duration::hours(1),"method":"browser-session-cookie","client":{}}),
        )?;
        let operation = crate::mcp::settings::permission(&input, &session);
        assert_eq!(session.authorize(operation).is_ok(), allowed);
    }
    Ok(())
}
