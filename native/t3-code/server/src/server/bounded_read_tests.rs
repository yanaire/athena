//! Read the same in-process routes before and after a synthetic project change.
use super::*;
use crate::{id, required};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

fn session(permissions: &[&str]) -> Result<auth::Session> {
    let issued = OffsetDateTime::now_utc();
    Ok(serde_json::from_value(json!({
        "id":id(),"method":"browser-session-cookie","subject":"fixture",
        "permissions":permissions,"issued":issued,"expires":issued+Duration::hours(1),"client":{}
    }))?)
}

async fn get(router: &Router, path: &str, protocol: &str, status: StatusCode) -> Result<String> {
    let request = Request::get(path)
        .header("x-t3-orchestration-protocol", protocol)
        .body(Body::empty())?;
    let response = router.clone().oneshot(request).await?;
    assert_eq!(response.status(), status);
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1024 * 1024).await?;
    if !bytes.is_empty() {
        assert_eq!(parts.headers[header::CONTENT_TYPE], "application/json");
    }
    Ok(String::from_utf8(bytes.to_vec())?)
}

#[tokio::test]
async fn bounded_snapshot_distinguishes_an_archived_project_from_a_missing_thread() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let host = open_control(
        Options::new(root, temp.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?;
    let thread = required(&host.database.initial, "bootstrapThreadId")?;
    let project = required(&host.database.initial, "bootstrapProjectId")?;
    // Smallest transcript with a valid earlier-page cursor. No worker is started.
    host.database.transaction(|db, _| {
        let mut projection = crate::db::Projection::load(db, thread)?;
        let at = crate::now();
        for i in 0..=100 {
            let message = format!("text-{i}");
            projection.add(
                "turnItems",
                json!({
                    "id":format!("row-{i}"), "type":"assistant_message", "ordinal":i+1,
                    "threadId":thread, "messageId":message, "text":message, "status":"completed",
                    "runId":null,"nodeId":null,"providerThreadId":null,"providerTurnId":null,
                    "nativeItemRef":null,"parentItemId":null,"title":null,"streaming":false,
                    "startedAt":at,"completedAt":at,"updatedAt":at
                }),
            );
            projection.add(
                "messages",
                json!({
                    "id":message,"threadId":thread,"runId":null,"nodeId":null,"role":"assistant",
                    "createdBy":"agent","creationSource":"provider","text":message,"attachments":[],
                    "streaming":false,"createdAt":at,"updatedAt":at
                }),
            );
        }
        projection.save(db)
    })?;
    let ready = routes()
        .layer(Extension(session(&["orchestration:read"])?))
        .with_state(host.clone());
    let denied = routes()
        .layer(Extension(session(&[])?))
        .with_state(host.clone());
    let anonymous = routes().with_state(host.clone());
    let protocol = WIRE["protocol"].to_string();
    let endpoint = format!("/api/orchestration/threads/{thread}");
    let bounded = format!("{endpoint}/bounded");
    let absent = "/api/orchestration/threads/not-created/bounded";
    let initial: Value =
        serde_json::from_str(&get(&ready, &bounded, &protocol, StatusCode::OK).await?)?;
    assert_eq!(initial["projection"]["thread"]["id"], thread);
    let cursor = required(&initial, "historyCursor")?;
    let earlier = format!("{endpoint}/history?cursor={cursor}");
    for archived in [true, false, true] {
        host.request(
            "projects.mutate",
            &json!({
                "commandId":id(),"type":"project.update","projectId":project,"archived":archived
            }),
        )?;
        let current = get(&ready, &bounded, &protocol, StatusCode::OK).await?;
        let body: Value = serde_json::from_str(&current)?;
        assert_eq!(body["projection"], initial["projection"]);
        let page: Value =
            serde_json::from_str(&get(&ready, &earlier, &protocol, StatusCode::OK).await?)?;
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["item"]["text"], "text-0");
        let shell: Value = serde_json::from_str(
            &get(
                &ready,
                "/api/orchestration/shell",
                &protocol,
                StatusCode::OK,
            )
            .await?,
        )?;
        let list: Value =
            serde_json::from_str(&get(&ready, "/api/projects", &protocol, StatusCode::OK).await?)?;
        assert_eq!(shell["projects"], list["projects"]);
        assert_eq!(shell["projects"][0]["archivedAt"].is_string(), archived);
        assert_eq!(shell["threads"][0]["id"], thread);
    }
    let remove = |force| {
        host.request(
            "projects.mutate",
            &json!({"commandId":id(),"type":"project.delete","projectId":project,"force":force}),
        )
    };
    assert!(remove(false).is_err());
    get(&ready, &bounded, &protocol, StatusCode::OK).await?;
    for cursor in ["bad", "v1-9-expired"] {
        assert!(
            get(
                &ready,
                &format!("{endpoint}/history?cursor={cursor}"),
                &protocol,
                StatusCode::NOT_FOUND
            )
            .await?
            .is_empty()
        );
    }
    remove(true)?;
    let shell: Value = serde_json::from_str(
        &get(
            &ready,
            "/api/orchestration/shell",
            &protocol,
            StatusCode::OK,
        )
        .await?,
    )?;
    let list: Value =
        serde_json::from_str(&get(&ready, "/api/projects", &protocol, StatusCode::OK).await?)?;
    assert_eq!(shell["projects"], list["projects"]);
    assert!(
        get(&ready, &earlier, &protocol, StatusCode::NOT_FOUND)
            .await?
            .is_empty()
    );
    assert_eq!(shell["projects"], json!([]));
    assert_eq!(shell["threads"], json!([]));
    for path in [bounded.as_str(), absent] {
        for (router, revision, status) in [
            (&anonymous, protocol.as_str(), StatusCode::UNAUTHORIZED),
            (&denied, protocol.as_str(), StatusCode::FORBIDDEN),
            (&ready, "incompatible", StatusCode::UPGRADE_REQUIRED),
        ] {
            assert!(get(router, path, revision, status).await?.is_empty());
        }
    }
    // Other HTTP representations are deliberately outside this change.
    for suffix in ["", "/transcript", "/history?cursor=bad"] {
        assert!(
            get(
                &ready,
                &format!("{endpoint}{suffix}"),
                &protocol,
                StatusCode::NOT_FOUND
            )
            .await?
            .is_empty()
        );
    }
    let gone = get(&ready, &bounded, &protocol, StatusCode::NOT_FOUND).await?;
    let missing = get(&ready, absent, &protocol, StatusCode::NOT_FOUND).await?;
    assert_eq!(gone.len(), missing.len());
    // Each trace is fresh; every other byte is identical, including for a never-created id.
    let mut previous = None;
    let mut normalized = None;
    for text in [gone, missing] {
        let body: Value = serde_json::from_str(&text)?;
        let trace = required(&body, "traceId")?;
        assert_eq!(uuid::Uuid::parse_str(trace)?.get_version_num(), 4);
        assert_ne!(trace, thread);
        assert_ne!(trace, project);
        assert_ne!(trace, host.database.environment);
        let stable = text.replace(trace, "TRACE");
        if let Some(first) = normalized.as_ref() {
            assert_eq!(first, &stable);
        }
        normalized = Some(stable);
        assert_ne!(Some(trace), previous.as_deref());
        previous = Some(trace.to_owned());
        assert_eq!(
            body,
            json!({
                "_tag":"EnvironmentResourceNotFoundError",
                "code":"not_found", "reason":"thread_not_found", "traceId":trace
            })
        );
    }
    Ok(())
}
