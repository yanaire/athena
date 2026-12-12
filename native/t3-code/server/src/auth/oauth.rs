//! OAuth for external MCP clients and T3 peer links. Signed public client
//! metadata, one-time PKCE codes, and an audience distinct from RPC sessions.
use super::*;
use crate::server::Origin;
use axum::{
    Router,
    extract::Query,
    response::{Html, Redirect},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use url::Url;
const SCOPES: [&str; 2] = ["orchestration:read", "orchestration:operate"];
const LEVELS: [&str; 5] = [
    "read-only",
    "approval-required",
    "auto-accept-edits",
    "auto",
    "full-access",
];
const CLIENT: &str = "mcp-client";
const PEER: &str = "mcp-peer-link";

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(metadata))
        .route("/.well-known/oauth-protected-resource/mcp", get(metadata))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/oauth/mcp/register", post(register))
        .route("/oauth/mcp/authorize", get(authorize))
        .route("/oauth/mcp/approval", post(approval))
        .route("/oauth/mcp/decision", post(decision))
        .route("/oauth/mcp/confirm", post(confirm))
        .route("/oauth/mcp/token", post(exchange))
        .route("/oauth/mcp/revoke", post(revoke))
}

async fn metadata(
    OriginalUri(uri): OriginalUri,
    Extension(Origin(base)): Extension<Origin>,
) -> Json<Value> {
    Json(if uri.path().ends_with("authorization-server") {
        json!({"issuer":base,"authorization_endpoint":format!("{base}/oauth/mcp/authorize"),"token_endpoint":format!("{base}/oauth/mcp/token"),
            "registration_endpoint":format!("{base}/oauth/mcp/register"),"revocation_endpoint":format!("{base}/oauth/mcp/revoke"),
            "response_types_supported":["code"],"grant_types_supported":["authorization_code"],"code_challenge_methods_supported":["S256"],
            "token_endpoint_auth_methods_supported":["none"],"scopes_supported":SCOPES,"authorization_response_iss_parameter_supported":true})
    } else {
        json!({"resource":format!("{base}/mcp"),"authorization_servers":[base],"scopes_supported":SCOPES,
            "bearer_methods_supported":["header"],"resource_name":"T3 Code"})
    })
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Code {
    challenge: String,
    client_id: String,
    redirect: String,
    origin: String,
    name: String,
    access: String,
    peer: bool,
    pub(super) expires: OffsetDateTime,
}

fn error(code: &str, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":code,"error_description":message})),
    )
        .into_response()
}
fn invalid() -> Response {
    (StatusCode::BAD_REQUEST,Json(json!({"_tag":"AuthMcpApprovalError","message":"Check the authorization request, access level and pairing code."}))).into_response()
}

fn redirect(raw: &str) -> Option<Url> {
    if raw.len() > 512 || raw.contains('#') || raw.contains(char::is_control) {
        return None;
    }
    let u = Url::parse(raw).ok()?;
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    (u.scheme() == "https"
        || u.scheme() == "http"
            && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    .then_some(u)
}

fn matches_redirect(registered: &str, given: &Url) -> bool {
    let Some(url) = redirect(registered) else {
        return false;
    };
    url == *given
        || url.scheme() == "http"
            && given.scheme() == "http"
            && url.host() == given.host()
            && url.path() == given.path()
            && url.query() == given.query()
}

fn resource(base: &str, data: &Value) -> bool {
    data.get("resource").is_none_or(|value| {
        value.as_str().is_some_and(|raw| {
            Url::parse(raw).is_ok_and(|u| {
                u.origin().ascii_serialization() == base
                    && u.path().trim_end_matches('/') == "/mcp"
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.fragment().is_none()
            })
        })
    })
}

fn mac(host: &Host, tag: &str, payload: &str) -> Result<Hmac<Sha256>> {
    let key = host.database.edit_records(|db| {
        let name = "mcp-oauth-signing-key";
        if let Some(key) = crate::vault::get(host, db, name)? {
            return Ok(key);
        }
        let key = secret();
        crate::vault::set(host, db, name, &key)?;
        Ok(key)
    })?;
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes())?;
    mac.update(tag.as_bytes());
    mac.update(&[0]);
    mac.update(payload.as_bytes());
    Ok(mac)
}

async fn register(State(host): State<Shared>, Json(data): Json<Value>) -> Response {
    let Some(uris) = data["redirect_uris"].as_array().filter(|list| {
        (1..=10).contains(&list.len())
            && list.iter().all(|v| v.as_str().and_then(redirect).is_some())
    }) else {
        return error(
            "invalid_redirect_uri",
            "Register up to ten HTTPS or loopback redirect URIs.",
        );
    };
    if data
        .get("token_endpoint_auth_method")
        .is_some_and(|v| v != "none")
    {
        return error(
            "invalid_client_metadata",
            "Only public clients are supported.",
        );
    }
    let name = data["client_name"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("MCP client")
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect::<String>();
    let record = json!({"name":name,"uris":uris,"peer":data["software_id"]=="t3code-peer-link"});
    let encoded = B64.encode(record.to_string());
    let Ok(mac) = mac(&host, "client", &encoded) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let id = format!("{encoded}.{}", B64.encode(mac.finalize().into_bytes()));
    if id.len() > 10240 {
        return error("invalid_client_metadata", "Registration is too large.");
    }
    (StatusCode::CREATED,Json(json!({"client_id":id,"client_name":name,"redirect_uris":uris,"grant_types":["authorization_code"],
        "response_types":["code"],"token_endpoint_auth_method":"none"}))).into_response()
}

fn validate(host: &Host, base: &str, input: &Value) -> Result<Code> {
    let id = required(input, "client_id")?;
    ensure!(
        id.len() <= 10240
            && input["response_type"] == "code"
            && input["code_challenge_method"] == "S256"
            && resource(base, input),
        "Invalid authorization"
    );
    let (data, sig) = id.split_once('.').context("Invalid client")?;
    mac(host, "client", data)?
        .verify_slice(&B64.decode(sig)?)
        .map_err(|_| anyhow::anyhow!("Invalid client"))?;
    let client: Value = serde_json::from_slice(&B64.decode(data)?)?;
    let raw = required(input, "redirect_uri")?;
    let url = redirect(raw).context("Invalid redirect")?;
    ensure!(
        client["uris"]
            .as_array()
            .context("No redirects")?
            .iter()
            .filter_map(Value::as_str)
            .any(|s| matches_redirect(s, &url)),
        "Incorrect redirect"
    );
    let challenge = required(input, "code_challenge")?;
    ensure!(
        challenge.len() == 43
            && challenge
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Invalid challenge"
    );
    ensure!(
        input
            .get("state")
            .is_none_or(|v| v.as_str().is_some_and(|s| s.len() <= 4096)),
        "Invalid state"
    );
    Ok(Code {
        client_id: id.into(),
        name: required(&client, "name")?.into(),
        redirect: raw.into(),
        origin: base.into(),
        challenge: challenge.into(),
        access: String::new(),
        peer: client["peer"] == true,
        expires: OffsetDateTime::now_utc() + Duration::minutes(1),
    })
}

fn csrf(host: &Host, session: &Session, base: &str, input: &Value) -> Result<String> {
    ensure!(session.permits("access:write"), "Access denied");
    let content = json!([session.id, base, input]).to_string();
    Ok(B64.encode(mac(host, "approval", &content)?.finalize().into_bytes()))
}
fn can_grant(session: &Session, access: &str) -> bool {
    crate::policy::client("remote")
        && session.permits("access:write")
        && access::access_levels(access)
            .is_ok_and(|(_, scopes)| scopes.iter().all(|s| session.permits(s)))
}

fn details(host: &Host, base: &str, session: Option<&Session>, data: &Value) -> Result<Value> {
    let code = validate(host, base, data)?;
    let mut details = json!({"clientName":code.name,"redirectHost":Url::parse(&code.redirect)?.host_str(),
        "environmentHost":Url::parse(base)?.host_str()});
    if let Some(session) = session
        && session.permits("access:write")
    {
        details["csrfToken"] = json!(csrf(host, session, base, data)?);
        details["oneClickAccess"] = json!(
            LEVELS
                .into_iter()
                .filter(|a| can_grant(session, a))
                .collect::<Vec<_>>()
        );
    }
    Ok(details)
}
fn approve(host: &Host, base: &str, session: Option<&Session>, input: &Value) -> Result<String> {
    let data = &input["authorization"];
    let decision = &input["decision"];
    let mut code = validate(host, base, data)?;
    let mut result = Url::parse(&code.redirect)?;
    let mut query = result.query_pairs_mut();
    query.append_pair("iss", base);
    if let Some(state) = data["state"].as_str() {
        query.append_pair("state", state);
    }
    let op = required(decision, "_tag")?;
    if op == "deny" {
        query.append_pair("error", "access_denied");
    } else {
        crate::policy::check_client("remote")?;
        let level = required(decision, "access")?;
        let (_, permissions) = access::access_levels(level)?;
        code.access = level.to_owned();
        let encoded = secret();
        let csrf_cached = if op == "browser-session" {
            csrf(host, session.context("Sign-in required")?, base, data)?
        } else {
            String::new()
        };
        host.auth.change(&host.database, None, |book| {
            match op {
                "browser-session" => {
                    use subtle::ConstantTimeEq;
                    let s = session.context("Sign-in required")?;
                    let actual = required(decision, "csrfToken")?;
                    ensure!(
                        can_grant(s, level)
                            && bool::from(csrf_cached.as_bytes().ct_eq(actual.as_bytes())),
                        "Not approved"
                    );
                }
                "pairing-code" => {
                    let key = access::grant_key(required(decision, "code")?);
                    let grant = book.grants.remove(&key).context("Unknown code")?;
                    let expected = if code.peer {
                        format!("mcp-approval:peer-link:{level}")
                    } else {
                        format!("mcp-approval:{level}")
                    };
                    ensure!(
                        grant.proof.is_none()
                            && !grant.waiting
                            && (grant.subject == PAIR || grant.subject == expected)
                            && permissions.iter().all(|s| grant.permissions.contains(s)),
                        "Insufficient access"
                    );
                }
                _ => bail!("Unknown decision"),
            }
            ensure!(book.codes.len() < 128, "Too many pending requests");
            book.codes.insert(digest(&encoded), code);
            Ok(())
        })?;
        query.append_pair("code", &encoded);
    }
    drop(query);
    Ok(result.into())
}

async fn approval(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    session: Option<Extension<Session>>,
    Json(data): Json<Value>,
) -> Response {
    match details(&host, &base, session.as_deref(), &data) {
        Ok(v) => Json(v).into_response(),
        Err(_) => invalid(),
    }
}
async fn decision(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    session: Option<Extension<Session>>,
    Json(data): Json<Value>,
) -> Response {
    match approve(&host, &base, session.as_deref(), &data) {
        Ok(url) => Json(json!({"redirectTo":url})).into_response(),
        Err(_) => invalid(),
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
async fn authorize(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    session: Option<Extension<Session>>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    let data = json!(params);
    let Ok(info) = details(&host, &base, session.as_deref(), &data) else {
        return invalid();
    };
    let field = |key: &str| escape(info[key].as_str().unwrap_or_default());
    let name = field("clientName");
    let redirect = field("redirectHost");
    let csrf = field("csrfToken");
    let payload = B64.encode(data.to_string());
    let mut form = String::new();
    let allowed = info["oneClickAccess"].as_array();
    for (level, label) in LEVELS.iter().zip([
        "읽기 전용",
        "승인 필요",
        "편집 자동 승인",
        "자동",
        "전체 접근",
    ]) {
        let enabled = allowed.is_some_and(|list| list.iter().any(|v| v == level));
        let suffix = if enabled { "" } else { " · 코드 필요" };
        form.push_str(&format!(
            r#"<option value="{level}">{label}{suffix}</option>"#
        ));
    }
    let text = if csrf.is_empty() {
        "T3 Code 설정의 연결 탭에서 일회용 코드를 발급하세요."
    } else {
        "현재 세션에 없는 권한을 요청하려면 연결 탭에서 일회용 코드를 발급하세요."
    };
    let body = format!(
        r#"<!doctype html><html lang="ko"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>T3 Code · 연결 승인</title><style>
:root{{font:15px system-ui;color:#242c3d;background:#f3f5f9}}main{{box-sizing:border-box;margin:9vh auto;padding:26px;
max-width:440px;border-radius:16px;border:1px solid #d9dfeb;background:white;overflow-wrap:anywhere}}h1{{font-size:22px}}
p{{line-height:1.6;color:#57647b}}label{{display:block;margin:18px 0 6px}}select,input,button{{box-sizing:border-box;
border:1px solid #ccd4e2;padding:12px;width:100%;background:#fff;border-radius:8px;font:inherit}}
button{{cursor:pointer;margin-top:8px}}button[value=allow]{{background:#3655c6;color:#fff;border:0}}
</style><main><b>T3 Code</b><h1>MCP 연결 요청</h1>
<p>앱이 등록한 이름은 <b>{name}</b>입니다. 승인 결과를 <b>{redirect}</b>로 보냅니다. 직접 요청한 연결인지 확인하세요.</p>
<form method="post" action="/oauth/mcp/confirm"><input type="hidden" name="request" value="{payload}"><input type="hidden" name="csrf" value="{csrf}">
<label for="level">최대 권한</label><select name="access" id="level">{form}</select>
<label for="pair">연결 코드</label><input id="pair" type="password" name="code" autocomplete="off" maxlength="48">
<p>{text}</p><button value="allow" name="decision">승인</button><button value="deny" name="decision">거절</button></form></main></html>"#
    );
    ([(header::CONTENT_SECURITY_POLICY,"default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'")],Html(body)).into_response()
}

#[derive(Deserialize)]
struct Consent {
    request: String,
    csrf: String,
    access: String,
    code: String,
    decision: String,
}
async fn confirm(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    session: Option<Extension<Session>>,
    Form(form): Form<Consent>,
) -> Response {
    let Some(data) = B64
        .decode(&form.request)
        .ok()
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
    else {
        return invalid();
    };
    let choice = if form.decision == "deny" {
        json!({"_tag":"deny"})
    } else if !form.code.trim().is_empty() {
        json!({"_tag":"pairing-code","code":form.code,"access":form.access})
    } else if form.decision == "allow" {
        json!({"_tag":"browser-session","csrfToken":form.csrf,"access":form.access})
    } else {
        return invalid();
    };
    match approve(
        &host,
        &base,
        session.as_deref(),
        &json!({"authorization":data,"decision":choice}),
    ) {
        Ok(url) => Redirect::to(&url).into_response(),
        Err(_) => invalid(),
    }
}

async fn exchange(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    Form(form): Form<BTreeMap<String, String>>,
) -> Response {
    let data = json!(form);
    if data["grant_type"] != "authorization_code" {
        return error("unsupported_grant_type", "Expected authorization_code");
    }
    if let Err(e) = crate::policy::check_client("remote") {
        return error("access_denied", &e.to_string());
    }
    let result = host.auth.change(&host.database, None, |book| {
        let raw = required(&data, "code")?;
        let code = book.codes.remove(&digest(raw)).context("Code expired")?;
        ensure!(
            code.origin == base
                && code.client_id == data["client_id"]
                && code.redirect == data["redirect_uri"]
                && resource(&base, &data),
            "Invalid grant"
        );
        let verifier = required(&data, "code_verifier")?;
        ensure!(
            (43..=128).contains(&verifier.len())
                && verifier
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-~".contains(&b))
                && proof::hash(verifier) == code.challenge,
            "Invalid PKCE"
        );
        let now = OffsetDateTime::now_utc();
        let (_, permissions) = access::access_levels(&code.access)?;
        book.insert(Session {
            id: id(),
            subject: if code.peer { PEER } else { CLIENT }.into(),
            method: BEARER.into(),
            permissions,
            issued: now,
            expires: now + Duration::days(30),
            proof: None,
            renewal: None,
            last: None,
            client: json!({"label":code.name,"deviceType":"bot"}),
            access: Some(code.access),
            revoked: CancellationToken::new(),
        })
    });
    match result{
        Ok((token,session))=>Json(json!({"access_token":token,"token_type":"Bearer","expires_in":2592000,"scope":session.permissions.join(" ")})).into_response(),
        Err(_)=>error("invalid_grant","Code is invalid or expired."),
    }
}

async fn revoke(
    State(host): State<Shared>,
    Form(form): Form<BTreeMap<String, String>>,
) -> StatusCode {
    if let Some(token) = form.get("token") {
        let key = digest(token);
        if host
            .auth
            .change(&host.database, None, |book| {
                if book.sessions.get(&key).is_some_and(|s| s.access.is_some()) {
                    book.sessions.remove(&key);
                }
                Ok(())
            })
            .is_err()
        {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }
    StatusCode::OK
}

impl Session {
    pub(crate) fn peer(&self) -> bool {
        self.subject == PEER && self.access.is_some()
    }
    pub(crate) fn link_origin(&self, override_label: &Value) -> Option<Value> {
        self.peer().then(||json!({"sessionId":self.id,"access":self.level(),"label":override_label.as_str()
            .filter(|s|!s.trim().is_empty()).or_else(||self.client["label"].as_str()).unwrap_or("T3 Code")}))
    }
    pub(crate) fn level(&self) -> &str {
        self.access.as_deref().unwrap_or("read-only")
    }
}

impl Auth {
    pub(crate) fn mcp(&self, host: &Host, headers: &HeaderMap) -> Option<Session> {
        let raw = headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")?;
        let key = digest(raw);
        let current = self
            .credentials
            .lock()
            .ok()?
            .book
            .sessions
            .get(&key)?
            .clone();
        if !current.active() || current.access.is_none() {
            return None;
        }
        let now = OffsetDateTime::now_utc();
        if current.peer() && current.expires < now + Duration::days(29)
            || current.last.is_none_or(|t| now - t > Duration::minutes(15))
        {
            return self
                .change(&host.database, None, |book| {
                    let selected = book.sessions.get_mut(&key).context("Expired client")?;
                    if selected.peer() && selected.expires < now + Duration::days(29) {
                        selected.expires = now + Duration::days(30);
                    }
                    selected.last = Some(now);
                    Ok(selected.clone())
                })
                .ok();
        }
        Some(current)
    }
}
