//! An in-process linked environment. Only synthetic metadata crosses a
//! numeric loopback connection. No provider, account or external URL is used.
use super::*;
use axum::http::HeaderMap;
use std::sync::atomic::{AtomicBool, Ordering};

type ObservedCall = (String, String, Value);

#[derive(Clone, Default)]
struct Fixture {
    permitted: Arc<AtomicBool>,
    calls: Arc<std::sync::Mutex<Vec<ObservedCall>>>,
}

async fn descriptor() -> Json<Value> {
    Json(json!({
        "environmentId": "fixture", "label": "Local fixture", "serverVersion": "1.0.0",
        "capabilities": {"mcpModeLimitHeader":true, "linkFence":true}
    }))
}

async fn respond(
    State(fixture): State<Fixture>,
    headers: HeaderMap,
    Json(request): Json<Value>,
) -> Response {
    let result = match request["method"].as_str() {
        Some("initialize") => json!({}),
        Some("notifications/initialized") => return StatusCode::ACCEPTED.into_response(),
        Some("tools/call") => {
            let name = request["params"]["name"].as_str().unwrap_or_default();
            let limit = headers
                .get("t3-mode-limit")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            fixture.calls.lock().unwrap().push((
                name.to_owned(),
                limit.to_owned(),
                request["params"]["arguments"].clone(),
            ));
            let data = match name {
                "orchestrator_capabilities" => {
                    let driver = if fixture.permitted.load(Ordering::Relaxed) {
                        "codex"
                    } else {
                        "pi"
                    };
                    json!({"inheritedProviderInstanceId":"lab","providers":[{"providerInstanceId":"lab","driverKind":driver}]})
                }
                "t3_thread_read" => {
                    json!({"thread":{"threadId":"item","providerInstanceId":"lab","runtimeMode":"approval-required"}})
                }
                "t3_thread_launch" | "t3_thread_send" => json!({"threadId":"item","runId":"test"}),
                _ => return StatusCode::BAD_REQUEST.into_response(),
            };
            json!({"structuredContent":data})
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    (
        [("mcp-session-id", "mock")],
        Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result})),
    )
        .into_response()
}

pub(super) async fn exercise(opts: Options) -> Result<()> {
    let host = open_control(opts, String::new(), "", 0, CancellationToken::new())?;
    let ui = Workspace(host.clone());
    ui.call(
        "server.updateSettings",
        json!({"patch":{"linkedEnvironmentsEnabled":true}}),
    )
    .await?;
    let listener = network::loopback(0).await?;
    let base = format!("http://{}", listener.local_addr()?);
    let fixture = Fixture::default();
    let app = Router::new()
        .route("/.well-known/t3/environment", get(descriptor))
        .route(
            "/mcp",
            post(respond).delete(|| async { StatusCode::NO_CONTENT }),
        )
        .with_state(fixture.clone());
    let stop = host.shutdown.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
    });
    let expires = crate::timestamp(time::OffsetDateTime::now_utc() + time::Duration::minutes(5));
    host.database.edit_records(|db| {
        let token_key = format!("peer:{}", crate::digest("fixture"));
        crate::vault::set(&host, db, &token_key, "dummy-local-token")?;
        crate::db::records::put(
            db,
            "peer-links",
            "fixture",
            &json!({"environmentId":"fixture",
            "linkedAt":crate::now(),"expiresAt":expires,"access":"full-access","urls":[base]}),
        )
    })?;
    for allowed in [false, true] {
        fixture.permitted.store(allowed, Ordering::Relaxed);
        for method in ["desktop.peer.launch", "desktop.peer.send"] {
            let result = ui
                .call(
                    method,
                    json!({"environmentId":"fixture","projectId":"temp","threadId":"item",
                "title":"demo","message":"sample","clientRequestId":"ticket"}),
                )
                .await;
            if allowed {
                assert_eq!(result?["threadId"], "item");
            } else {
                denied(result);
            }
        }
    }
    host.shutdown.cancel();
    server.await??;
    let calls = fixture.calls.lock().unwrap();
    let names = calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "orchestrator_capabilities",
            "t3_thread_read",
            "orchestrator_capabilities",
            "orchestrator_capabilities",
            "t3_thread_launch",
            "t3_thread_read",
            "orchestrator_capabilities",
            "t3_thread_send"
        ]
    );
    for (name, limit, args) in calls.iter() {
        assert_eq!(limit, "approval-required/default");
        if name == "t3_thread_launch" || name == "t3_thread_send" {
            assert_eq!(args["message"], "sample");
        } else {
            assert!(args.get("message").is_none() && args.get("title").is_none());
        }
    }
    Ok(())
}
