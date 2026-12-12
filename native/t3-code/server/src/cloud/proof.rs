//! Ed25519 envelopes are distinct for linking, recovery, health and
//! credential minting. Never use the unverified challenge as authorization.
use super::*;
use crate::{db::records, id, vault};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use time::OffsetDateTime;

const KEY: &str = "connect:signing-key";
const PREFIX: &[u8] = &[
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const REPLAY: &str = "connect.replay";
const REJECTED: &str = "Invalid relay proof";
fn clock() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn signing_key(host: &Host) -> Result<Ed25519KeyPair> {
    let stored = host.database.read(|db| vault::get(host, db, KEY))?;
    let bytes = if let Some(value) = stored {
        value
    } else {
        host.database.edit_records(|db| {
            if let Some(stored) = vault::get(host, db, KEY)? {
                return Ok(stored);
            }
            let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("Key generation failed"))?;
            let raw = STANDARD.encode(key.as_ref());
            vault::set(host, db, KEY, &raw)?;
            Ok(raw)
        })?
    };
    Ed25519KeyPair::from_pkcs8(&STANDARD.decode(bytes)?)
        .map_err(|_| anyhow::anyhow!("Host signing key unavailable"))
}
fn pem(key: &Ed25519KeyPair) -> String {
    let encoded = STANDARD.encode([PREFIX, key.public_key().as_ref()].concat());
    format!("-----BEGIN PUBLIC KEY-----\n{encoded}\n-----END PUBLIC KEY-----")
}
pub(super) fn public(raw: &str) -> Result<Vec<u8>> {
    ensure!(raw.len() < 1024, "Invalid mint key");
    let pem = raw
        .trim()
        .strip_prefix("-----BEGIN PUBLIC KEY-----")
        .and_then(|body| body.strip_suffix("-----END PUBLIC KEY-----"))
        .context("Expected an Ed25519 public key")?;
    let bytes = STANDARD.decode(pem.split_ascii_whitespace().collect::<String>())?;
    ensure!(
        bytes.len() == PREFIX.len() + 32 && bytes.starts_with(PREFIX),
        "Invalid Ed25519 public key"
    );
    Ok(bytes[PREFIX.len()..].to_vec())
}
fn sign(key: &Ed25519KeyPair, kind: &str, claims: &Value) -> String {
    let token = format!(
        "{}.{}",
        B64.encode(json!({"alg":"EdDSA","typ":kind}).to_string()),
        B64.encode(claims.to_string())
    );
    format!(
        "{token}.{}",
        B64.encode(key.sign(token.as_bytes()).as_ref())
    )
}
fn issuer(value: &str) -> &str {
    value.trim().trim_end_matches('/')
}
fn claims(host: &Host, audience: &str, iat: i64, exp: i64) -> Value {
    let env = &host.database.environment;
    json!({"iss":format!("t3-env:{env}"),"aud":issuer(audience),"sub":env,"iat":iat,"exp":exp,"jti":id(),"environmentId":env})
}
fn decode(part: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&B64.decode(part)?)?)
}
fn challenge_time(challenge: &str) -> i64 {
    challenge
        .split('.')
        .nth(1)
        .and_then(|v| decode(v).ok())
        .and_then(|v| v["iat"].as_i64())
        .filter(|v| *v > 0 && *v < 9_007_199_254_740_991)
        .unwrap_or_else(clock)
}
pub(super) fn enrollment(host: &Host, relay: &str, fields: Value) -> Result<(String, String)> {
    use sha2::{Digest, Sha256};
    let key = signing_key(host)?;
    let time = clock();
    let mut body = claims(host, relay, time, time + 300);
    body["environmentPublicKey"] = json!(pem(&key));
    for (k, v) in fields.as_object().context("Invalid request")? {
        body[k] = v.clone();
    }
    let digest = B64.encode(Sha256::digest([PREFIX, key.public_key().as_ref()].concat()));
    Ok((sign(&key, "t3-env-host-request+jwt", &body), digest))
}
pub(super) fn link(host: &Host, input: &Value) -> Result<Value> {
    let challenge = required(input, "challenge")?;
    let endpoint = &input["endpoint"];
    let kind = required(endpoint, "providerKind")?;
    ensure!(
        matches!(kind, "manual" | "cloudflare_tunnel") && challenge.len() <= 16 * 1024,
        "Invalid relay challenge"
    );
    let http = url::Url::parse(required(endpoint, "httpBaseUrl")?)?;
    let ws = url::Url::parse(required(endpoint, "wsBaseUrl")?)?;
    ensure!(
        matches!(
            (http.scheme(), ws.scheme()),
            ("https", "wss") | ("http", "ws")
        ) && http.host().is_some()
            && ws.host() == http.host()
            && ws.port_or_known_default() == http.port_or_known_default()
            && [&http, &ws].iter().all(|u| u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()),
        "Invalid link endpoint"
    );
    let issued = challenge_time(challenge);
    let mut payload = claims(host, required(input, "relayIssuer")?, issued, issued + 300);
    let key = signing_key(host)?;
    payload["challenge"] = json!(challenge);
    payload["descriptor"] = host.environment();
    payload["environmentPublicKey"] = json!(pem(&key));
    payload["endpoint"] = json!({"providerKind":kind,"httpBaseUrl":http.as_str().trim_end_matches('/'),"wsBaseUrl":ws.as_str().trim_end_matches('/')});
    payload["origin"] = local_origin(host)?;
    payload["scopes"] = if kind == "cloudflare_tunnel" {
        json!(["agent_activity_notifications", "managed_tunnels"])
    } else {
        json!(["agent_activity_notifications"])
    };
    Ok(json!(sign(&key, "t3-env-link+jwt", &payload)))
}
pub(super) fn local_origin(host: &Host) -> Result<Value> {
    let local = host
        .connection_origin()
        .context("Start the local T3 server before linking")?;
    let url = url::Url::parse(&local)?;
    ensure!(
        url.host_str() == Some("127.0.0.1") && url.scheme() == "http",
        "Invalid server address"
    );
    Ok(json!({"localHttpHost":"127.0.0.1","localHttpPort":url.port_or_known_default()}))
}
pub(super) fn recovery(host: &Host, cfg: &Value, tunnel: Option<&str>) -> Result<Value> {
    let issued = clock();
    let mut token = claims(host, required(cfg, "relayIssuer")?, issued, issued + 60);
    let mut body = json!({"cloudUserId":cfg["cloudUserId"],"origin":local_origin(host)?});
    if let Some(id) = tunnel {
        body["tunnelId"] = json!(id);
    }
    token
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    token["action"] = json!(if tunnel.is_some() {
        "register"
    } else {
        "recover"
    });
    body["proof"] = json!(sign(
        &signing_key(host)?,
        "t3-env-managed-tunnel-recovery+jwt",
        &token
    ));
    Ok(body)
}
fn verify(token: &str, kind: &str, key: &[u8]) -> Result<Value> {
    ensure!(token.len() <= 32 * 1024, REJECTED);
    let (payload, signature) = token.rsplit_once('.').context(REJECTED)?;
    let (header, body) = payload.split_once('.').context(REJECTED)?;
    let h = decode(header)?;
    ensure!(
        h["typ"] == kind
            && h["alg"] == "EdDSA"
            && h.get("crit").is_none()
            && h.get("b64").is_none(),
        REJECTED
    );
    UnparsedPublicKey::new(&ED25519, key)
        .verify(payload.as_bytes(), &B64.decode(signature)?)
        .map_err(|_| anyhow::anyhow!(REJECTED))?;
    decode(body)
}
fn consume(host: &Host, scope: &str, claims: &Value, expiry: i64) -> Result<()> {
    let now = clock();
    host.database.edit_records(|tx| {
        tx.execute(
            "DELETE FROM records WHERE namespace=?1 AND CAST(value AS INTEGER)<?2",
            (REPLAY, now),
        )?;
        for field in ["nonce", "jti"] {
            let raw = required(claims, field)?;
            ensure!(raw.len() <= 512, REJECTED);
            let marker = format!("{scope}:{field}:{}", crate::digest(raw));
            ensure!(
                records::read(tx, REPLAY, &marker)?.is_none(),
                "Relay proof replayed"
            );
            records::put(tx, REPLAY, &marker, &json!(expiry))?;
        }
        Ok(())
    })
}
pub(super) fn answer(host: &Host, cfg: &Value, request: &Value, mint: bool) -> Result<Value> {
    let env = &host.database.environment;
    let public = public(required(cfg, "cloudMintPublicKey")?)?;
    let kind = if mint {
        "t3-cloud-mint+jwt"
    } else {
        "t3-cloud-health+jwt"
    };
    let token = verify(required(request, "proof")?, kind, &public)?;
    let now = OffsetDateTime::now_utc();
    let iat = token["iat"].as_i64().context(REJECTED)?;
    let exp = token["exp"].as_i64().context(REJECTED)?;
    let issued = now.unix_timestamp();
    ensure!(
        iat > 0 && iat <= issued + 60 && exp > issued && exp > iat && exp - iat <= 300,
        REJECTED
    );
    let relay = issuer(required(cfg, "relayIssuer")?);
    let scope = if mint {
        "environment:connect"
    } else {
        "environment:status"
    };
    ensure!(
        token["iss"] == relay
            && token["aud"] == format!("t3-env:{env}")
            && token["sub"] == cfg["cloudUserId"]
            && token["environmentId"] == *env
            && token["scope"] == json!([scope]),
        REJECTED
    );
    let key = signing_key(host)?;
    if mint {
        let thumbprint = required(&token, "clientProofKeyThumbprint")?;
        ensure!(
            token["cnf"]["jkt"] == thumbprint && B64.decode(thumbprint)?.len() == 32,
            REJECTED
        );
        consume(host, scope, &token, exp)?;
        let approval = host.database.settings()?["requireConnectDeviceApproval"] == true;
        let (credential, expires) = host.auth.issue_connect(host, thumbprint, approval)?;
        let mut response = claims(host, relay, issued, expires.unix_timestamp());
        response["requestNonce"] = token["nonce"].clone();
        response["clientProofKeyThumbprint"] = json!(thumbprint);
        response["credential"] = json!(credential);
        Ok(
            json!({"credential":credential,"expiresAt":crate::timestamp(expires),"proof":sign(&key,"t3-env-mint+jwt",&response)}),
        )
    } else {
        consume(host, scope, &token, exp)?;
        let mut response = claims(host, relay, issued, issued + 300);
        response["requestNonce"] = token["nonce"].clone();
        response["status"] = json!("online");
        response["descriptor"] = host.environment();
        response["checkedAt"] = json!(crate::timestamp(now));
        Ok(
            json!({"status":"online","environmentId":env,"descriptor":response["descriptor"],"checkedAt":response["checkedAt"],
            "proof":sign(&key,"t3-env-health+jwt",&response)}),
        )
    }
}
// Only a signed delivery may supply the original arrival time or the
// idempotency key. A direct HTTP sender can choose the same header names.
pub(crate) struct Delivery {
    pub id: String,
    pub at: chrono::DateTime<chrono::Utc>,
}
pub(crate) fn delivery(
    host: &Host,
    hook: &str,
    headers: &axum::http::HeaderMap,
) -> Option<Delivery> {
    let unique = |name: &str| {
        let mut it = headers.get_all(name).iter();
        let value = it.next()?.to_str().ok()?;
        (it.next().is_none() && !value.trim().is_empty()).then_some(value)
    };
    let signed = unique("x-t3-relay-delivery")?;
    let id = unique("x-t3-relay-delivery-id")?;
    let received = unique("x-t3-relay-received-at")?;
    let cfg = super::config(host).ok()?;
    if cfg["revoked"] == true || id.len() > 512 || received.len() > 80 {
        return None;
    }
    let key = public(cfg["cloudMintPublicKey"].as_str()?).ok()?;
    let proof = verify(signed, "t3-relay-hook-delivery+jwt", &key).ok()?;
    let now = chrono::Utc::now();
    let issued = proof["iat"].as_i64()?;
    let expires = proof["exp"].as_i64()?;
    let expected = &host.database.environment;
    if issued < now.timestamp() - 25 * 3600
        || issued > now.timestamp() + 60
        || expires <= now.timestamp()
        || expires <= issued
        || proof["hookId"] != hook
        || proof["receivedAt"] != received
        || proof["deliveryId"] != id
        || proof["environmentId"] != *expected
        || proof["aud"] != format!("t3-env:{expected}")
        || proof["iss"] != issuer(cfg["relayIssuer"].as_str()?)
        || required(&proof, "sub").is_err()
        || required(&proof, "jti").is_err()
    {
        return None;
    }
    let at = received
        .parse::<chrono::DateTime<chrono::Utc>>()
        .ok()?
        .min(now);
    Some(Delivery {
        id: id.to_owned(),
        at,
    })
}

pub(super) fn activity(host: &Host, cfg: &Value, thread: &str, state: &Value) -> Result<Value> {
    let time = clock();
    let mut body = claims(host, required(cfg, "relayIssuer")?, time, time + 300);
    body["threadId"] = json!(thread);
    body["state"] = state.clone();
    Ok(json!({"state":state,"proof":sign(&signing_key(host)?,"t3-env-activity+jwt",&body)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relay_signatures_are_bound_to_type_and_payload() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let pk = public(&pem(&key)).unwrap();
        let sample = json!({"iss":"sample"});
        let token = sign(&key, "t3-cloud-health+jwt", &sample);
        assert_eq!(verify(&token, "t3-cloud-health+jwt", &pk).unwrap(), sample);
        assert!(verify(&token, "t3-cloud-mint+jwt", &pk).is_err());
        let fake = token.replace(&B64.encode(sample.to_string()), &B64.encode(b"{}"));
        assert!(verify(&fake, "t3-cloud-health+jwt", &pk).is_err());
    }
}
