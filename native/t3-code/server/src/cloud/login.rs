//! Connect authorization is local-only. Access tokens, device codes and
//! PKCE verifiers stay inside the owning profile process.
use super::*;
use crate::{id, vault};
use axum::{
    Router,
    extract::Query,
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse},
    routing::get,
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD as B64},
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tokio::{
    net::TcpListener,
    sync::{Mutex, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "connect:cli:oauth";
const DESIRED: &str = "desired";
const SCOPE: &str = "openid profile email offline_access";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const AUTH_REQUIRED: &str = "Sign in to T3 Connect again";
const DENIED: &str = "T3 Connect authorization was denied";
const TIMED_OUT: &str = "T3 Connect authorization has expired";
fn ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(PartialEq, Clone)]
struct Metadata {
    issuer: String,
    app: String,
    client: String,
    relay: String,
}
fn setting(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}
fn origin(text: &str) -> Result<String> {
    let value = url::Url::parse(text).map_err(|_| anyhow::anyhow!("Invalid Connect origin"))?;
    let secure = value.scheme() == "https";
    let local = cfg!(debug_assertions)
        && value.scheme() == "http"
        && value.host_str() == Some("127.0.0.1")
        && setting("T3_TEST_RELAY").is_some();
    ensure!(
        (secure || local)
            && value.host().is_some()
            && value.username().is_empty()
            && value.password().is_none()
            && value.path() == "/"
            && value.fragment().is_none()
            && value.query().is_none(),
        "Set a secure Connect origin without a path"
    );
    Ok(value.origin().ascii_serialization())
}
fn issuer(key: &str) -> Result<String> {
    let raw = key
        .strip_prefix("pk_test_")
        .or_else(|| key.strip_prefix("pk_live_"))
        .context("Invalid Clerk publishable key")?;
    let decoded = STANDARD
        .decode(raw)
        .or_else(|_| STANDARD_NO_PAD.decode(raw))
        .context("Invalid Clerk publishable key")?;
    let domain = std::str::from_utf8(&decoded)?.trim_end_matches('$');
    ensure!(
        !domain.is_empty()
            && domain.len() < 254
            && domain
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        "Invalid Clerk domain"
    );
    origin(&format!("https://{domain}"))
}
impl Metadata {
    fn read() -> Result<Self> {
        let client = setting("T3CODE_CLERK_CLI_OAUTH_CLIENT_ID")
            .context("Set T3CODE_CLERK_CLI_OAUTH_CLIENT_ID")?;
        ensure!(
            client.len() <= 512 && !client.chars().any(char::is_control),
            "Invalid Connect client ID"
        );
        let app = origin(
            &setting("T3CODE_HOSTED_APP_URL").unwrap_or_else(|| "https://app.t3.codes".into()),
        )?;
        let relay = origin(&setting("T3CODE_RELAY_URL").context("Set T3CODE_RELAY_URL")?)?;
        let issuer = if cfg!(debug_assertions)
            && setting("T3_TEST_RELAY").is_some()
            && relay.starts_with("http://127.0.0.1:")
            && app == relay
        {
            relay.clone()
        } else {
            issuer(
                &setting("T3CODE_CLERK_PUBLISHABLE_KEY")
                    .context("Set T3CODE_CLERK_PUBLISHABLE_KEY")?,
            )?
        };
        Ok(Self {
            issuer,
            client,
            app,
            relay,
        })
    }
    fn scope(&self) -> String {
        crate::digest(json!([self.issuer, self.client, self.relay, self.app]).to_string())
    }
    fn client(&self) -> Result<reqwest::Client> {
        if self.issuer.starts_with("http://127.0.0.1:") {
            Ok(reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()?)
        } else {
            http_client(10)
        }
    }
    async fn form(&self, action: &str, fields: &[(&str, &str)]) -> Result<(bool, Value)> {
        let response = self
            .client()?
            .post(format!("{}/oauth/{action}", self.issuer))
            .form(fields)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Connect authorization server unavailable"))?;
        let ok = response.status().is_success();
        let data = parse_body(response, 65536)
            .await
            .context("Invalid authorization response")?;
        Ok((ok, data))
    }
}
fn store(host: &Host, meta: &Metadata, reply: &Value, old: &Value) -> Result<()> {
    let access = required(reply, "access_token")?;
    ensure!(
        !access.chars().any(char::is_control) && access.len() < 32768,
        "Invalid authorization token"
    );
    let refresh = reply["refresh_token"]
        .as_str()
        .unwrap_or_else(|| s(old, "refresh"));
    let expires = reply["expires_in"]
        .as_i64()
        .filter(|v| (1..=366 * 86400).contains(v))
        .context("Invalid token lifetime")?;
    let token =
        json!({"access":access,"refresh":refresh,"expires":ms()+expires*1000,"scope":meta.scope()});
    host.database
        .edit_records(|db| vault::set(host, db, TOKEN, &token.to_string()))
}
fn load(host: &Host, meta: &Metadata) -> Result<Value> {
    let raw = host
        .database
        .read(|db| vault::get(host, db, TOKEN))?
        .context(AUTH_REQUIRED)?;
    let token: Value = serde_json::from_str(&raw)?;
    ensure!(token["scope"] == meta.scope(), AUTH_REQUIRED);
    Ok(token)
}
pub(super) fn summary(host: &Host, view: &mut Value) -> Result<()> {
    let metadata = Metadata::read();
    view["loginConfigured"] = json!(metadata.is_ok());
    view["authorized"] = json!(
        metadata
            .ok()
            .and_then(|meta| load(host, &meta).ok())
            .is_some_and(
                |v| v["expires"].as_i64().unwrap_or(0) > ms() || !s(&v, "refresh").is_empty()
            )
    );
    view["desiredLinkMode"] = host.database.record(STATE, DESIRED)?.unwrap_or_default();
    Ok(())
}
async fn access(host: &Host, meta: &Metadata) -> Result<String> {
    let token = load(host, meta)?;
    let expires = token["expires"].as_i64().unwrap_or_default();
    if expires > ms() + 300_000 || s(&token, "refresh").is_empty() && expires > ms() {
        return Ok(required(&token, "access")?.to_owned());
    }
    let refresh = required(&token, "refresh").context(AUTH_REQUIRED)?;
    let (ok, reply) = meta
        .form(
            "token",
            &[
                ("grant_type", "refresh_token"),
                ("client_id", &meta.client),
                ("refresh_token", refresh),
            ],
        )
        .await?;
    if !ok {
        if matches!(
            s(&reply, "error"),
            "invalid_grant" | "invalid_client" | "unauthorized_client"
        ) {
            host.database.edit_records(|db| vault::remove(db, TOKEN))?;
            bail!(AUTH_REQUIRED);
        }
        bail!("Could not refresh T3 Connect authorization");
    }
    store(host, meta, &reply, &token)?;
    Ok(required(&reply, "access_token")?.to_owned())
}

enum Pending {
    Device {
        code: String,
        interval: u64,
        next: Instant,
    },
    Browser {
        verifier: String,
        redirect: String,
        channel: oneshot::Receiver<Option<String>>,
    },
}
struct Session {
    id: String,
    meta: Metadata,
    request: Pending,
    expires: Instant,
    cancel: CancellationToken,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
#[derive(Default)]
pub(super) struct Login(Mutex<Option<Session>>);

async fn loopback(
    host: &Host,
    meta: &Metadata,
    cancel: &CancellationToken,
) -> Result<(Pending, Value, u64)> {
    let verify = B64.encode(auth::secret().as_bytes());
    let state = B64.encode(id());
    let challenge = B64.encode(Sha256::digest(verify.as_bytes()));
    let (tx, rx) = oneshot::channel();
    let channel = std::sync::Arc::new(Mutex::new(Some(tx)));
    let port = if cfg!(debug_assertions) && meta.issuer.starts_with("http://127.0.0.1:") {
        0
    } else {
        34338
    };
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .context("Port 34338 is busy. Use --headless to sign in with a device code.")?;
    let port = listener.local_addr()?.port();
    let auth_url = format!(
        "{}/connect#state={state}&challenge={challenge}&port={port}",
        meta.app
    );
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let router=Router::new().route("/callback",get(move|headers:HeaderMap,Query(query):Query<HashMap<String,String>>|{
        let channel=channel.clone();
        let state=state.clone();
        async move{
            let code=query.get("code").filter(|s|!s.is_empty()&&s.len()<=8192);
            let valid=headers.get("host").and_then(|v|v.to_str().ok())==Some(format!("127.0.0.1:{port}").as_str())
                &&query.get("state")==Some(&state)&&(code.is_some()||query.contains_key("error"));
            if !valid{return (StatusCode::BAD_REQUEST,"Invalid authorization callback").into_response();}
            let allowed=code.is_some()&&!query.contains_key("error");
            if let Some(send)=channel.lock().await.take(){let _=send.send(if allowed{code.cloned()}else{None});}
            else{return StatusCode::GONE.into_response();}
            let text=if allowed{"T3 Code로 돌아가 로그인을 완료하세요. 이 창은 닫아도 됩니다."}else{"로그인이 취소되었습니다."};
            ([("cache-control","no-store"),("content-security-policy","default-src 'none'; frame-ancestors 'none'"),("referrer-policy","no-referrer")],
                Html(format!("<!doctype html><html lang=ko><meta charset=utf-8><title>T3 Code</title><body><p>{text}</p></body></html>"))).into_response()
        }
    }));
    let stop = cancel.clone();
    let shutdown = host.shutdown.clone();
    tokio::spawn(async move {
        let stop = async move {
            tokio::select! {_=stop.cancelled()=>{},_=shutdown.cancelled()=>{},_=tokio::time::sleep(Duration::from_secs(600))=>{}}
        };
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(stop)
            .await;
    });
    Ok((
        Pending::Browser {
            verifier: verify,
            redirect,
            channel: rx,
        },
        json!({"url":auth_url}),
        600,
    ))
}

async fn device(meta: &Metadata) -> Result<(Pending, Value, u64)> {
    let (ok, response) = meta
        .form(
            "device_authorization",
            &[("client_id", &meta.client), ("scope", SCOPE)],
        )
        .await?;
    ensure!(ok, "Device sign-in is unavailable");
    let code = required(&response, "device_code")?.to_string();
    let user = required(&response, "user_code")?;
    ensure!(
        user.len() <= 128 && !user.chars().any(char::is_control),
        "Invalid device code"
    );
    let interval = response["interval"].as_u64().unwrap_or(5).clamp(1, 300);
    let ttl = response["expires_in"]
        .as_u64()
        .filter(|v| (1..=3600).contains(v))
        .context("Invalid device authorization lifetime")?;
    let address = |uri: &str| -> Result<url::Url> {
        let url = url::Url::parse(uri).context("Invalid sign-in URL")?;
        ensure!(
            uri.len() <= 8192
                && url.username().is_empty()
                && url.password().is_none()
                && url.host().is_some()
                && (url.scheme() == "https"
                    || meta.issuer.starts_with("http://127.0.0.1:")
                        && url.origin().ascii_serialization() == meta.issuer),
            "Invalid sign-in URL"
        );
        Ok(url)
    };
    let base = address(required(&response, "verification_uri")?)?;
    let mut info = json!({"userCode":user,"verificationUri":base.as_str()});
    if let Some(full) = response["verification_uri_complete"].as_str() {
        let url = address(full)?;
        ensure!(
            url.origin() == base.origin(),
            "Unexpected device approval origin"
        );
        info["url"] = json!(url.as_str());
    } else {
        info["url"] = json!(base.as_str());
    }
    let next = Instant::now() + Duration::from_secs(interval);
    Ok((
        Pending::Device {
            code,
            interval,
            next,
        },
        info,
        ttl,
    ))
}

async fn begin(host: &Host, input: &Value) -> Result<Value> {
    let meta = Metadata::read()?;
    if input["replace"] != true && access(host, &meta).await.is_ok() {
        return Ok(json!({"status":"authorized"}));
    }
    let mut slot = host.connect.login.0.lock().await;
    if let Some(session) = slot.as_ref() {
        ensure!(
            Instant::now() >= session.expires,
            "Sign-in is already in progress"
        );
    }
    let cancel = CancellationToken::new();
    let (request, mut info, ttl) = if input["headless"] == true {
        device(&meta).await?
    } else {
        loopback(host, &meta, &cancel).await?
    };
    let key = id();
    info["id"] = json!(key);
    info["status"] = json!("pending");
    info["expiresIn"] = json!(ttl);
    info["retryAfterMs"] = json!(if let Pending::Device { interval, .. } = &request {
        interval * 1000
    } else {
        500
    });
    *slot = Some(Session {
        id: key,
        meta,
        request,
        expires: Instant::now() + Duration::from_secs(ttl),
        cancel,
    });
    Ok(info)
}
fn pending(delay: u64) -> Value {
    json!({"status":"pending","retryAfterMs":delay})
}
impl Session {
    async fn poll(&mut self, host: &Host) -> Result<Value> {
        ensure!(self.expires > Instant::now(), TIMED_OUT);
        ensure!(
            self.meta == Metadata::read()?,
            "Authorization configuration has changed"
        );
        let meta = &self.meta;
        let reply = match &mut self.request {
            Pending::Device {
                code,
                interval,
                next,
            } => {
                let remaining = next.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    return Ok(pending((remaining.as_millis() as u64).max(50)));
                }
                let response = meta
                    .form(
                        "token",
                        &[
                            ("grant_type", GRANT),
                            ("client_id", &meta.client),
                            ("device_code", code),
                        ],
                    )
                    .await;
                let result = match response {
                    Ok((true, reply)) => Some(reply),
                    Ok((false, reply)) => {
                        match s(&reply, "error") {
                            "authorization_pending" => {}
                            "slow_down" => *interval = (*interval + 5).min(300),
                            "expired_token" => bail!(TIMED_OUT),
                            _ => bail!(DENIED),
                        }
                        None
                    }
                    Err(_) => {
                        *interval = (*interval * 2).min(300);
                        None
                    }
                };
                let Some(reply) = result else {
                    *next = Instant::now() + Duration::from_secs(*interval);
                    return Ok(pending(*interval * 1000));
                };
                reply
            }
            Pending::Browser {
                verifier,
                redirect,
                channel,
            } => {
                let code = match channel.try_recv() {
                    Err(oneshot::error::TryRecvError::Empty) => return Ok(pending(450)),
                    Err(_) => bail!(TIMED_OUT),
                    Ok(None) => bail!(DENIED),
                    Ok(Some(code)) => code,
                };
                let (ok, reply) = meta
                    .form(
                        "token",
                        &[
                            ("grant_type", "authorization_code"),
                            ("client_id", &meta.client),
                            ("redirect_uri", redirect),
                            ("code", &code),
                            ("code_verifier", verifier),
                        ],
                    )
                    .await?;
                ensure!(ok, DENIED);
                reply
            }
        };
        store(host, meta, &reply, &Value::Null)?;
        Ok(json!({"status":"authorized"}))
    }
}
async fn poll(host: &Host, input: &Value, abort: bool) -> Result<Value> {
    let mut slot = host.connect.login.0.lock().await;
    let session = slot.as_mut().context("Start sign-in first")?;
    ensure!(
        session.id == required(input, "id")?,
        "Unknown sign-in request"
    );
    let res = if abort {
        Ok(json!({"status":"cancelled"}))
    } else {
        session.poll(host).await
    };
    if res.as_ref().is_err() || res.as_ref().is_ok_and(|v| v["status"] != "pending") {
        *slot = None;
    }
    res
}

async fn provision(host: &Shared, mode: &str) -> Result<Value> {
    let managed = mode == "managed";
    let origin = host
        .connection_origin()
        .context("Enable local access before linking a managed environment")?;
    let meta = Metadata::read()?;
    let token = access(host, &meta).await?;
    if managed {
        ensure!(
            client::resolve(host, false).await?["status"] == "available",
            "Install a compatible relay client first"
        );
    }
    let post = |path: &str, data: Value| {
        let url = format!("{}/v1/client/{path}", meta.relay);
        let token = token.clone();
        async move {
            let result = http_client(120)?
                .post(url)
                .bearer_auth(token)
                .json(&data)
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("Connect service unavailable"))?;
            body(result).await
        }
    };
    let mut data = json!({"notificationsEnabled":true,"liveActivitiesEnabled":true,"managedTunnelsEnabled":managed});
    let response = post("environment-link-challenges", data.clone()).await?;
    data["proof"] = proof::link(
        host,
        &json!({"relayIssuer":meta.relay,"challenge":required(&response,"challenge")?,
        "endpoint":{"httpBaseUrl":origin,"wsBaseUrl":origin.replacen("http:","ws:",1),"providerKind":if managed{"cloudflare_tunnel"}else{"manual"}}}),
    )?;
    let mut result = post("environment-links", data).await?;
    ensure!(
        result["ok"] == true
            && result["environmentId"] == host.database.environment
            && result["endpointRuntime"].is_object() == managed,
        "Relay returned an unexpected link"
    );
    ensure!(
        host.connection_origin().as_deref() == Some(&origin),
        "The local server address changed during linking"
    );
    result["relayUrl"] = json!(meta.relay);
    apply(host, &result).await?;
    host.database.delete(STATE, DESIRED)?;
    enrollment::overview(host)
}

pub(super) async fn resume(host: &Shared) -> Result<()> {
    let Some(mode) = host.database.record(STATE, DESIRED)? else {
        return Ok(());
    };
    let Some(mode) = mode
        .as_str()
        .filter(|s| matches!(*s, "managed" | "publish_only"))
    else {
        return Ok(());
    };
    if config(host)?.is_null() {
        provision(host, mode).await?;
    }
    Ok(())
}
async fn link(host: &Shared, publish_only: bool) -> Result<Value> {
    let meta = Metadata::read()?;
    load(host, &meta)?;
    let mode = if publish_only {
        "publish_only"
    } else {
        "managed"
    };
    if publish_only {
        preferences(host, &json!({"publishAgentActivity":true}), true).await?;
    }
    let current = config(host)?;
    if publish_only && current["endpointRuntime"].is_object() {
        // Merely enabling publication leaves an existing tunnel untouched.
        return enrollment::overview(host);
    }
    if host.connection_origin().is_none() {
        host.database.put(STATE, DESIRED, &json!(mode))?;
        return enrollment::overview(host);
    }
    provision(host, mode).await
}
async fn publish(host: &Shared, enabled: bool) -> Result<Value> {
    preferences(host, &json!({"publishAgentActivity":enabled}), true).await?;
    if !enabled
        && host
            .database
            .record(STATE, DESIRED)?
            .as_ref()
            .is_some_and(|v| v == "publish_only")
    {
        host.database.delete(STATE, DESIRED)?;
    }
    if enabled
        && config(host)?.is_null()
        && Metadata::read().is_ok_and(|meta| load(host, &meta).is_ok())
    {
        return link(host, true).await;
    }
    enrollment::overview(host)
}

async fn deregister(host: &Shared, cfg: &Value) -> Result<bool> {
    let meta = Metadata::read()?;
    ensure!(
        cfg["relayUrl"] == meta.relay,
        "This relay is managed from a different account"
    );
    let token = access(host, &meta).await?;
    let url = format!(
        "{}/v1/client/environment-links/{}",
        meta.relay, host.database.environment
    );
    let result = http_client(12)?
        .delete(url)
        .bearer_auth(token)
        .send()
        .await?;
    Ok(body(result).await?["ok"] == true)
}
async fn disconnect(host: &Shared, logout: bool) -> Result<Value> {
    let old = config(host)?;
    let mut result = unlink(host).await?;
    let status = if old.is_null() {
        "not-linked"
    } else {
        match deregister(host, &old).await {
            Ok(true) => "revoked",
            Ok(false) => "not-linked",
            Err(_) => "check-account",
        }
    };
    result["relay"] = json!(status);
    if logout {
        *host.connect.login.0.lock().await = None;
        host.database.edit_records(|db| vault::remove(db, TOKEN))?;
        result["authorized"] = json!(false);
    }
    Ok(result)
}
pub(super) async fn request(host: &Shared, name: &str, input: &Value) -> Result<Value> {
    match name {
        "login-start" => begin(host, input).await,
        "login-check" | "login-abort" => poll(host, input, name == "login-abort").await,
        "link" => link(host, input["publishOnly"] == true).await,
        "publish" => publish(host, input["disable"] != true).await,
        "disconnect" | "logout" => disconnect(host, name == "logout").await,
        _ => bail!("Unknown Connect operation"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derives_only_an_https_origin_from_the_public_key() {
        assert_eq!(
            issuer(&format!(
                "pk_live_{}",
                STANDARD.encode("login.example.invalid$")
            ))
            .unwrap(),
            "https://login.example.invalid"
        );
        for v in [
            "",
            "user@host",
            "evil.example.invalid/another",
            "host:10080",
            "host#key",
        ] {
            assert!(issuer(&format!("pk_test_{}", STANDARD.encode(v))).is_err());
        }
    }
}
