//! HTTP bootstrap reads share the same authorization, revision and projections
//! as the websocket streams, with optional history windows.
use crate::{Shared, WIRE, now};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

type Auth = Option<Extension<crate::auth::Session>>;
fn allowed(session: Auth, headers: &HeaderMap, protocol: bool) -> Result<(), StatusCode> {
    let session = session.ok_or(StatusCode::UNAUTHORIZED)?;
    if !session.permits("orchestration:read") {
        return Err(StatusCode::FORBIDDEN);
    }
    if protocol
        && headers
            .get("x-t3-orchestration-protocol")
            .is_some_and(|v| v.as_bytes() != WIRE["protocol"].to_string().as_bytes())
    {
        return Err(StatusCode::UPGRADE_REQUIRED);
    }
    Ok(())
}

async fn read(
    host: Shared,
    session: Auth,
    headers: HeaderMap,
    protocol: bool,
    query: impl FnOnce(Shared) -> anyhow::Result<Value> + Send + 'static,
) -> Response {
    read_with_error(host, session, headers, protocol, query, |_| {
        StatusCode::NOT_FOUND.into_response()
    })
    .await
}

async fn read_with_error(
    host: Shared,
    session: Auth,
    headers: HeaderMap,
    protocol: bool,
    query: impl FnOnce(Shared) -> anyhow::Result<Value> + Send + 'static,
    on_error: fn(&anyhow::Error) -> Response,
) -> Response {
    if let Err(status) = allowed(session, &headers, protocol) {
        return status.into_response();
    }
    match tokio::task::spawn_blocking(move || query(host)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => on_error(&error),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub async fn projects(State(host): State<Shared>, session: Auth, headers: HeaderMap) -> Response {
    read(host, session, headers, false, |host| {
        let data = host.database.app_shell(false)?;
        Ok(json!({"projects":data["projects"],"updatedAt":now()}))
    })
    .await
}

pub async fn mutate(
    State(host): State<Shared>,
    session: Auth,
    Json(input): Json<Value>,
) -> Response {
    let Some(session) = session else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if session.authorize("projects.mutate").is_err()
        || input.get("scripts").is_some() && !session.permits("terminal:operate")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match tokio::task::spawn_blocking(move || host.database.project_command(&host.roots, &input))
        .await
    {
        Ok(Ok(project)) => Json(project).into_response(),
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

pub async fn shell(State(host): State<Shared>, session: Auth, headers: HeaderMap) -> Response {
    read(host, session, headers, true, |host| {
        host.database.app_shell(false)
    })
    .await
}

pub async fn thread(
    State(host): State<Shared>,
    session: Auth,
    headers: HeaderMap,
    Path(thread): Path<String>,
) -> Response {
    read(host, session, headers, true, move |host| {
        let mut detail = host.database.detail(&thread)?;
        detail.as_object_mut().unwrap().remove("kind");
        let last = detail["projection"]["turnItems"]
            .as_array()
            .and_then(|rows| rows.last())
            .map(|r| r["ordinal"].clone());
        detail["latestLocalTurnOrdinal"] = json!(last);
        detail["historyCursor"] = Value::Null;
        detail["hasMoreHistory"] = json!(false);
        Ok(detail)
    })
    .await
}

// Only an authoritative miss may turn a client's retained thread into a
// missing state. Other failures must keep the existing fallback behavior.
fn bounded_error(error: &anyhow::Error) -> Response {
    if !crate::db::Projection::is_missing(error) {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "_tag":"EnvironmentResourceNotFoundError",
            "code":"not_found","reason":"thread_not_found","traceId":crate::id()
        })),
    )
        .into_response()
}

pub async fn bounded(
    State(host): State<Shared>,
    session: Auth,
    headers: HeaderMap,
    Path(thread): Path<String>,
) -> Response {
    read_with_error(
        host,
        session,
        headers,
        true,
        move |host| {
            let mut snapshot = host.database.bounded(&thread)?;
            snapshot.as_object_mut().unwrap().remove("kind");
            Ok(snapshot)
        },
        bounded_error,
    )
    .await
}

pub async fn history(
    State(host): State<Shared>,
    session: Auth,
    headers: HeaderMap,
    Path(thread): Path<String>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    read(host, session, headers, true, move |host| {
        let cursor = query.get("cursor").map_or("", String::as_str);
        if query.contains_key("view")
            || query.contains_key("throughEntryId")
            || query.get("detach").is_some_and(|v| v == "1")
        {
            host.database.history_page(&thread, cursor)
        } else {
            host.database.earlier_conversation_page(&thread, cursor)
        }
    })
    .await
}

pub async fn transcript(
    State(host): State<Shared>,
    session: Auth,
    headers: HeaderMap,
    Path(thread): Path<String>,
) -> Response {
    read(host,session,headers,true,move|host|{
        let p=&host.database.detail(&thread)?["projection"];
        Ok(json!({"threadId":thread,"title":p["thread"]["title"],"updatedAt":p["updatedAt"],"items":p["visibleTurnItems"]}))
    }).await
}

pub async fn pull_diff(
    State(host): State<Shared>,
    session: Auth,
    Json(input): Json<Value>,
) -> Response {
    let Some(Extension(session)) = session else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !session.permits("orchestration:read") {
        return StatusCode::FORBIDDEN.into_response();
    }
    match tokio::task::spawn_blocking(move||host.pull_diff(&input)).await{
        Ok(Ok(value))=>Json(value).into_response(),
        Ok(Err(error))=>(StatusCode::SERVICE_UNAVAILABLE,Json(json!({"_tag":"PullRequestOperationError","operation":"diff","detail":error.to_string()}))).into_response(),
        Err(_)=>StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_projection_absence_may_mark_a_bounded_thread_missing() {
        for error in [
            anyhow::anyhow!("Unknown thread"),
            anyhow::Error::new(rusqlite::Error::QueryReturnedNoRows).context("Unknown thread"),
            anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::Interrupted)),
        ] {
            let response = bounded_error(&error);
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(
                axum::body::to_bytes(response.into_body(), 1024)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
