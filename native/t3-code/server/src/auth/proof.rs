//! DPoP proofs are verified at the HTTP boundary, before the handler can
//! consume a grant or issue a socket ticket. Persist replay markers briefly
//! across restarts, only after authenticating the key or bootstrap token.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature;
use sha2::{Digest, Sha256};

pub(super) struct Proof {
    pub thumbprint: String,
    marker: String,
}

pub(super) fn hash(input: &str) -> String {
    B64.encode(Sha256::digest(input.as_bytes()))
}

fn decode(text: &str) -> Option<Value> {
    serde_json::from_slice(&B64.decode(text).ok()?).ok()
}

pub(super) fn check(proof: &str, method: &str, url: &str, token: Option<&str>) -> Option<Proof> {
    if proof.len() > 16384 {
        return None;
    }
    let (message, signature) = proof.rsplit_once('.')?;
    let (protected, payload) = message.split_once('.')?;
    let protected = decode(protected)?;
    let key = &protected["jwk"];
    if protected["typ"] != "dpop+jwt"
        || protected["alg"] != "ES256"
        || protected.get("crit").is_some()
        || key["kty"] != "EC"
        || key["crv"] != "P-256"
        || key.get("d").is_some()
    {
        return None;
    }
    let x = key["x"].as_str()?;
    let y = key["y"].as_str()?;
    let mut public = vec![4u8];
    for coord in [x, y] {
        let bytes = B64.decode(coord).ok()?;
        if bytes.len() != 32 {
            return None;
        }
        public.extend(bytes);
    }
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, public)
        .verify(message.as_bytes(), &B64.decode(signature).ok()?)
        .ok()?;
    let data = decode(payload)?;
    let mut url = url::Url::parse(url).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    if !data["htm"].as_str()?.eq_ignore_ascii_case(method) || data["htu"] != url.as_str() {
        return None;
    }
    if data["iat"]
        .as_i64()?
        .abs_diff(OffsetDateTime::now_utc().unix_timestamp())
        > 300
    {
        return None;
    }
    let jti = data["jti"].as_str()?.trim();
    if jti.is_empty() || jti.len() > 256 {
        return None;
    }
    if let Some(token) = token
        && data["ath"] != hash(token)
    {
        return None;
    }
    let thumbprint = hash(&format!(
        r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#
    ));
    let marker = hash(&format!("{thumbprint}:{jti}"));
    Some(Proof { thumbprint, marker })
}

impl Proof {
    pub(super) fn consume(&self, db: &rusqlite::Connection) -> anyhow::Result<()> {
        let now = OffsetDateTime::now_utc();
        let expires = now.unix_timestamp() + 605;
        db.execute(
            "DELETE FROM records WHERE namespace='proof' AND CAST(value AS INTEGER)<?",
            [now.unix_timestamp()],
        )?;
        let changed = db.execute(
            "INSERT OR IGNORE INTO records(namespace,key,value,updated) VALUES('proof',?,?,?)",
            (&self.marker, expires.to_string(), timestamp(now)),
        )?;
        anyhow::ensure!(changed == 1, "Proof already used");
        Ok(())
    }
}
