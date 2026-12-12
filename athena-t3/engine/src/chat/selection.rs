//! User-selected files get a private immutable attachment. The model sees a
//! version and digest, and cannot name a path, change the contents or read it.
use super::*;
use athena_core::engineering::ArtifactPin;

use crate::host::AttachmentType;

impl AttachmentType {
    /// Compact content reference for the user's message. The proof used
    /// for approval is still the complete immutable SHA-256 + version pair.
    pub fn reference(self, sha: &str) -> Result<String> {
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid("Invalid attachment digest."));
        }
        let kind = match self {
            Self::Csv => "CSV",
            Self::Step => "STEP",
        };
        Ok(format!("{kind}-{}", &sha[..24]))
    }
    fn name(self) -> &'static str {
        match self {
            Self::Csv => "observations.csv",
            Self::Step => "selected.step",
        }
    }
    pub(crate) fn media(self) -> &'static str {
        match self {
            Self::Csv => "text/csv",
            Self::Step => "model/step",
        }
    }
    fn limit(self) -> usize {
        match self {
            Self::Csv => athena_tooling::csv::MAX_INPUT,
            Self::Step => 4 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Selection {
    pub version: u64,
    pub sha256: String,
    #[serde(default)]
    pub media_type: AttachmentType,
}
impl Selection {
    pub(crate) fn lookup(
        &self,
        store: &DesktopStore,
        project: &str,
        session: &str,
    ) -> Result<Receipt> {
        if self.media_type != AttachmentType::Csv {
            return Err(invalid("Select a CSV for this operation."));
        }
        self.receipt(store, project, session)
    }
    pub(crate) fn receipt(
        &self,
        store: &DesktopStore,
        project: &str,
        session: &str,
    ) -> Result<Receipt> {
        let kind = self.media_type;
        let r = store.chat_attachment_receipt(
            project,
            session,
            kind.name(),
            self.version,
            &self.sha256,
        )?;
        if r.media_type != kind.media() || !(1..=kind.limit()).contains(&r.size) {
            return Err(invalid("Select the original file in this conversation."));
        }
        Ok(r)
    }
    pub(crate) fn pin(&self) -> ArtifactPin {
        ArtifactPin {
            name: self.media_type.name().into(),
            version: self.version,
            sha256: self.sha256.clone(),
        }
    }
}

pub(crate) fn attach(
    dir: &Path,
    thread: &str,
    bytes: Vec<u8>,
    sha: &str,
    kind: AttachmentType,
) -> Result<Receipt> {
    validate(kind, &bytes, sha)?;
    let store = open(&path(dir, thread))?;
    save(&store, kind, &bytes, sha)
}

pub(super) fn validate(kind: AttachmentType, bytes: &[u8], sha: &str) -> Result<()> {
    if !(1..=kind.limit()).contains(&bytes.len())
        || bytes.contains(&0)
        || format!("{:x}", Sha256::digest(bytes)) != sha
    {
        return Err(invalid("Select the unchanged CSV (1 MiB) or STEP (4 MiB)."));
    }
    match kind {
        AttachmentType::Csv if std::str::from_utf8(bytes).is_err() => {
            return Err(invalid("Select an original UTF-8 CSV."))
        }
        AttachmentType::Step
            if !bytes.starts_with(b"ISO-10303-21;")
                || !bytes.trim_ascii_end().ends_with(b"END-ISO-10303-21;") =>
        {
            return Err(invalid("Select a complete STEP Part 21 file."))
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn alias(store: &DesktopStore, reference: &str) -> Result<Option<Selection>> {
    let Some(("CSV" | "STEP", digest)) = reference.split_once('-') else {
        return Err(invalid("Expected a CSV or STEP reference."));
    };
    if digest.len() != 24 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("Invalid file reference."));
    }
    let Some((_, data)) =
        store.latest_publication(PROJECT, &format!("selection-{reference}.json"))?
    else {
        return Ok(None);
    };
    let selected: Selection =
        serde_json::from_slice(&data).map_err(|_| invalid("Invalid file reference."))?;
    if selected.media_type.reference(&selected.sha256)? != reference {
        return Err(invalid("Changed file reference."));
    }
    selected.receipt(store, PROJECT, SESSION)?;
    Ok(Some(selected))
}

pub(super) fn save(
    store: &DesktopStore,
    kind: AttachmentType,
    bytes: &[u8],
    sha: &str,
) -> Result<Receipt> {
    let reference = kind.reference(sha)?;
    if let Some(prior) = alias(store, &reference)? {
        if prior.sha256 != sha {
            return Err(invalid("Conflicting file reference."));
        }
        return prior.receipt(store, PROJECT, SESSION);
    }
    let receipt = persist(store, kind, bytes, sha)?;
    let pin = Selection {
        version: receipt.version,
        media_type: kind,
        sha256: sha.into(),
    };
    let encoded = serde_json::to_vec(&pin).map_err(|_| invalid("Invalid file reference."))?;
    store.publish_if_latest(
        PROJECT,
        Publication {
            name: &format!("selection-{reference}.json"),
            media_type: "application/json",
            bytes: &encoded,
        },
        0,
    )?;
    let saved =
        alias(store, &reference)?.ok_or_else(|| invalid("Missing attachment reference."))?;
    if saved.sha256 != sha {
        return Err(invalid("Conflicting file reference."));
    }
    saved.receipt(store, PROJECT, SESSION)
}

fn persist(store: &DesktopStore, kind: AttachmentType, bytes: &[u8], sha: &str) -> Result<Receipt> {
    let name = kind.name();
    if let Some((latest, _)) = store.latest_publication(PROJECT, name)? {
        if latest.sha256 == sha {
            return store.chat_attachment_receipt(PROJECT, SESSION, name, latest.version, sha);
        }
    }
    store.publish_chat_attachment(
        PROJECT,
        SESSION,
        Publication {
            name,
            media_type: kind.media(),
            bytes,
        },
    )
}

pub(super) fn resolve_signal(store: &DesktopStore, input: &Value) -> Result<Value> {
    let mut resolved = input.clone();
    if let Some(source) = resolved
        .as_object_mut()
        .and_then(|obj| obj.remove("source"))
    {
        if input.get("csv").is_some() {
            return Err(invalid("Select one CSV source."));
        }
        let selected: Selection = read(&source)?;
        let pin = selected.lookup(store, PROJECT, SESSION)?;
        let (saved, bytes) = store.publication(PROJECT, &pin.name, pin.version)?;
        if saved != pin {
            return Err(invalid("Attachment edition mismatch."));
        }
        resolved["csv"] =
            Value::String(String::from_utf8(bytes).map_err(|_| invalid("Expected UTF-8 CSV."))?);
    } else if input["csv"].as_str().is_some_and(|v| v.len() > 32768) {
        return Err(invalid("Inline CSV is limited to 32 KiB. Select a file in the results panel for larger inputs."));
    }
    Ok(resolved)
}
