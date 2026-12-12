//! Profile-local secrets. Plaintext is never included in task documents,
//! command receipts or backups of the SQLite file. The OS file permissions
//! protect a separate key. Losing it makes existing entries unreadable.
use crate::{Host, db::records, required};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    AeadCore, ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, OsRng, Payload},
};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, io::Write};
const VAULT: &str = "vault";

fn cipher(host: &Host, db: &Connection) -> Result<ChaCha20Poly1305> {
    let file = host.state.join("master.key");
    if !file.try_exists()? {
        ensure!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM records WHERE namespace=?)",
                [VAULT],
                |r| r.get::<_, bool>(0)
            )?,
            "Profile key is missing. Restore the original key."
        );
        let mut temp = tempfile::NamedTempFile::new_in(&host.state)?;
        temp.write_all(&ChaCha20Poly1305::generate_key(&mut OsRng))?;
        temp.as_file().sync_all()?;
        if let Err(e) = temp.persist_noclobber(&file)
            && e.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.error.into());
        }
    }
    let meta = fs::symlink_metadata(&file)?;
    ensure!(meta.is_file() && meta.len() == 32, "Invalid profile key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.mode() & 0o077 == 0, "Profile key must be private");
    }
    ChaCha20Poly1305::new_from_slice(&fs::read(file)?).map_err(|_| anyhow!("Invalid profile key"))
}

pub(crate) fn set(host: &Host, db: &Connection, name: &str, text: &str) -> Result<()> {
    let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
    let data = cipher(host, db)?
        .encrypt(
            &nonce,
            Payload {
                msg: text.as_bytes(),
                aad: name.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("Unable to seal secret"))?;
    records::put(
        db,
        VAULT,
        name,
        &json!({"nonce":STANDARD.encode(nonce),"data":STANDARD.encode(data)}),
    )
}

pub(crate) fn get(host: &Host, db: &Connection, name: &str) -> Result<Option<String>> {
    let Some(record) = records::read(db, VAULT, name)? else {
        return Ok(None);
    };
    let nonce = STANDARD.decode(required(&record, "nonce")?)?;
    let data = STANDARD.decode(required(&record, "data")?)?;
    ensure!(nonce.len() == 12, "Invalid secret record");
    let msg = cipher(host, db)?
        .decrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &data,
                aad: name.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("Secret record authentication failed"))?;
    Ok(Some(
        String::from_utf8(msg).context("Invalid secret record")?,
    ))
}
pub(crate) fn remove(db: &Connection, name: &str) -> Result<()> {
    records::delete(db, VAULT, name)?;
    Ok(())
}

/// Independent server signing keys for disjoint audiences. A missing key
/// is provisioned once, inside the same transaction that checks it.
pub(crate) fn mac(
    host: &Host,
    slot: &str,
    tag: &str,
    payload: &str,
) -> Result<hmac::Hmac<sha2::Sha256>> {
    use hmac::Mac;
    let current = host.database.read(|db| get(host, db, slot))?;
    let key = if let Some(value) = current {
        value
    } else {
        host.database.edit_records(|db| {
            if let Some(v) = get(host, db, slot)? {
                return Ok(v);
            }
            let key = crate::auth::secret();
            set(host, db, slot, &key)?;
            Ok(key)
        })?
    };
    let mut mac = <hmac::Hmac<sha2::Sha256> as hmac::Mac>::new_from_slice(key.as_bytes())?;
    mac.update(tag.as_bytes());
    mac.update(&[0]);
    mac.update(payload.as_bytes());
    Ok(mac)
}
