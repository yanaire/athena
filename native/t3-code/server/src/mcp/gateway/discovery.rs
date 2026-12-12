use super::*;
use reqwest::blocking::{Client, Response};
use url::Url;

pub(super) fn client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(15))
        .build()?)
}
pub(super) fn capped(reply: Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        reply.content_length().is_none_or(|v| v <= limit as u64),
        "Response too large"
    );
    let mut bytes = Vec::new();
    reply
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow!("Could not read MCP response"))?;
    ensure!(bytes.len() <= limit, "Response too large");
    Ok(bytes)
}
pub(super) fn json_reply(reply: Response) -> Result<Value> {
    let v: Value = serde_json::from_slice(&capped(reply, 256 * 1024)?)
        .map_err(|_| anyhow!("Invalid OAuth response"))?;
    ensure!(v.is_object(), "Invalid OAuth response");
    Ok(v)
}
fn metadata(c: &Client, url: &str, responded: &mut bool) -> Option<Value> {
    let target = settings::address(url).ok()?;
    let r = c.get(target).send().ok()?;
    *responded = true;
    if !r.status().is_success() {
        return None;
    }
    json_reply(r).ok()
}
fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}
fn protected(c: &Client, u: &Url, responded: &mut bool) -> Option<Value> {
    let base = format!(
        "{}/.well-known/oauth-protected-resource",
        u.origin().ascii_serialization()
    );
    let path = u.path().trim_end_matches('/');
    if !path.is_empty()
        && let Some(d) = metadata(c, &format!("{base}{path}"), responded)
    {
        return Some(d);
    }
    if let Some(d) = metadata(c, &base, responded) {
        return Some(d);
    }
    let r = c
        .get(u.clone())
        .header("Accept", "application/json, text/event-stream")
        .send()
        .ok()?;
    *responded = true;
    if r.status() != 401 {
        return None;
    }
    let challenge = r.headers().get("www-authenticate")?.to_str().ok()?;
    let rx = regex::Regex::new(r#"(?i)resource_metadata="([^"]+)""#).ok()?;
    let target = settings::address(rx.captures(challenge)?.get(1)?.as_str()).ok()?;
    if target.origin() != u.origin() {
        return None;
    }
    metadata(c, target.as_str(), responded)
}
pub(super) fn trusted(t: &Value, issuer: &Url, endpoint: &Url) -> Result<()> {
    let client = &t["oauth"];
    let secret = client["clientSecret"]["value"]
        .as_str()
        .is_some_and(|s| !s.is_empty());
    let resource = settings::address(required(t, "url")?)?;
    let accepted = if let Some(pin) = client["issuer"].as_str() {
        same(settings::address(pin)?.as_str(), issuer.as_str())
    } else {
        !secret || issuer.origin() == resource.origin()
    };
    let destination = if let Some(pin) = client["tokenEndpoint"].as_str() {
        &settings::address(pin)? == endpoint
    } else {
        !secret || endpoint.origin() == issuer.origin()
    };
    ensure!(
        accepted && destination,
        "Check the configured OAuth issuer and token endpoint"
    );
    Ok(())
}
fn discover(t: &Value) -> Result<Option<Value>> {
    let resource = settings::address(required(t, "url")?)?;
    let mut responded = false;
    let c = client()?;
    let document = protected(&c, &resource, &mut responded).unwrap_or_default();
    if let Some(name) = document["resource"].as_str() {
        ensure!(
            same(name, resource.as_str()),
            "OAuth metadata is for a different resource"
        );
    }
    let origin = resource.origin().ascii_serialization();
    let issuer = settings::address(
        document["authorization_servers"][0]
            .as_str()
            .unwrap_or(&origin),
    )?;
    ensure!(issuer.query().is_none(), "Invalid issuer");
    let host = issuer.origin().ascii_serialization();
    let path = issuer.path().trim_end_matches('/');
    let mut urls = vec![
        format!("{host}/.well-known/oauth-authorization-server{path}"),
        format!("{host}/.well-known/openid-configuration{path}"),
    ];
    if !path.is_empty() {
        urls.push(format!("{host}{path}/.well-known/openid-configuration"));
    }
    let Some(info) = urls
        .into_iter()
        .find_map(|url| metadata(&c, &url, &mut responded))
    else {
        ensure!(responded, "The OAuth server did not respond");
        return Ok(None);
    };
    ensure!(
        same(required(&info, "issuer")?, issuer.as_str()),
        "OAuth issuer mismatch"
    );
    let auth = settings::address(required(&info, "authorization_endpoint")?)?;
    let token = settings::address(required(&info, "token_endpoint")?)?;
    trusted(t, &issuer, &token)?;
    if let Some(methods) = info["code_challenge_methods_supported"].as_array() {
        ensure!(
            methods.iter().any(|m| m == "S256"),
            "This issuer cannot protect a sign-in with PKCE"
        );
    }
    let scopes = rows(&document, "scopes_supported")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let basic = info["token_endpoint_auth_methods_supported"]
        .as_array()
        .is_none_or(|v| {
            v.iter().any(|m| m == "client_secret_basic")
                && !v.iter().any(|m| m == "client_secret_post")
        });
    Ok(Some(
        json!({"issuer":issuer.as_str(),"authorization":auth.as_str(),"endpoint":token.as_str(),
        "registration":info["registration_endpoint"],"scope":scopes,"basic":basic}),
    ))
}
pub(super) fn lookup(g: &Gateway, t: &Value) -> Result<Option<Value>> {
    let key = fingerprint(t);
    if let Some((_, v)) = g
        .discovery
        .lock()
        .unwrap()
        .get(&key)
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(600))
    {
        return Ok(v.clone());
    }
    let value = discover(t)?;
    let mut cache = g.discovery.lock().unwrap();
    if cache.len() >= 512 {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), value.clone()));
    Ok(value)
}

pub(super) fn icon(g: &Gateway, t: &Value) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let url = settings::address(s(t, "url")).ok()?;
    let origin = url.origin().ascii_serialization();
    if let Some((_, v)) = g
        .icons
        .lock()
        .unwrap()
        .get(&origin)
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(3600))
    {
        return v.clone();
    }
    let file = (|| {
        let r = client()
            .ok()?
            .get(format!("{origin}/favicon.ico"))
            .send()
            .ok()?;
        if !r.status().is_success() {
            return None;
        }
        let data = capped(r, 64 * 1024).ok()?;
        let mime = match data.as_slice() {
            [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [0, 0, 1, 0, ..] => "image/x-icon",
            _ => return None,
        };
        Some(format!("data:{mime};base64,{}", STANDARD.encode(data)))
    })();
    let mut icons = g.icons.lock().unwrap();
    if icons.len() >= 512 {
        icons.clear();
    }
    icons.insert(origin, (Instant::now(), file.clone()));
    file
}
