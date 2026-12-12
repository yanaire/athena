use super::*;

fn unauthenticated() -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(json!({"code":"invalid_credential","message":"Invalid or expired T3 Code session."})),
    )
        .into_response();
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("DPoP algs=\"ES256\""),
    );
    response
}

fn client(
    headers: &HeaderMap,
    origin: &crate::server::Origin,
    label: Option<&str>,
    device: Option<&str>,
    os: Option<&str>,
) -> Value {
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|s| s.to_str().ok())
        .unwrap_or_default();
    let device = match device {
        Some(kind @ ("desktop" | "mobile" | "tablet" | "bot" | "unknown")) => kind,
        _ if agent.contains("iPad") => "tablet",
        _ if agent.contains("Mobile") => "mobile",
        _ if agent.contains("Mozilla") => "desktop",
        _ => "unknown",
    };
    let mut out = json!({"deviceType":device});
    // Origin comes from the bound listener (or a verified relay mapping),
    // never from a caller-provided field or forwarding header.
    if origin.0.starts_with("http://127.0.0.1:") {
        out["ipAddress"] = json!("127.0.0.1");
    }
    for (key, raw, max) in [
        ("label", label, 192),
        ("os", os, 128),
        ("userAgent", Some(agent), 512),
    ] {
        if let Some(text) = raw
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains(char::is_control))
        {
            out[key] = json!(text.chars().take(max).collect::<String>());
        }
    }
    for browser in ["Firefox", "Chrome", "Safari"] {
        if agent.contains(browser) {
            out["browser"] = json!(browser);
            break;
        }
    }
    out
}

pub(crate) async fn status(
    State(host): State<Shared>,
    session: Option<Extension<Session>>,
) -> Json<Value> {
    let mut response = session
        .map(|s| s.response())
        .unwrap_or_else(|| json!({"authenticated":false}));
    response["auth"] = host.auth.descriptor();
    Json(response)
}

#[derive(Deserialize)]
pub(crate) struct Pair {
    credential: String,
}

pub(crate) async fn browser(
    State(host): State<Shared>,
    Extension(origin): Extension<crate::server::Origin>,
    headers: HeaderMap,
    Json(req): Json<Pair>,
) -> Response {
    let Ok((token, session)) = host.auth.issue(
        &host,
        &req.credential,
        BROWSER,
        None,
        None,
        client(&headers, &origin, None, None, None),
    ) else {
        return unauthenticated();
    };
    let cookie = format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000",
        host.auth.cookie
    );
    (
        [(header::SET_COOKIE, HeaderValue::from_str(&cookie).unwrap())],
        Json(session.response()),
    )
        .into_response()
}

pub(crate) async fn ticket(
    State(host): State<Shared>,
    OriginalUri(uri): OriginalUri,
    session: Option<Extension<Session>>,
) -> Response {
    let Some(Extension(session)) = session else {
        return unauthenticated();
    };
    let purpose = if uri.path().ends_with("/media") {
        "media"
    } else {
        "rpc"
    };
    let now = OffsetDateTime::now_utc();
    let expires = now + Duration::seconds(30);
    let token = secret();
    let Ok(mut c) = host.auth.credentials.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    c.tickets
        .retain(|_, t| t.expires > now && t.session.active());
    if c.tickets.len() >= 256 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    if !session.active() {
        return unauthenticated();
    }
    c.tickets.insert(
        digest(&token),
        Ticket {
            session,
            expires,
            purpose: purpose.into(),
        },
    );
    Json(json!({"ticket":token,"expiresAt":timestamp(expires)})).into_response()
}

#[derive(Deserialize)]
pub(crate) struct TokenExchange {
    grant_type: String,
    subject_token_type: String,
    subject_token: String,
    requested_token_type: String,
    scope: Option<String>,
    client_label: Option<String>,
    client_device_type: Option<String>,
    client_os: Option<String>,
}
const ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";
const GRANT: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";

pub(crate) async fn exchange(
    State(host): State<Shared>,
    headers: HeaderMap,
    Extension(origin): Extension<crate::server::Origin>,
    Form(input): Form<TokenExchange>,
) -> Response {
    if input.grant_type != "urn:ietf:params:oauth:grant-type:token-exchange"
        || input.requested_token_type != ACCESS
        || !matches!(input.subject_token_type.as_str(), GRANT | ACCESS)
        || input.scope.as_deref().is_some_and(|s| s.trim().is_empty())
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let proof = match headers.get("dpop") {
        Some(v) => match v
            .to_str()
            .ok()
            .and_then(|v| proof::check(v, "POST", &format!("{}/oauth/token", origin.0), None))
        {
            Some(value) => Some(value),
            None => return unauthenticated(),
        },
        None => None,
    };
    let issue = if input.subject_token_type == ACCESS {
        let Some(proof) = &proof else {
            return unauthenticated();
        };
        if input.scope.is_some() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        host.auth.renew(&host, &input.subject_token, proof)
    } else {
        let metadata = client(
            &headers,
            &origin,
            input.client_label.as_deref(),
            input.client_device_type.as_deref(),
            input.client_os.as_deref(),
        );
        host.auth.issue(
            &host,
            &input.subject_token,
            if proof.is_some() { DPOP } else { BEARER },
            input.scope.as_deref(),
            proof.as_ref(),
            metadata,
        )
    };
    let (token,session)=match issue{
        Ok(v)=>v,
        Err(e) if e.to_string()==connect::PENDING=>return (StatusCode::FORBIDDEN,
            Json(json!({"_tag":"EnvironmentConnectApprovalPendingError","code":connect::PENDING,"traceId":id()}))).into_response(),
        Err(_)=>return unauthenticated(),
    };
    Json(json!({"access_token":token,"issued_token_type":ACCESS,"token_type":if session.method==DPOP{"DPoP"}else{"Bearer"},
        "expires_in":3600,"scope":session.permissions.join(" ")})).into_response()
}

pub(crate) async fn access_action(
    State(host): State<Shared>,
    OriginalUri(uri): OriginalUri,
    session: Option<Extension<Session>>,
    body: Option<Json<Value>>,
) -> Response {
    let Some(Extension(session)) = session else {
        return unauthenticated();
    };
    if !session.permits("access:write") {
        return (StatusCode::FORBIDDEN,Json(json!({"code":"scope_required","requiredScope":"access:write","requiredPermission":"access:write"}))).into_response();
    }
    let operation = uri.path().strip_prefix("/api/auth/").unwrap_or_default();
    if let Err(error) = access::check_action(operation) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code":"policy_denied", "message":error.to_string()
            })),
        )
            .into_response();
    }
    let input = body.map(|v| v.0).unwrap_or(Value::Null);
    if operation != "clients/revoke-others" && !input.is_object() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match host.auth.action(&host, Some(&session), operation, &input) {
        Ok(value) => Json(value).into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.starts_with("Cannot") || msg.starts_with("Access") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            };
            (
                status,
                Json(json!({"code":"invalid_request","message":msg})),
            )
                .into_response()
        }
    }
}

pub(crate) async fn logout(
    State(host): State<Shared>,
    session: Option<Extension<Session>>,
) -> Response {
    if let Some(Extension(current)) = session {
        if current.method != BROWSER {
            return StatusCode::FORBIDDEN.into_response();
        }
        if host
            .auth
            .change(&host.database, None, |book| {
                book.sessions.retain(|_, s| s.id != current.id);
                Ok(())
            })
            .is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    let cookie = format!(
        "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        host.auth.cookie
    );
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}
