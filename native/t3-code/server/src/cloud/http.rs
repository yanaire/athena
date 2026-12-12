use super::*;
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/connect/link-proof", post(handle))
        .route("/api/connect/relay-config", post(handle))
        .route("/api/connect/link-state", get(handle))
        .route("/api/connect/reachability", post(handle))
        .route("/api/connect/unlink", post(handle))
        .route("/api/connect/preferences", post(handle))
        .route("/api/connect/live-activity-preference", post(handle))
        .route("/api/t3-connect/health", post(handle))
        .route("/api/t3-connect/mint-credential", post(handle))
        .layer(DefaultBodyLimit::max(96 * 1024))
}
fn access(action: &str) -> &'static str {
    match action {
        "link-proof" | "relay-config" => "relay:configure",
        "link-state" | "reachability" => "relay:read",
        _ => "relay:write",
    }
}
fn check_operation(name: &str) -> Result<()> {
    match name {
        "overview" | "link-state" | "runtime" | "unlink" | "disconnect" | "logout" => Ok(()),
        _ => crate::policy::require("connect"),
    }
}
async fn handle(
    State(host): State<Shared>,
    OriginalUri(uri): OriginalUri,
    session: Option<Extension<auth::Session>>,
    body: Bytes,
) -> Response {
    let operation = uri.path().rsplit('/').next().unwrap_or("");
    let public = uri.path().starts_with("/api/t3-connect/");
    let session = session.as_ref().map(|s| &s.0);
    if !public {
        let Some(session) = session else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if !session.permits(access(operation)) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    if let Err(err) = check_operation(operation) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "_tag":"EnvironmentHttpForbiddenError","message":err.to_string()
            })),
        )
            .into_response();
    }
    let input = if body.is_empty() {
        json!({})
    } else if let Ok(v) = serde_json::from_slice(&body) {
        v
    } else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let result = if public {
        let _trust = host.connect.trust.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(cfg) = config(&host) else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        if cfg.is_null() || cfg["revoked"] == true {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        proof::answer(&host, &cfg, &input, operation == "mint-credential")
    } else {
        operation_for(&host, operation, &input, session).await
    };
    match result {
        Ok(value) => Json(value).into_response(),
        Err(err) => {
            let message = err.to_string();
            let (status, kind, safe) = if message == "Relay proof replayed"
                || message == "Unlink the existing relay account first"
            {
                (
                    StatusCode::CONFLICT,
                    "EnvironmentHttpConflictError",
                    "The relay operation conflicts with this link.",
                )
            } else if public || message == "Relay authorization rejected" {
                (
                    StatusCode::UNAUTHORIZED,
                    "EnvironmentHttpUnauthorizedError",
                    "Invalid relay authorization.",
                )
            } else if operation == "relay-config" && input["endpointRuntime"].is_object() {
                return (StatusCode::SERVICE_UNAVAILABLE,Json(json!({"_tag":"EnvironmentCloudEndpointUnavailableError",
                    "message":"Unable to register or start the tunnel","endpointRuntimeStatus":{"status":"disabled"}}))).into_response();
            } else {
                (
                    StatusCode::BAD_REQUEST,
                    "EnvironmentHttpBadRequestError",
                    "Invalid Connect request.",
                )
            };
            (status, Json(json!({"_tag":kind,"message":safe}))).into_response()
        }
    }
}
pub(crate) async fn request(host: &Shared, method: &str, input: &Value) -> Result<Value> {
    let name = method
        .strip_prefix("desktop.connect.")
        .context("Unknown connection method")?;
    check_operation(name)?;
    operation_for(host, name, input, None).await
}
async fn operation_for(
    host: &Shared,
    name: &str,
    input: &Value,
    session: Option<&auth::Session>,
) -> Result<Value> {
    let local = session.is_none_or(|s| s.permits("relay:configure") && s.permits("relay:write"));
    if session.is_none() && name == "overview" {
        return enrollment::overview(host);
    }
    if name == "link-state" {
        return link_status(host, local);
    }
    if name == "reachability" {
        return runtime::reachability(host).await;
    }
    let _guard = host.connect.guard.lock().await;
    ensure!(
        session.is_none_or(|s| s.permits(access(name))),
        "Access expired"
    );
    match name {
        "link-proof" => proof::link(host, input),
        "relay-config" => apply(host, input).await,
        "unlink" => unlink(host).await,
        "preferences" => preferences(host, input, local).await,
        "live-activity-preference" => {
            let cfg = config(host)?;
            let enabled = input["liveActivitiesEnabled"]
                .as_bool()
                .context("Missing preference")?;
            let response = relay(
                host,
                &cfg,
                "live-activity-preference",
                json!({"cloudUserId":cfg["cloudUserId"],"liveActivitiesEnabled":enabled}),
            )
            .await?;
            ensure!(response["ok"] == true, "Relay preference declined");
            let mut prefs = host
                .database
                .record(STATE, OPTIONS)?
                .unwrap_or_else(|| json!({}));
            prefs["liveActivitiesEnabled"] = json!(enabled);
            host.database.put(STATE, OPTIONS, &prefs)?;
            Ok(json!({"ok":true}))
        }
        "enroll" | "cancel" | "poll" if session.is_none() => {
            enrollment::request(host, name, input).await
        }
        "runtime" if session.is_none() => Ok(host.connect.current()),
        _ if session.is_none() => login::request(host, name, input).await,
        _ => bail!("Unknown Connect request"),
    }
}
