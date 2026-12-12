//! OIDC metadata and signed identity checks for the optional T3-managed
//! profile. Never accept a caller-selected issuer, signing key or token URL.
use super::*;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use reqwest::Client;

pub(super) const ISSUER: &str = "https://auth.openai.com";
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";
pub(super) const SHARING: &str = "chatgpt.tokens.use.direct";

pub(super) struct Provider {
    http: Client,
    discovery: Value,
}

pub(super) fn client_id(id: &str) -> Result<&str> {
    ensure!(
        id.len() <= 105
            && id.strip_prefix("oaiapp_").is_some_and(|s| !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))),
        "Invalid client registration"
    );
    Ok(id)
}

fn metadata(doc: &Value) -> Result<()> {
    ensure!(doc["issuer"] == ISSUER, "Unexpected OpenID issuer");
    for key in [
        "authorization_endpoint",
        "token_endpoint",
        "jwks_uri",
        "revocation_endpoint",
    ] {
        if key == "revocation_endpoint" && doc[key].is_null() {
            continue;
        }
        let url = Url::parse(required(doc, key)?)?;
        ensure!(
            url.origin().ascii_serialization() == ISSUER
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
            "Invalid OpenID endpoint"
        );
    }
    Ok(())
}

fn claims(keys: &JwkSet, token: &str, client: &str, nonce: Option<&str>) -> Result<Value> {
    ensure!(token.len() <= 16384, "Identity token too long");
    let header = jsonwebtoken::decode_header(token)?;
    ensure!(
        matches!(header.alg, Algorithm::RS256 | Algorithm::ES256),
        "Unsupported signing algorithm"
    );
    let key = keys
        .find(header.kid.as_deref().context("No key ID")?)
        .context("Unknown signing key")?;
    ensure!(
        key.common
            .public_key_use
            .as_ref()
            .is_none_or(|u| *u == jsonwebtoken::jwk::PublicKeyUse::Signature),
        "Not a signing key"
    );
    ensure!(
        key.common
            .key_algorithm
            .as_ref()
            .is_none_or(|a| a.to_string() == format!("{:?}", header.alg)),
        "Key algorithm mismatch"
    );
    let mut validation = Validation::new(header.alg);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[client_id(client)?]);
    validation.set_required_spec_claims(&["exp", "iss", "sub", "aud"]);
    validation.leeway = 5;
    validation.validate_nbf = true;
    let data =
        jsonwebtoken::decode::<Value>(token, &DecodingKey::from_jwk(key)?, &validation)?.claims;
    ensure!(
        nonce.is_none_or(|n| data["nonce"] == n) && required(&data, "sub")?.len() <= 1024,
        "Identity mismatch"
    );
    ensure!(
        data["azp"].is_null() || data["azp"] == client,
        "Unexpected authorized party"
    );
    ensure!(
        data["email"].is_null()
            || data["email"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 320 && !s.contains(char::is_control)),
        "Invalid email"
    );
    Ok(data)
}

impl Provider {
    pub(super) async fn open() -> Result<Self> {
        let http = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()?;
        let url = format!("{ISSUER}/.well-known/openid-configuration");
        let discovery = serde_json::from_str(&crate::archive::metadata(&http, &url).await?)?;
        metadata(&discovery)?;
        Ok(Self { http, discovery })
    }
    pub(super) fn authorization(&self) -> Result<Url> {
        Ok(Url::parse(required(
            &self.discovery,
            "authorization_endpoint",
        )?)?)
    }
    pub(super) async fn verify(
        &self,
        token: &str,
        client: &str,
        nonce: Option<&str>,
    ) -> Result<Value> {
        let url = required(&self.discovery, "jwks_uri")?;
        let keys = serde_json::from_str(&crate::archive::metadata(&self.http, url).await?)?;
        claims(&keys, token, client, nonce)
    }
    pub(super) async fn exchange(&self, fields: &[(&str, &str)]) -> Result<Value> {
        let mut response = self
            .http
            .post(required(&self.discovery, "token_endpoint")?)
            .form(fields)
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "Token exchange was declined"
        );
        let mut bytes = vec![];
        while let Some(chunk) = response.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= 128 * 1024, "Reply too large");
            bytes.extend_from_slice(&chunk);
        }
        let token: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            required(&token, "token_type")?.eq_ignore_ascii_case("bearer")
                && token["expires_in"]
                    .as_i64()
                    .is_some_and(|n| (1..=31_536_000).contains(&n)),
            "Invalid credential"
        );
        for name in ["access_token", "refresh_token", "id_token"] {
            if name != "access_token" && token[name].is_null() {
                continue;
            }
            ensure!(required(&token, name)?.len() <= 16384, "Invalid credential");
        }
        required(&token, "scope")?;
        Ok(token)
    }
    pub(super) async fn revoke(&self, data: &Value) -> Result<()> {
        let url = required(&self.discovery, "revocation_endpoint")?;
        let response = self
            .http
            .post(url)
            .form(&[
                ("token", required(data, "refreshToken")?),
                ("token_type_hint", "refresh_token"),
                ("client_id", required(data, "clientId")?),
            ])
            .send()
            .await?;
        ensure!(response.status().is_success(), "Revocation not confirmed");
        Ok(())
    }
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(super) fn merge_tokens(credentials: &mut Value, token: &Value, issued: i64) -> Result<()> {
    let scopes = required(token, "scope")?
        .split_whitespace()
        .collect::<Vec<_>>();
    let earliest = token["earliest_refresh_at"]
        .as_i64()
        .or_else(|| {
            let text = token["earliest_refresh_at"].as_str()?;
            text.parse().ok().or_else(|| {
                chrono::DateTime::parse_from_rfc3339(text)
                    .ok()
                    .map(|t| t.timestamp_millis())
            })
        })
        .map(|n| {
            if n < 1_000_000_000_000 {
                n.saturating_mul(1000)
            } else {
                n
            }
        });
    credentials["accessToken"] = token["access_token"].clone();
    credentials["refreshToken"] = token["refresh_token"].clone();
    credentials["expiresAt"] =
        json!(issued + token["expires_in"].as_i64().context("Missing lifetime")? * 1000);
    credentials["earliestRefreshAt"] = json!(earliest);
    credentials["scopes"] = json!(scopes);
    ensure!(
        scopes.contains(&SHARING),
        "Token sharing was not enabled for this connection"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
    };

    #[test]
    fn enforces_signed_issuer_client_expiry_and_nonce() {
        let rng = SystemRandom::new();
        let document =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref(), &rng)
                .unwrap();
        let point = key.public_key().as_ref();
        let keys: JwkSet = serde_json::from_value(
            json!({"keys":[{"kty":"EC","kid":"test","crv":"P-256","alg":"ES256",
            "x":B64.encode(&point[1..33]),"y":B64.encode(&point[33..]),"use":"sig"}]}),
        )
        .unwrap();
        let sign = |data: &Value| {
            let header = json!({"alg":"ES256","kid":"test","typ":"JWT"});
            let body = format!(
                "{}.{}",
                B64.encode(header.to_string()),
                B64.encode(data.to_string())
            );
            let sig = key.sign(&rng, body.as_bytes()).unwrap();
            format!("{body}.{}", B64.encode(sig.as_ref()))
        };
        let claim = json!({"sub":"demo","iss":ISSUER,"aud":"oaiapp_test","nonce":"local","exp":now_ms()/1000+300});
        let token = sign(&claim);
        assert_eq!(
            claims(&keys, &token, "oaiapp_test", Some("local")).unwrap()["sub"],
            "demo"
        );
        assert!(claims(&keys, &token, "oaiapp_other", None).is_err());
        assert!(claims(&keys, &token, "oaiapp_test", Some("stale")).is_err());
        assert!(claims(&keys, &format!("{token}extra"), "oaiapp_test", None).is_err());
        for (field, value) in [
            ("iss", json!("https://example.invalid")),
            ("exp", json!(now_ms() / 1000 - 30)),
            ("sub", Value::Null),
            ("aud", json!(false)),
            ("azp", json!("oaiapp_other")),
        ] {
            let mut data = claim.clone();
            data[field] = value;
            assert!(
                claims(&keys, &sign(&data), "oaiapp_test", None).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn metadata_pins_all_token_and_verification_endpoints() {
        let mut valid = json!({"issuer":ISSUER,"token_endpoint":format!("{ISSUER}/token"),
            "authorization_endpoint":format!("{ISSUER}/auth"),"jwks_uri":format!("{ISSUER}/.well-known/jwks")});
        metadata(&valid).unwrap();
        for path in [
            "http://auth.openai.com/token",
            "https://auth.openai.com.fake.invalid/token",
            "https://evil.invalid@auth.openai.com/token",
        ] {
            valid["revocation_endpoint"] = json!(path);
            assert!(metadata(&valid).is_err());
        }
    }

    #[test]
    fn renewal_keeps_profile_identity_and_requires_direct_use_scope() {
        let mut profile = json!({"clientId":"oaiapp_A","subject":"demo"});
        let mut token = json!({"access_token":"demo","refresh_token":"test-only","expires_in":120,"scope":"openid","earliest_refresh_at":1745432100});
        assert!(merge_tokens(&mut profile, &token, 0).is_err());
        token["scope"] = json!(SHARING);
        merge_tokens(&mut profile, &token, 200).unwrap();
        assert_eq!(profile["clientId"], "oaiapp_A");
        assert_eq!(profile["expiresAt"], 120200);
        assert_eq!(profile["earliestRefreshAt"], 1745432100000_i64);
    }
}
