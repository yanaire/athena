//! Synthetic projects only: no repository probes, connections, or work execution.
use super::*;
use crate::{Workspace, id};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

async fn get(routes: &Router, path: &str) -> Result<Value> {
    let request = Request::get(path)
        .header("x-t3-orchestration-protocol", WIRE["protocol"].to_string())
        .body(Body::empty())?;
    let response = routes.clone().oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 1024 * 1024).await?,
    )?)
}

fn fixture_projects(snapshot: &Value) -> Vec<&str> {
    snapshot["projects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_str().filter(|id| id.starts_with("p-")))
        .collect()
}

async fn check_reads(ui: &Workspace, expected: &[&str]) -> Result<()> {
    let host = &ui.0;
    let issued = OffsetDateTime::now_utc();
    let session: auth::Session = serde_json::from_value(json!({
        "id":id(),"method":"browser-session-cookie","subject":"fixture",
        "permissions":["orchestration:read"],"issued":issued,
        "expires":issued+Duration::hours(1),"client":{}
    }))?;
    let routes = routes()
        .layer(Extension(session.clone()))
        .with_state(host.clone());
    let initial = ui.initial();
    let changes = host.database.changes.subscribe();
    let direct = host.database.shell(false)?;
    let shell = get(&routes, "/api/orchestration/shell").await?;
    let listing = get(&routes, "/api/projects").await?;
    assert_eq!(shell["projects"], listing["projects"]);
    let returned = shell["projects"].as_array().unwrap();
    let raw = direct["projects"].as_array().unwrap();
    assert_eq!(returned.len(), raw.len());
    assert!(raw.iter().all(|row| returned.contains(row)));
    for input in [json!({}), json!({"compactShell":true})] {
        let event = rpc::first_test_chunk(
            host.clone(),
            &session,
            "orchestration.subscribeShell",
            input.clone(),
        )
        .await?;
        assert_eq!(event["snapshot"], shell);
        let method = "orchestration.getArchivedShellSnapshot";
        assert!(session.authorize(method).is_ok());
        let archived = host.request(method, &input)?;
        assert_eq!(archived["projects"], shell["projects"]);
    }
    assert_eq!(fixture_projects(&shell), expected);
    assert_eq!(initial, ui.initial());
    assert_eq!(shell["snapshotSequence"], direct["snapshotSequence"]);
    assert_eq!(shell["threads"], direct["threads"]);
    assert_eq!(direct, host.database.shell(false)?);
    assert!(!changes.has_changed()?);
    Ok(())
}

#[tokio::test]
async fn picker_order_is_stable_without_changing_internal_storage_or_bootstrap() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let open = || {
        open_control(
            Options::new(root.clone(), temp.path().join("profile")),
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    let ui = open()?;
    let initial = ui.initial();
    let project = initial["bootstrapProjectId"].as_str().unwrap();
    let rows = [
        ("p-z", 2, "main", "active"),
        ("p-archive", 1, "old", "archived"),
        ("p-y", 3, "main", "active"),
        ("p-a", 2, "main", "active"),
        ("p-first", 1, "main", "archived"),
        ("p-pinned", 4, "pin", "pinned"),
        ("p-removed", 1, "other", "deleted"),
    ];
    ui.0.database.transaction(|db, _| {
        let template = crate::db::project(db, project)?;
        for (id, day, group, status) in rows {
            let mut item = template.clone();
            let at = format!("2026-03-0{day}T12:00:00.000Z");
            let path = format!("/synthetic/{id}");
            let key = format!("fixture.invalid/org/{group}");
            item["id"] = json!(id);
            item["title"] = json!(id);
            item["workspaceRoot"] = json!(path);
            item["repositoryIdentity"] = json!({
                "canonicalKey": key, "rootPath": path,
                "locator": {
                    "source": "git-remote", "remoteName": "origin",
                    "remoteUrl": format!("https://{key}.git")
                }
            });
            item["createdAt"] = json!(at);
            item["updatedAt"] = json!(at);
            item["archivedAt"] = json!((status == "archived").then_some(&at));
            item["pinnedAt"] = json!((status == "pinned").then_some(&at));
            item["deletedAt"] = json!((status == "deleted").then_some(&at));
            db.execute(
                "INSERT INTO projects(id,data) VALUES (?,?)",
                (id, item.to_string()),
            )?;
        }
        Ok(())
    })?;
    // The picker drops archived projects and gives pins priority *after* grouping.
    // Among equal root checkouts, p-a (not the first inserted p-z) is its default.
    let expected = ["p-archive", "p-first", "p-a", "p-z", "p-y", "p-pinned"];
    let storage = ["p-z", "p-archive", "p-y", "p-a", "p-first", "p-pinned"];
    assert_eq!(fixture_projects(&ui.0.database.shell(false)?), storage);
    check_reads(&ui, &expected).await?;
    let former = Arc::downgrade(&ui.0);
    drop(ui);
    let reopened = crate::test_support::reopen_workspace(former, open).await?;
    assert_eq!(
        reopened.initial()["bootstrapProjectId"],
        initial["bootstrapProjectId"]
    );
    assert_eq!(
        reopened.initial()["bootstrapThreadId"],
        initial["bootstrapThreadId"]
    );
    assert_eq!(
        fixture_projects(&reopened.0.database.shell(false)?),
        storage
    );
    check_reads(&reopened, &expected).await?;
    Ok(())
}

#[tokio::test]
async fn archived_projects_still_have_a_shell_when_no_open_project_remains() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let ui = Workspace(open_control(
        Options::new(root, temp.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?);
    ui.0.database.transaction(|db, _| {
        db.execute(
            "UPDATE projects SET data=json_set(data,'$.archivedAt','2026-03-01T12:00:00.000Z')",
            [],
        )?;
        Ok(())
    })?;
    let project_list = ui.0.database.shell(false)?;
    let only = project_list["projects"].as_array().unwrap();
    assert_eq!(only.len(), 1);
    assert!(only[0]["archivedAt"].is_string());
    check_reads(&ui, &[]).await?;
    Ok(())
}
