//! Authorization codes are used exactly once. A grant is sealed under the
//! fingerprint of the effective transport (including client and headers).
use super::*;
use crate::{auth, now, vault};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use url::Url;

pub(super) struct Attempt {
    at: Instant,
    state: String,
    verifier: String,
    redirect: String,
    client: String,
    issued: Option<String>,
    meta: Value,
}
pub(super) fn start(host: &Host, key: &str, t: &Value) -> Result<Value> {
    let meta = discovery::lookup(&host.gateway, t)?
        .context("This server does not advertise OAuth sign-in")?;
    let random = uuid::Uuid::new_v4();
    let port = 20000 + (random.as_u128() % 40000);
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let (client, issued) = if let Some(value) = t["oauth"]["clientId"].as_str() {
        (value.to_owned(), None)
    } else {
        let target = settings::address(
            meta["registration"]
                .as_str()
                .context("Configure this server's OAuth client ID")?,
        )?;
        let registration = json!({"client_name":"T3 Code","redirect_uris":[redirect],
            "grant_types":["authorization_code","refresh_token"],"response_types":["code"],"token_endpoint_auth_method":"none"});
        let response = discovery::client()?
            .post(target)
            .json(&registration)
            .send()
            .map_err(|_| anyhow!("OAuth registration failed"))?;
        ensure!(
            response.status().is_success(),
            "OAuth client registration refused"
        );
        let registered = discovery::json_reply(response)?;
        (
            required(&registered, "client_id")?.to_owned(),
            registered["client_secret"].as_str().map(String::from),
        )
    };
    let verifier = auth::secret();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = auth::secret();
    let mut auth = settings::address(required(&meta, "authorization")?)?;
    let google = auth
        .host_str()
        .is_some_and(|v| v == "google.com" || v.ends_with(".google.com"));
    let keep = auth
        .query_pairs()
        .filter(|(k, _)| {
            !matches!(
                k.as_ref(),
                "response_type"
                    | "client_id"
                    | "scope"
                    | "resource"
                    | "redirect_uri"
                    | "state"
                    | "code_challenge"
                    | "code_challenge_method"
            )
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect::<Vec<_>>();
    auth.query_pairs_mut()
        .clear()
        .extend_pairs(keep)
        .append_pair("response_type", "code")
        .append_pair("client_id", &client)
        .append_pair("state", &state)
        .append_pair("redirect_uri", &redirect)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("resource", required(t, "url")?);
    let scope = s(&meta, "scope");
    if !scope.is_empty() {
        auth.query_pairs_mut().append_pair("scope", scope);
    }
    if google {
        auth.query_pairs_mut()
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent");
    }
    let mut pending = host.gateway.pending.lock().unwrap();
    pending.retain(|_, p| p.at.elapsed() < Duration::from_secs(600));
    ensure!(pending.len() < 256, "Too many pending sign-ins");
    pending.insert(
        key.to_owned(),
        Attempt {
            at: Instant::now(),
            state,
            verifier,
            redirect,
            client,
            issued,
            meta,
        },
    );
    Ok(json!({"authorizationUrl":auth.as_str(),"signedInAt":null}))
}
fn callback(attempt: &Attempt, input: &str) -> Result<String> {
    ensure!(
        input.len() <= 16384 && attempt.at.elapsed() < Duration::from_secs(600),
        "Start this sign-in again"
    );
    let url =
        Url::parse(input.trim()).map_err(|_| anyhow!("Paste the complete callback address"))?;
    let mut base = url.clone();
    base.set_query(None);
    ensure!(base.as_str() == attempt.redirect, "Wrong redirect address");
    let query = |key: &str| -> Result<Option<String>> {
        let mut pairs = url.query_pairs().filter(|(k, _)| k == key);
        let first = pairs.next();
        ensure!(pairs.next().is_none(), "Ambiguous callback");
        Ok(first.map(|(_, v)| v.into_owned()))
    };
    ensure!(
        query("state")?.as_deref() == Some(attempt.state.as_str()),
        "Wrong sign-in state"
    );
    if let Some(iss) = query("iss")? {
        ensure!(
            iss.trim_end_matches('/') == s(&attempt.meta, "issuer").trim_end_matches('/'),
            "Wrong OAuth issuer"
        );
    }
    ensure!(query("error")?.is_none(), "Sign-in declined");
    query("code")?
        .filter(|v| !v.is_empty())
        .context("Missing authorization code")
}
pub(super) fn complete(host: &Host, key: &str, t: &Value, input: &Value) -> Result<Value> {
    let (attempt, code) = {
        let mut pending = host.gateway.pending.lock().unwrap();
        let code = callback(
            pending.get(key).context("Start sign-in first")?,
            required(input, "callbackUrl")?,
        )?;
        (pending.remove(key).unwrap(), code)
    };
    let grant = json!({"client":attempt.client,"issued":attempt.issued,"issuer":attempt.meta["issuer"],
        "endpoint":attempt.meta["endpoint"],"basic":attempt.meta["basic"],"signedInAt":now(),"id":crate::id()});
    let grant = exchange(
        host,
        key,
        t,
        grant,
        vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &attempt.verifier),
            ("redirect_uri", &attempt.redirect),
        ],
    )?;
    Ok(json!({"signedInAt":grant["signedInAt"]}))
}
fn seconds() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
fn exchange<'a>(
    host: &Host,
    key: &str,
    t: &'a Value,
    mut grant: Value,
    params: Vec<(&'a str, &'a str)>,
) -> Result<Value> {
    let issuer = settings::address(required(&grant, "issuer")?)?;
    let target = settings::address(required(&grant, "endpoint")?)?;
    discovery::trusted(t, &issuer, &target)?;
    let credential = t["oauth"]["clientSecret"]["value"]
        .as_str()
        .or(grant["issued"].as_str())
        .filter(|v| !v.is_empty());
    let mut request = discovery::client()?.post(target);
    let client = required(&grant, "client")?;
    let mut fields = params;
    fields.push(("resource", required(t, "url")?));
    if let Some(secret) = credential
        && grant["basic"] == true
    {
        let encoded =
            |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
        request = request.basic_auth(encoded(client), Some(encoded(secret)));
    } else {
        fields.push(("client_id", client));
        if let Some(secret) = credential {
            fields.push(("client_secret", secret));
        }
    }
    let reply = request
        .form(&fields)
        .send()
        .map_err(|_| anyhow!("Could not contact the OAuth token endpoint"))?;
    let success = reply.status().is_success();
    let token = discovery::json_reply(reply)?;
    if !success {
        if token["error"] == "invalid_grant" && grant["access"].is_string() {
            remove(host, key)?;
        }
        bail!("The OAuth token endpoint refused this request");
    }
    let access = required(&token, "access_token")?;
    ensure!(
        !access.chars().any(char::is_whitespace)
            && token["token_type"]
                .as_str()
                .is_none_or(|v| v.eq_ignore_ascii_case("bearer")),
        "Unsupported OAuth token"
    );
    let current = seconds();
    grant["access"] = json!(access);
    grant["refreshed"] = json!(current);
    grant["expires"] = json!(
        token["expires_in"]
            .as_i64()
            .map(|n| current.saturating_add(n.max(0)))
    );
    if let Some(refresh) = token["refresh_token"].as_str().filter(|v| !v.is_empty()) {
        grant["refresh"] = json!(refresh);
    }
    host.database
        .edit_records(|db| vault::set(host, db, key, &grant.to_string()))?;
    Ok(grant)
}
pub(super) fn load(host: &Host, key: &str) -> Result<Option<Value>> {
    host.database.read(|db| {
        let Some(raw) = vault::get(host, db, key)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&raw)?))
    })
}
pub(super) fn remove(host: &Host, key: &str) -> Result<()> {
    host.gateway.pending.lock().unwrap().remove(key);
    host.database.edit_records(|db| vault::remove(db, key))
}
pub(super) fn token(
    host: &Host,
    key: &str,
    t: &Value,
    grant_id: &str,
    force: Option<&str>,
) -> Result<String> {
    let lock = host.gateway.lock(key);
    let _guard = lock.lock().unwrap();
    let mut grant = load(host, key)?
        .filter(|v| v["id"] == grant_id)
        .context("MCP sign-in expired")?;
    let now = seconds();
    let issued = grant["refreshed"].as_i64().unwrap_or(0);
    let due = grant["expires"]
        .as_i64()
        .is_some_and(|n| now >= n - ((n - issued).max(0) / 5).min(300));
    let forced = force.is_some_and(|key| grant["access"] == key);
    if due || forced {
        if let Some(refresh) = grant["refresh"].as_str().map(String::from) {
            grant = exchange(
                host,
                key,
                t,
                grant,
                vec![("grant_type", "refresh_token"), ("refresh_token", &refresh)],
            )?;
        } else {
            ensure!(
                !forced && grant["expires"].as_i64().is_none_or(|v| v > now),
                "Sign in to the server again"
            );
        }
    }
    Ok(required(&grant, "access")?.to_owned())
}
