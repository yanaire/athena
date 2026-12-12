//! A relay bootstrap is bound to a DPoP public-key thumbprint. Waiting
//! clients can retry without creating more approval requests.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::Mac;

pub(super) const CLOUD: &str = "cloud-connect";
pub(super) const PENDING: &str = "connect_approval_pending";
pub(super) fn trust(book: &mut Book, proof: &Proof, client: &Value) {
    let key = &proof.thumbprint;
    let device=book.devices.entry(key.clone()).or_insert_with(||json!({
        "verificationCode":access::device_code(key),"proofKeyThumbprint":key,"approvedAt":crate::now()
    }));
    device["client"] = client.clone();
}
impl Auth {
    pub(crate) fn issue_connect(
        &self,
        host: &Host,
        key: &str,
        approval: bool,
    ) -> Result<(String, OffsetDateTime)> {
        crate::policy::require("connect")?;
        ensure!(
            URL_SAFE_NO_PAD
                .decode(key)
                .is_ok_and(|bytes| bytes.len() == 32),
            "Invalid device proof key"
        );
        let signing = crate::vault::mac(host, "connect-credential", "v1", "")?;
        let token = |id: &str| -> String {
            let mut mac = signing.clone();
            mac.update(id.as_bytes());
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        };
        self.change(&host.database, None, |book| {
            let must_wait = approval && !book.devices.contains_key(key);
            if must_wait
                && let Some(grant) = book
                    .grants
                    .values()
                    .find(|g| g.subject == CLOUD && g.proof.as_deref() == Some(key) && g.waiting)
            {
                return Ok((token(&grant.id), grant.expires));
            }
            ensure!(book.grants.len() < 128, "Too many pending pairing requests");
            let now = OffsetDateTime::now_utc();
            let expires = now + Duration::minutes(if must_wait { 10 } else { 2 });
            let id = id();
            let raw = token(&id);
            book.grants.insert(
                access::grant_key(&raw),
                Grant {
                    id,
                    subject: CLOUD.into(),
                    label: Some("T3 Connect".into()),
                    permissions: STANDARD.iter().map(|v| v.to_string()).collect(),
                    created: now,
                    expires,
                    proof: Some(key.into()),
                    waiting: must_wait,
                    client: None,
                },
            );
            Ok((raw, expires))
        })
    }
    pub(crate) fn revoke_connect(&self, host: &Host) -> Result<()> {
        self.change(&host.database, None, |book| {
            book.devices.clear();
            book.grants.retain(|_, g| g.subject != CLOUD);
            book.sessions.retain(|_, s| s.subject != CLOUD);
            Ok(())
        })
    }
}
