//! Only finished synthetic text and a read-only session. No sockets or workers.
use super::*;
use crate::{db::Projection, id, now, required};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

async fn read(routes: &Router, path: String) -> Result<Value> {
    let req = Request::get(path)
        .header("x-t3-orchestration-protocol", WIRE["protocol"].to_string())
        .body(Body::empty())?;
    let response = routes.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 1024 * 1024).await?,
    )?)
}

#[tokio::test]
async fn ordinary_history_stops_at_the_nearest_human_turn_without_hiding_older_rows() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let host = open_control(
        Options::new(project, root.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?;
    let thread = required(&host.database.initial, "bootstrapThreadId")?;
    host.database.transaction(|db, _| {
        let mut p = Projection::load(db, thread)?;
        let at = now();
        // Five windows in chronological order: 20, 100, 100 (no human), 100, 100.
        for i in 0..420 {
            let prompt = i % 2 == 0;
            let human = prompt && !(120..220).contains(&i);
            let author = if human { "user" } else { "agent" };
            let source = if human { "mobile" } else { "provider" };
            let message = format!("message-{i}");
            let mut item = json!({"id":format!("row-{i}"),"ordinal":i+1,
                "threadId":thread,"runId":null,"nodeId":null,"providerThreadId":null,
                "providerTurnId":null,"nativeItemRef":null,"parentItemId":null,
                "status":"completed","title":null,"startedAt":at,"completedAt":at,
                "updatedAt":at,"messageId":message,"text":message});
            if prompt {
                item["type"] = json!("user_message");
                item["inputIntent"] = json!("turn_start");
                item["createdBy"] = json!(author);
                item["creationSource"] = json!(source);
                item["attachments"] = json!([]);
                item["freshContext"] = json!(false);
            } else {
                item["type"] = json!("assistant_message");
                item["streaming"] = json!(false);
            }
            p.add("turnItems", item);
            p.add(
                "messages",
                json!({"id":message,"threadId":thread,"runId":null,
                "nodeId":null,"role":if prompt {"user"}else{"assistant"},
                "createdBy":author,"creationSource":source,
                "text":message,"attachments":[],"streaming":false,"createdAt":at,"updatedAt":at}),
            );
        }
        p.save(db)
    })?;
    let issued = OffsetDateTime::now_utc();
    let session: auth::Session = serde_json::from_value(json!({
        "id":id(),"method":"browser-session-cookie","subject":"fixture",
        "permissions":["orchestration:read"],"issued":issued,
        "expires":issued+Duration::hours(1),"client":{}
    }))?;
    let routes = routes()
        .layer(Extension(session.clone()))
        .with_state(host.clone());
    let endpoint = format!("/api/orchestration/threads/{thread}");
    let changes = host.database.changes.subscribe();
    let options = "compactTurnItems=1&pruneOffWindowMessages=1&deferWork=1&deferTurns=1";
    let snapshot = read(&routes, format!("{endpoint}/bounded?{options}")).await?;
    let subscribe = || {
        rpc::first_test_chunk(
            host.clone(),
            &session,
            "orchestration.subscribeThread",
            json!({"threadId":thread,"acceptBoundedSnapshot":true,"acceptPrunedOffWindowMessages":true}),
        )
    };
    let first = subscribe().await?;
    assert_eq!(snapshot["historyCursor"], first["historyCursor"]);
    assert_eq!(snapshot["snapshotSequence"], first["snapshotSequence"]);
    assert_eq!(snapshot["latestLocalTurnOrdinal"], 420);
    let mut timeline = snapshot["projection"]["visibleTurnItems"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(timeline.len(), 100);
    let mut cursor = snapshot["historyCursor"].clone();
    let mut hints = Vec::new();
    for size in [100, 100, 100, 20] {
        let key = cursor.as_str().context("expected another page")?;
        let options = "deferWork=1&deferTurns=1&compactItemBodies=1&dedupeBodies=1&compactIds=1";
        let url = format!("{endpoint}/history?cursor={key}");
        let mut page = read(&routes, format!("{url}&{options}")).await?;
        let mut shared = host.database.history_page(thread, key)?;
        if hints.is_empty() {
            for query in ["view=work", "throughEntryId=message-42", "detach=1"] {
                assert_eq!(read(&routes, format!("{url}&{query}")).await?, shared);
            }
            assert_eq!(read(&routes, url).await?, page);
        }
        let old = shared
            .as_object_mut()
            .unwrap()
            .remove("hasEarlierUserMessage");
        assert_eq!(old, (size == 100).then_some(json!(true)));
        hints.push(
            page.as_object_mut()
                .unwrap()
                .remove("hasEarlierUserMessage"),
        );
        assert_eq!(page, shared);
        assert_eq!(page["snapshotSequence"], snapshot["snapshotSequence"]);
        assert_eq!(page["messages"].as_array().unwrap().len(), size);
        assert_eq!(page["items"].as_array().unwrap().len(), size);
        timeline.splice(0..0, page["items"].as_array().unwrap().iter().cloned());
        cursor = page["nextCursor"].clone();
        assert_eq!(page["hasMoreHistory"], cursor.is_string());
    }
    assert_eq!(timeline.len(), 420);
    for (i, row) in timeline.iter().enumerate() {
        assert_eq!(row["sourceItemId"], format!("row-{i}"));
    }
    assert!(cursor.is_null());
    assert_eq!(subscribe().await?, first);
    assert!(!changes.has_changed()?);
    // Only page two needs the original client's automatic continuation.
    assert_eq!(hints, [None, Some(json!(true)), None, None]);
    Ok(())
}
