//! Version 1 of the project.athena research interchange format.
#![forbid(unsafe_code)]

use athena_core::v040::{
    ArtifactRef, ExecutionReceipt, KernelRef, ProvenanceRef, ReproductionManifest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"ATHENA1\0";
const VERSION: u16 = 1;
const HEADER: usize = 26;
const MANIFEST_CAP: usize = 1024 * 1024;
const MANIFEST_FILE: &str = "manifest.json";
const STAGING: &str = ".athena-import-staging-";

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[derive(Clone, Copy, Debug)]
pub struct BundleLimits {
    pub max_entries: u32,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub max_expansion_ratio: u32,
}

impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            max_entries: 4096,
            max_entry_bytes: 16 << 20,
            max_total_bytes: 256 << 20,
            max_expansion_ratio: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum DatasetInclusionPolicy {
    RedistributableEmbed,
    /// Public acquisition instructions or a public locator, never source data.
    NonRedistributableDigestRef {
        acquisition: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EntryKind {
    Dataset {
        license: String,
        policy: DatasetInclusionPolicy,
    },
    Artifact {
        deterministic: bool,
    },
    Notebook,
    Manuscript,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundleEntry {
    pub artifact: ArtifactRef,
    pub recorded_at: String,
    pub kind: EntryKind,
}

impl BundleEntry {
    fn external(&self) -> bool {
        matches!(
            &self.kind,
            EntryKind::Dataset {
                policy: DatasetInclusionPolicy::NonRedistributableDigestRef { .. },
                ..
            }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceEdge {
    pub from: ProvenanceRef,
    pub to: ProvenanceRef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundleManifest {
    pub reproduction: ReproductionManifest,
    pub project_metadata: BTreeMap<String, String>,
    pub kernels: Vec<KernelRef>,
    pub packages: BTreeMap<String, String>,
    pub seeds: BTreeMap<String, u64>,
    pub parameters: BTreeMap<String, Value>,
    pub expected_metrics: BTreeMap<String, f64>,
    pub receipts: Vec<ExecutionReceipt>,
    pub provenance: Vec<ProvenanceEdge>,
    /// Portable relative path to version record, including digest-only records.
    pub entries: BTreeMap<String, BundleEntry>,
}

#[derive(Clone, Debug)]
pub struct ImportPreview {
    /// SHA-256 of the complete file, including its seal.
    pub bundle_sha256: String,
    pub total_uncompressed_bytes: u64,
    pub embedded_count: usize,
    pub notebook_count: usize,
    pub manuscript_versions: usize,
    pub artifact_versions: usize,
    pub licenses: BTreeSet<String>,
    /// Paths index the full pinned records in `manifest.entries`.
    pub external_datasets: Vec<String>,
    pub manifest: BundleManifest,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportApproval {
    pub bundle_sha256: String,
}

// A portable filename subset also excludes alternate streams, reserved devices,
// short-name aliases and ambiguous trailing dots/spaces on Windows.
fn component_ok(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn check_paths(entries: &BTreeMap<String, BundleEntry>) -> io::Result<()> {
    let mut names = BTreeMap::from([(MANIFEST_FILE.to_owned(), (MANIFEST_FILE, true))]);
    for path in entries.keys() {
        if path.len() > 1024 || !path.split('/').all(component_ok) {
            return Err(invalid("Unsafe bundle path"));
        }
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            let prefix = &path[..end];
            let is_file = end == path.len();
            if let Some((other, file)) =
                names.insert(prefix.to_ascii_lowercase(), (prefix, is_file))
            {
                if other != prefix || file || is_file {
                    return Err(invalid("Conflicting bundle paths"));
                }
            }
        }
    }
    Ok(())
}

fn check_text(text: &str) -> io::Result<()> {
    let lower = text.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        concat!("sk", "-"),
        concat!("ghp", "_"),
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "aiza",
        "xoxb-",
        "xoxp-",
        "ya29.",
        concat!("private ", "key-----"),
        "putty-user-key-file-",
        "ssh-rsa ",
        "ssh-ed25519 ",
        "ecdsa-sha2-",
        "sshpass",
        "ssh_auth_sock",
        "ssh_password",
        "id_rsa",
        "id_ed25519",
        "identityfile ",
        "ssh_private",
        "ssh-private",
        "oauth_token",
        "oauthtoken",
        "oauth2_token",
        "access_token",
        "accesstoken",
        "refresh_token",
        "refreshtoken",
        "client_secret",
        "clientsecret",
        "aws_secret_access_key",
        "aws_session_token",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "password",
    ];
    let credential_uri = lower.match_indices("://").any(|(i, _)| {
        lower[i + 3..]
            .split(|c: char| c.is_whitespace() || "/?#\"'".contains(c))
            .next()
            .is_some_and(|s| s.contains('@'))
    });
    if ["AKIA", "ASIA", "eyJ"]
        .iter()
        .any(|prefix| text.contains(prefix))
        || MARKERS.iter().any(|needle| lower.contains(needle))
        || lower.match_indices("bearer").any(|(i, _)| {
            lower
                .as_bytes()
                .get(i + 6)
                .is_some_and(u8::is_ascii_whitespace)
        })
        || matches!(lower.trim(), "token" | "authorization" | "secret")
        || [
            "token=",
            "token:",
            "token =",
            "token :",
            "authorization:",
            "oauth ",
            "basic ",
        ]
        .iter()
        .any(|s| lower.contains(s))
        || credential_uri
    {
        return Err(invalid("Credential marker in bundle content"));
    }
    Ok(())
}

fn check_value(value: &Value, project: &str) -> io::Result<()> {
    match value {
        Value::Object(fields) => {
            for (key, child) in fields {
                check_text(key)?;
                if matches!(key.as_str(), "projectId" | "project_id")
                    && child.as_str() != Some(project)
                {
                    return Err(invalid("Cross-project reference"));
                }
                check_value(child, project)?;
            }
        }
        Value::Array(items) => {
            for child in items {
                check_value(child, project)?;
            }
        }
        Value::String(s) => check_text(s)?,
        _ => (),
    }
    Ok(())
}

fn canonical_manifest(manifest: &BundleManifest) -> io::Result<Vec<u8>> {
    let mut value = serde_json::to_value(manifest)?;
    check_value(&value, &manifest.reproduction.project_id)?;
    value.sort_all_objects();
    let bytes = serde_json::to_vec(&value)?;
    if bytes.len() > MANIFEST_CAP {
        return Err(invalid("Manifest exceeds size limit"));
    }
    Ok(bytes)
}

fn validate_manifest(m: &BundleManifest, caps: BundleLimits) -> io::Result<u64> {
    let core = &m.reproduction;
    core.validate().map_err(io::Error::other)?;
    if core.schema_version != VERSION || !component_ok(&core.project_id) {
        return Err(invalid(
            "Unsupported manifest version or project identifier",
        ));
    }
    if m.entries.len() > caps.max_entries as usize || caps.max_expansion_ratio < 1 {
        return Err(invalid("Entry count or expansion ratio exceeds limit"));
    }
    check_paths(&m.entries)?;
    for k in &m.kernels {
        k.validate().map_err(io::Error::other)?;
    }
    if m.expected_metrics
        .iter()
        .any(|(k, v)| k.trim().is_empty() || !v.is_finite())
    {
        return Err(invalid("Invalid expected metric"));
    }
    let mut receipts: BTreeSet<_> = core.execution_receipts.iter().collect();
    if receipts.len() != core.execution_receipts.len() {
        return Err(invalid("Duplicate receipt ID"));
    }
    for r in &m.receipts {
        r.validate().map_err(io::Error::other)?;
        if r.project_id != core.project_id || !receipts.remove(&r.receipt_id) {
            return Err(invalid("Unmatched receipt"));
        }
    }
    if !receipts.is_empty() {
        return Err(invalid("Missing receipt"));
    }
    for edge in &m.provenance {
        for node in [&edge.from, &edge.to] {
            node.validate().map_err(io::Error::other)?;
            if node.project_id != core.project_id {
                return Err(invalid("Cross-project provenance"));
            }
        }
    }

    let mut pins = BTreeMap::new();
    for (dataset, refs) in [
        (false, &core.artifact_digests),
        (true, &core.dataset_digests),
    ] {
        for pin in refs {
            if pins
                .insert((dataset, &pin.artifact_id, pin.version), pin)
                .is_some()
            {
                return Err(invalid("Duplicate version pin"));
            }
        }
    }
    let mut restricted = BTreeSet::new();
    let mut total = 0u64;
    for e in m.entries.values() {
        let a = &e.artifact;
        let dataset = matches!(e.kind, EntryKind::Dataset { .. });
        if e.recorded_at.trim().is_empty()
            || pins.remove(&(dataset, &a.artifact_id, a.version)) != Some(a)
        {
            return Err(invalid(
                "Version record does not match reproduction manifest",
            ));
        }
        if let EntryKind::Dataset { license, policy } = &e.kind {
            if license.trim().is_empty() {
                return Err(invalid("Dataset license required"));
            }
            if let DatasetInclusionPolicy::NonRedistributableDigestRef { acquisition } = policy {
                if acquisition.trim().is_empty()
                    || acquisition.len() > 2048
                    || acquisition
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("data:")
                {
                    return Err(invalid("Expected public dataset acquisition instructions"));
                }
                restricted.insert(&a.sha256);
                continue;
            }
        }
        total = total
            .checked_add(a.size_bytes)
            .ok_or_else(|| invalid("Payload size overflow"))?;
        if a.size_bytes > caps.max_entry_bytes || total > caps.max_total_bytes {
            return Err(invalid("Payload exceeds size limit"));
        }
    }
    if !pins.is_empty() {
        return Err(invalid("Missing version record"));
    }
    if m.entries
        .values()
        .any(|e| !e.external() && restricted.contains(&e.artifact.sha256))
    {
        return Err(invalid("Restricted dataset also listed for embedding"));
    }
    Ok(total)
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(unix)]
fn directory_flags() -> rustix::fs::OFlags {
    use rustix::fs::OFlags;
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

// Walk one component per syscall. NOFOLLOW on an absolute multi-component
// pathname would protect only the last component.
#[cfg(unix)]
pub(crate) fn directory_handle(path: &Path) -> io::Result<File> {
    use rustix::fs::{open, openat, Mode};
    use std::path::Component;
    let flags = directory_flags();
    let mut dir = open(
        if path.is_absolute() { "/" } else { "." },
        flags,
        Mode::empty(),
    )?;
    for part in path.components() {
        match part {
            Component::Normal(name) => dir = openat(&dir, name, flags, Mode::empty())?,
            Component::RootDir | Component::CurDir => (),
            _ => return Err(invalid("Unsafe directory component")),
        }
    }
    Ok(dir.into())
}

pub fn regular_file(path: &Path) -> io::Result<File> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Missing file parent"))?;
    #[cfg(unix)]
    let file: File = {
        use rustix::fs::{openat, Mode, OFlags};
        let name = path
            .file_name()
            .ok_or_else(|| invalid("Missing file name"))?;
        openat(
            directory_handle(parent)?,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )?
        .into()
    };
    #[cfg(not(unix))]
    let file = {
        for ancestor in std::path::absolute(parent)?.ancestors() {
            real_directory(ancestor)?;
        }
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        options.open(path)?
    };
    let metadata = file.metadata()?;
    if link_like(&metadata) || !metadata.is_file() {
        return Err(invalid("Expected regular file"));
    }
    Ok(file)
}

fn digest_file(path: &Path, expected_size: u64) -> io::Result<String> {
    let f = regular_file(path)?;
    if f.metadata()?.len() != expected_size {
        return Err(invalid("File size mismatch"));
    }
    let mut hash = Sha256::new();
    let copied = io::copy(&mut f.take(expected_size.saturating_add(1)), &mut hash)?;
    if copied != expected_size {
        return Err(invalid("File size changed"));
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub fn verify_external_dataset(entry: &BundleEntry, local_copy: &Path) -> io::Result<()> {
    entry.artifact.validate().map_err(io::Error::other)?;
    if !entry.external()
        || digest_file(local_copy, entry.artifact.size_bytes)? != entry.artifact.sha256
    {
        return Err(invalid("External dataset verification failed"));
    }
    Ok(())
}

fn read_exact_bytes(file: &mut File, len: u64) -> io::Result<Vec<u8>> {
    let len = usize::try_from(len).map_err(|_| invalid("Length exceeds address space"))?;
    let mut buf = vec![0; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn check_payload(bytes: &[u8], path: &str, e: &BundleEntry) -> io::Result<()> {
    if sha(bytes) != e.artifact.sha256 {
        return Err(invalid("Payload digest mismatch"));
    }
    // Scan raw bytes even for binary entries. A media type cannot opt out.
    let text = String::from_utf8_lossy(bytes);
    check_text(&text)?;
    let media = e
        .artifact
        .media_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let name = path.to_ascii_lowercase();
    let json = matches!(e.kind, EntryKind::Notebook)
        || media.ends_with("/json")
        || media.ends_with("+json")
        || name.ends_with(".ipynb")
        || name.ends_with(".json");
    let text_entry = json
        || media.starts_with("text/")
        || [".txt", ".md", ".tex", ".csv", ".py", ".rs"]
            .iter()
            .any(|ext| name.ends_with(ext));
    if text_entry && (std::str::from_utf8(bytes).is_err() || bytes.contains(&0)) {
        return Err(invalid("Expected UTF-8 text entry"));
    }
    let first = bytes.iter().copied().find(|b| !b.is_ascii_whitespace());
    if matches!(e.kind, EntryKind::Notebook) && first != Some(b'{') {
        return Err(invalid("Expected a notebook JSON object"));
    }
    // Also inspect JSON objects/arrays transported as generic binary or plain text.
    if json
        || (matches!(first, Some(b'{' | b'['))
            && serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_ok())
    {
        inspect_json(bytes, &e.artifact.project_id)?;
    }
    Ok(())
}

// Visit every decoded key/value, including repeated keys, without building a
// second in-memory notebook tree. serde_json also bounds the nesting depth.
fn inspect_json(bytes: &[u8], project: &str) -> io::Result<()> {
    use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
    #[derive(Clone, Copy)]
    struct Inspect<'a>(&'a str);
    impl<'de> DeserializeSeed<'de> for Inspect<'_> {
        type Value = ();
        fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Inspect<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("project JSON")
        }
        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E: de::Error>(self, s: &str) -> Result<(), E> {
            check_text(s).map_err(E::custom)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
            while a.next_element_seed(self)?.is_some() {}
            Ok(())
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
            while let Some(key) = a.next_key::<String>()? {
                self.visit_str(&key)?;
                if matches!(key.as_str(), "projectId" | "project_id") {
                    if a.next_value::<String>()? != self.0 {
                        return Err(de::Error::custom("Cross-project reference"));
                    }
                } else {
                    a.next_value_seed(self)?;
                }
            }
            Ok(())
        }
    }
    let mut d = serde_json::Deserializer::from_slice(bytes);
    Inspect(project)
        .deserialize(&mut d)
        .and_then(|()| d.end())
        .map_err(|_| invalid("Invalid JSON, credential or foreign project in entry"))
}

fn header(count: u32, manifest_len: u32, total: u64) -> [u8; HEADER] {
    let mut b = [0; HEADER];
    b[..8].copy_from_slice(MAGIC);
    b[8..10].copy_from_slice(&VERSION.to_le_bytes());
    b[10..14].copy_from_slice(&count.to_le_bytes());
    b[14..18].copy_from_slice(&manifest_len.to_le_bytes());
    b[18..].copy_from_slice(&total.to_le_bytes());
    b
}

fn write_sealed(file: &mut impl Write, seal: &mut Sha256, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    seal.update(bytes);
    Ok(())
}

/// Verify every supplied source, then publish a new bundle without overwriting a file.
/// Sources must cover exactly the manifest paths, including digest-only local copies.
pub fn export_bundle(
    path: &Path,
    manifest: &BundleManifest,
    sources: &BTreeMap<String, PathBuf>,
) -> io::Result<()> {
    if !sources.keys().eq(manifest.entries.keys()) {
        return Err(invalid("Missing or extra bundle source"));
    }
    publish_bundle_file(path, |writer| {
        encode(manifest, writer, |name, e| {
            if e.external() {
                verify_external_dataset(e, &sources[name])?;
                return Ok(Vec::new());
            }
            let mut f = regular_file(&sources[name])?;
            if f.metadata()?.len() != e.artifact.size_bytes {
                return Err(invalid("Source size mismatch"));
            }
            read_exact_bytes(&mut f, e.artifact.size_bytes)
        })
    })
}

fn publish_bundle_file(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    sync_directory(parent)
}

fn encode<B: AsRef<[u8]>>(
    manifest: &BundleManifest,
    mut writer: impl Write,
    mut source: impl FnMut(&str, &BundleEntry) -> io::Result<B>,
) -> io::Result<()> {
    let total = validate_manifest(manifest, BundleLimits::default())?;
    let json = canonical_manifest(manifest)?;
    let mut seal = Sha256::new();
    write_sealed(
        &mut writer,
        &mut seal,
        &header(manifest.entries.len() as u32, json.len() as u32, total),
    )?;
    write_sealed(&mut writer, &mut seal, &json)?;
    for (name, entry) in &manifest.entries {
        let bytes = source(name, entry)?;
        if entry.external() {
            continue;
        }
        let bytes = bytes.as_ref();
        if bytes.len() as u64 != entry.artifact.size_bytes {
            return Err(invalid("Source size mismatch"));
        }
        check_payload(bytes, name, entry)?;
        write_sealed(
            &mut writer,
            &mut seal,
            &entry.artifact.size_bytes.to_le_bytes(),
        )?;
        write_sealed(&mut writer, &mut seal, bytes)?;
    }
    writer.write_all(&seal.finalize())
}

/// A bounded desktop snapshot. External datasets have already been verified by
/// the project blob registry and only their pinned references reach the encoder.
pub struct BundleSnapshot {
    pub manifest: BundleManifest,
    pub payloads: BTreeMap<String, Vec<u8>>,
}

impl BundleSnapshot {
    fn write(&self, writer: impl Write) -> io::Result<()> {
        if self.payloads.len() != embedded(&self.manifest).count() {
            return Err(invalid("Missing or extra embedded payload"));
        }
        encode(&self.manifest, writer, |name, e| {
            if e.external() {
                return Ok(&[][..]);
            }
            self.payloads
                .get(name)
                .map(Vec::as_slice)
                .ok_or_else(|| invalid("Missing embedded payload"))
        })
    }

    pub fn scan(&self) -> io::Result<()> {
        self.write(io::sink())
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        self.scan()?;
        publish_bundle_file(path, |w| self.write(w))
    }
}

fn embedded(manifest: &BundleManifest) -> impl Iterator<Item = (&String, &BundleEntry)> {
    manifest.entries.iter().filter(|(_, e)| !e.external())
}

fn read_entry(file: &mut File, e: &BundleEntry, caps: BundleLimits) -> io::Result<Vec<u8>> {
    let mut b = [0; 8];
    file.read_exact(&mut b)?;
    let stored = u64::from_le_bytes(b);
    let size = e.artifact.size_bytes;
    if size > caps.max_entry_bytes
        || size > stored.saturating_mul(caps.max_expansion_ratio.into())
        || size != stored
    {
        return Err(invalid("Invalid stored length or expansion ratio"));
    }
    read_exact_bytes(file, size)
}

fn inspect(file: &mut File, caps: BundleLimits) -> io::Result<(ImportPreview, u64)> {
    let mut h = [0; HEADER];
    file.read_exact(&mut h)?;
    if &h[..8] != MAGIC || h[8..10] != VERSION.to_le_bytes() {
        return Err(invalid("Unsupported research bundle"));
    }
    let count = u32::from_le_bytes(h[10..14].try_into().unwrap());
    let length = u32::from_le_bytes(h[14..18].try_into().unwrap());
    let total = u64::from_le_bytes(h[18..26].try_into().unwrap());
    let body = HEADER as u64 + u64::from(length);
    // The file has one eight-byte frame per embedded entry and a 32-byte seal.
    // Reject inconsistent lengths, including short files, before allocating JSON.
    let actual = file.metadata()?.len();
    let overhead = actual
        .checked_sub(body + 32)
        .and_then(|s| s.checked_sub(total));
    if count > caps.max_entries
        || length as usize > MANIFEST_CAP
        || total > caps.max_total_bytes
        || caps.max_expansion_ratio < 1
        || !overhead.is_some_and(|s| s <= u64::from(count) * 8 && s % 8 == 0)
    {
        return Err(invalid("Invalid or oversized bundle framing"));
    }
    let json = read_exact_bytes(file, length.into())?;
    let m: BundleManifest =
        serde_json::from_slice(&json).map_err(|_| invalid("Invalid bundle manifest"))?;
    if m.entries.len() != count as usize
        || validate_manifest(&m, caps)? != total
        || overhead != Some(embedded(&m).count() as u64 * 8)
        || canonical_manifest(&m)? != json
    {
        return Err(invalid(
            "Manifest disagrees with framing or canonical encoding",
        ));
    }
    let mut hash = Sha256::new();
    hash.update(h);
    hash.update(&json);
    for (name, e) in embedded(&m) {
        let bytes = read_entry(file, e, caps)?;
        check_payload(&bytes, name, e)?;
        hash.update(e.artifact.size_bytes.to_le_bytes());
        hash.update(&bytes);
    }
    let mut seal = [0; 32];
    file.read_exact(&mut seal)?;
    if seal != <[u8; 32]>::from(hash.clone().finalize()) || file.read(&mut [0])? != 0 {
        return Err(invalid("Invalid bundle seal or trailing data"));
    }
    hash.update(seal);
    let mut preview = ImportPreview {
        bundle_sha256: format!("{:x}", hash.finalize()),
        total_uncompressed_bytes: total,
        embedded_count: embedded(&m).count(),
        notebook_count: 0,
        manuscript_versions: 0,
        artifact_versions: 0,
        licenses: BTreeSet::new(),
        external_datasets: Vec::new(),
        manifest: m,
    };
    for (path, e) in &preview.manifest.entries {
        match &e.kind {
            EntryKind::Dataset { license, .. } => {
                preview.licenses.insert(license.clone());
                if e.external() {
                    preview.external_datasets.push(path.clone());
                }
            }
            EntryKind::Manuscript => preview.manuscript_versions += 1,
            EntryKind::Artifact { .. } => preview.artifact_versions += 1,
            EntryKind::Notebook => preview.notebook_count += 1,
        }
    }
    Ok((preview, body))
}

pub fn preview_bundle(bundle_path: &Path) -> io::Result<ImportPreview> {
    preview_bundle_with_limits(bundle_path, BundleLimits::default())
}

/// Callers may reduce the hard format limits for their workspace.
pub fn preview_bundle_with_limits(
    bundle_path: &Path,
    limits: BundleLimits,
) -> io::Result<ImportPreview> {
    let hard = BundleLimits::default();
    let caps = BundleLimits {
        max_entries: limits.max_entries.min(hard.max_entries),
        max_entry_bytes: limits.max_entry_bytes.min(hard.max_entry_bytes),
        max_total_bytes: limits.max_total_bytes.min(hard.max_total_bytes),
        max_expansion_ratio: limits.max_expansion_ratio.min(hard.max_expansion_ratio),
    };
    Ok(inspect(&mut regular_file(bundle_path)?, caps)?.0)
}

fn link_like(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}

fn real_directory(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if link_like(&m) || !m.is_dir() {
        return Err(invalid("Expected a real workspace directory"));
    }
    Ok(())
}

fn create_directory(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    match create_directory(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => real_directory(path),
        other => other,
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    directory_handle(path)?.sync_all()
}
#[cfg(not(unix))]
fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
struct WorkspaceLock(#[allow(dead_code)] File);

#[cfg(windows)]
struct WorkspaceLock {
    file: Option<File>,
    path: PathBuf,
}

#[cfg(windows)]
impl Drop for WorkspaceLock {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

// The directory itself is the lock identity on Unix; on Windows an exclusive
// sibling lock file enforces mutual exclusion across threads and processes and
// is released immediately by the OS if the process crashes.
#[cfg(unix)]
fn workspace_lock(path: &Path) -> io::Result<WorkspaceLock> {
    crate::files::private_directory(path, false, None).map_err(io::Error::other)?;
    let dir = directory_handle(path)?;
    dir.try_lock().map_err(io::Error::from)?;
    Ok(WorkspaceLock(dir))
}
#[cfg(windows)]
fn workspace_lock(path: &Path) -> io::Result<WorkspaceLock> {
    use std::os::windows::fs::OpenOptionsExt;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Expected a workspace below filesystem root"))?;
    let lock_path = parent.join(format!(
        ".athena-import-lock-{}.lock",
        sha(path.to_string_lossy().as_bytes())
    ));
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(&lock_path)?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(WorkspaceLock {
        file: Some(file),
        path: lock_path,
    })
}

fn walk_tree(root: &Path, mut visit: impl FnMut(&Path, bool) -> io::Result<()>) -> io::Result<()> {
    real_directory(root)?;
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let m = fs::symlink_metadata(&path)?;
            if link_like(&m) {
                return Err(invalid("Symlink inside workspace"));
            }
            visit(&path, m.is_dir())?;
            if m.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(())
}

struct Stage {
    path: PathBuf,
    remove_on_drop: bool,
}
impl Drop for Stage {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(unix)]
fn stage_file(stage: &File, path: &str, bytes: &[u8]) -> io::Result<()> {
    use rustix::fs::{mkdirat, openat, Mode, OFlags};
    let mut dir = stage.try_clone()?;
    let mut components = path.rsplitn(2, '/');
    let leaf = components
        .next()
        .ok_or_else(|| invalid("Missing staged filename"))?;
    if let Some(parent) = components.next() {
        for part in parent.split('/') {
            match mkdirat(&dir, part, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
            dir = openat(&dir, part, directory_flags(), Mode::empty())?.into();
        }
    }
    let mut file: File = openat(
        &dir,
        leaf,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    )?
    .into();
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn stage_file(stage: &Path, path: &str, bytes: &[u8]) -> io::Result<()> {
    real_directory(stage)?;
    let mut current = stage.to_owned();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        if parts.peek().is_some() {
            ensure_directory(&current)?;
        } else {
            let mut file = File::create_new(&current)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
    }
    Ok(())
}

fn verify_stage(stage: &Path, m: &BundleManifest, json: &[u8]) -> io::Result<()> {
    let mut expected =
        BTreeMap::from([(stage.join(MANIFEST_FILE), (json.len() as u64, sha(json)))]);
    for (path, e) in embedded(m) {
        expected.insert(
            stage.join(path),
            (e.artifact.size_bytes, e.artifact.sha256.clone()),
        );
    }
    let mut dirs = BTreeSet::new();
    for path in expected.keys() {
        dirs.extend(
            path.ancestors()
                .skip(1)
                .take_while(|p| p.starts_with(stage))
                .map(Path::to_owned),
        );
    }
    walk_tree(stage, |path, is_dir| {
        if is_dir {
            if !dirs.contains(path) {
                return Err(invalid("Unexpected staged directory"));
            }
        } else {
            let (size, digest) = expected
                .remove(path)
                .ok_or_else(|| invalid("Unexpected staged file"))?;
            if digest_file(path, size)? != digest {
                return Err(invalid("Staged file failed verification"));
            }
        }
        Ok(())
    })?;
    if !expected.is_empty() {
        return Err(invalid("Missing staged file"));
    }
    for dir in dirs.iter().rev() {
        sync_directory(dir)?;
    }
    Ok(())
}

fn rename_new(source: &Path, dest: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        let parent =
            |p: &Path| directory_handle(p.parent().ok_or_else(|| invalid("Missing parent"))?);
        renameat_with(
            parent(source)?,
            source.file_name().ok_or_else(|| invalid("Missing name"))?,
            parent(dest)?,
            dest.file_name().ok_or_else(|| invalid("Missing name"))?,
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fs::rename(source, dest)
}

pub fn import_bundle_atomic(
    bundle_path: &Path,
    target_workspace_dir: &Path,
    target_project_id: &str,
    approval: &ImportApproval,
) -> io::Result<PathBuf> {
    import_bundle_atomic_with_hook(
        bundle_path,
        target_workspace_dir,
        target_project_id,
        approval,
        |_| Ok(()),
    )
}

/// Invoke the hook after each embedded file is synced, with a one-based count.
/// Returning an error aborts the import before publication.
pub fn import_bundle_atomic_with_hook(
    bundle_path: &Path,
    target_workspace_dir: &Path,
    target_project_id: &str,
    approval: &ImportApproval,
    mut hook: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let caps = BundleLimits::default();
    let mut file = regular_file(bundle_path)?;
    let (preview, offset) = inspect(&mut file, caps)?;
    let m = &preview.manifest;
    if preview.bundle_sha256 != approval.bundle_sha256
        || m.reproduction.project_id != target_project_id
    {
        return Err(invalid("Approval digest or target project mismatch"));
    }
    let root = std::path::absolute(target_workspace_dir)?;
    if root
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(invalid("Unsafe workspace path"));
    }
    let parent = root
        .parent()
        .ok_or_else(|| invalid("Expected a workspace below filesystem root"))?;
    for p in parent.ancestors() {
        real_directory(p)?;
    }
    ensure_directory(&root)?;
    let _lock = workspace_lock(&root)?;
    walk_tree(&root, |_, _| Ok(()))?;
    let dest = root.join(target_project_id);
    let ensure_fresh = || match fs::symlink_metadata(&dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Project already exists",
        )),
        Err(e) => Err(e),
    };
    ensure_fresh()?;
    // Reserved per-project name permits recovery even if a different approved
    // bundle is used on retry. Only this workspace lock holder can recover it.
    let stage = root.join(format!("{STAGING}{}", sha(target_project_id.as_bytes())));
    match fs::symlink_metadata(&stage) {
        Ok(m) if m.is_dir() && !link_like(&m) => fs::remove_dir_all(&stage)?,
        Ok(_) => return Err(invalid("Invalid staging directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    create_directory(&stage)?;
    let mut stage = Stage {
        path: stage,
        remove_on_drop: true,
    };
    let json = canonical_manifest(m)?;
    #[cfg(unix)]
    let stage_directory = directory_handle(&stage.path)?;
    #[cfg(unix)]
    let anchor = &stage_directory;
    #[cfg(not(unix))]
    let anchor = stage.path.as_path();
    stage_file(anchor, MANIFEST_FILE, &json)?;
    file.seek(SeekFrom::Start(offset))?;
    for (i, (name, e)) in embedded(m).enumerate() {
        let bytes = read_entry(&mut file, e, caps)?;
        if sha(&bytes) != e.artifact.sha256 {
            return Err(invalid("Bundle changed since approval"));
        }
        stage_file(anchor, name, &bytes)?;
        hook(i + 1)?;
    }
    walk_tree(&root, |_, _| Ok(()))?;
    verify_stage(&stage.path, m, &json)?;
    ensure_fresh()?;
    sync_directory(parent)?;
    rename_new(&stage.path, &dest)?;
    stage.remove_on_drop = false;
    sync_directory(&root)?;
    Ok(dest)
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NumericalTolerance {
    pub absolute: f64,
    pub relative: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AuditCheck<T> {
    pub expected: T,
    pub actual: Option<T>,
    pub passed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReproductionAudit {
    pub passed: bool,
    pub metrics: BTreeMap<String, AuditCheck<f64>>,
    /// Keyed by the version-specific bundle path.
    pub artifacts: BTreeMap<String, AuditCheck<String>>,
}

pub fn verify_reproduction(
    manifest: &BundleManifest,
    metrics: &BTreeMap<String, f64>,
    outputs: &BTreeMap<String, Vec<u8>>,
    tolerance: NumericalTolerance,
) -> io::Result<ReproductionAudit> {
    let digests = outputs
        .iter()
        .map(|(path, bytes)| (path.clone(), sha(bytes)))
        .collect();
    verify_reproduction_digests(manifest, metrics, &digests, tolerance)
}

pub fn verify_reproduction_digests(
    manifest: &BundleManifest,
    metrics: &BTreeMap<String, f64>,
    output_digests: &BTreeMap<String, String>,
    tolerance: NumericalTolerance,
) -> io::Result<ReproductionAudit> {
    validate_manifest(manifest, BundleLimits::default())?;
    if [tolerance.absolute, tolerance.relative]
        .iter()
        .any(|v| !v.is_finite() || *v < 0.0)
    {
        return Err(invalid("Expected finite nonnegative tolerances"));
    }
    let mut audit = ReproductionAudit {
        passed: false,
        metrics: BTreeMap::new(),
        artifacts: BTreeMap::new(),
    };
    for (name, &expected) in &manifest.expected_metrics {
        let actual = metrics.get(name).copied();
        let passed = actual.is_some_and(|v| {
            if !v.is_finite() {
                return false;
            }
            let delta = (v - expected).abs();
            let scale = v.abs().max(expected.abs());
            // Scaling before subtracting also handles opposite finite extrema.
            delta <= tolerance.absolute
                || (scale > 0.0
                    && tolerance.relative > 0.0
                    && (if delta.is_finite() {
                        delta / scale
                    } else {
                        (v / scale - expected / scale).abs()
                    }) <= tolerance.relative)
        });
        audit.metrics.insert(
            name.clone(),
            AuditCheck {
                expected,
                actual,
                passed,
            },
        );
    }
    for (path, e) in embedded(manifest) {
        if matches!(
            e.kind,
            EntryKind::Artifact {
                deterministic: true
            }
        ) {
            let expected = e.artifact.sha256.clone();
            let actual = output_digests.get(path).cloned();
            let passed = actual.as_ref() == Some(&expected);
            audit.artifacts.insert(
                path.clone(),
                AuditCheck {
                    expected,
                    actual,
                    passed,
                },
            );
        }
    }
    audit.passed = !(audit.metrics.is_empty() && audit.artifacts.is_empty())
        && audit.metrics.values().all(|c| c.passed)
        && audit.artifacts.values().all(|c| c.passed);
    Ok(audit)
}

// Filesystem publication precedes the SQLite commit. The private intent and
// approved digest allow a retry in that gap without replacing a destination.
use crate::{files, publication, sql_error, DesktopStore};
use athena_core::EngineError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

fn bundle_error(e: impl std::fmt::Display) -> EngineError {
    EngineError::new("invalid_bundle", e.to_string())
}

fn conflict() -> EngineError {
    EngineError::new(
        "bundle_conflict",
        "A project with this identity already exists.",
    )
}

fn scope_id(id: &str) -> crate::Result<()> {
    if id.len() > 64 || !component_ok(id) || id.contains('.') {
        return Err(bundle_error("Invalid desktop project identifier"));
    }
    Ok(())
}

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = regular_file(path)?;
    let size = file.metadata()?.len();
    if size > limit {
        return Err(invalid("File exceeds size limit"));
    }
    let mut bytes = Vec::new();
    file.take(size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(invalid("File size changed"));
    }
    Ok(bytes)
}

struct ImportLocation {
    root: PathBuf,
    pending: PathBuf,
    destination: PathBuf,
}

impl ImportLocation {
    fn resumed(&self, digest: &str) -> io::Result<bool> {
        let intent = self.pending.join("approval");
        if !present(&intent)? || present(&self.pending.join("tree"))? {
            return Ok(false);
        }
        Ok(read_bounded(&intent, 64)? == digest.as_bytes()
            && read_bounded(&self.destination.join("bundles/import.sha256"), 64)?
                == digest.as_bytes())
    }
}

impl DesktopStore {
    fn bundle_location(&self, project: &str) -> crate::Result<ImportLocation> {
        scope_id(project)?;
        let root = self.journal().path.with_extension("v040");
        Ok(ImportLocation {
            pending: root.join(format!(".bundle-import-{}", sha(project.as_bytes()))),
            destination: root.join(project),
            root,
        })
    }

    /// Inspect an optional feature namespace without initializing it.
    pub fn bundle_source_dir(
        &self,
        project: &str,
        namespace: &str,
    ) -> crate::Result<Option<PathBuf>> {
        self.require_project(project)?;
        scope_id(namespace)?;
        let target = self.bundle_location(project)?.destination.join(namespace);
        if !present(&target).map_err(bundle_error)? {
            return Ok(None);
        }
        self.v040_project_dir(project, namespace).map(Some)
    }

    pub fn bundle_export_dir(&self, project: &str) -> crate::Result<PathBuf> {
        self.require_project(project)?;
        let loc = self.bundle_location(project)?;
        for dir in [
            &loc.root,
            &loc.destination,
            &loc.destination.join("bundles"),
        ] {
            files::private_directory(dir, true, self.journal().windows_acl_helper.as_deref())?;
        }
        self.v040_project_dir(project, "bundles")
    }

    pub fn bundle_conflict(&self, preview: &ImportPreview) -> crate::Result<bool> {
        let project = &preview.manifest.reproduction.project_id;
        let loc = self.bundle_location(project)?;
        let registered = self.selection()?.projects.iter().any(|p| p.id == *project);
        Ok(registered
            || (present(&loc.destination).map_err(bundle_error)?
                && !loc.resumed(&preview.bundle_sha256).map_err(bundle_error)?))
    }

    pub fn imported_bundle_manifest(&self, project: &str) -> crate::Result<Option<BundleManifest>> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        let exists: bool = state.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='desktop_bundle_imports')", [], |r| r.get(0)).map_err(sql_error)?;
        if !exists {
            return Ok(None);
        }
        let bytes: Option<Vec<u8>> = state
            .db
            .query_row(
                "SELECT manifest FROM desktop_bundle_imports WHERE project=?1",
                [project],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql_error)?;
        bytes
            .map(|b| {
                serde_json::from_slice(&b).map_err(|_| bundle_error("Invalid stored manifest"))
            })
            .transpose()
    }

    /// Register the project and all immutable publication versions in one
    /// transaction. Callbacks must not access the store while it is locked.
    pub fn import_desktop_bundle(
        &self,
        active: &str,
        target: &str,
        path: &Path,
        approval: &ImportApproval,
        notebook_name: impl Fn(&BundleEntry, &[u8]) -> crate::Result<Option<String>>,
        before_commit: impl FnOnce() -> crate::Result<()>,
    ) -> crate::Result<BundleManifest> {
        let preview = preview_bundle(path).map_err(bundle_error)?;
        let m = &preview.manifest;
        if preview.bundle_sha256 != approval.bundle_sha256 || m.reproduction.project_id != target {
            return Err(EngineError::new(
                "bundle_approval",
                "Approval digest or target project mismatch.",
            ));
        }
        let loc = self.bundle_location(target)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let selected: Option<String> = tx
            .query_row(
                "SELECT project FROM desktop_selection WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if selected.as_deref() != Some(active) {
            return Err(bundle_error("Active project changed"));
        }
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM desktop_projects WHERE id=?1)",
                [target],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if exists {
            return Err(conflict());
        }
        let title = crate::desktop::checked_name(
            m.project_metadata
                .get("title")
                .map_or(target, String::as_str),
        )?;
        let json = canonical_manifest(m).map_err(bundle_error)?;
        files::private_directory(
            &loc.root,
            true,
            self.journal().windows_acl_helper.as_deref(),
        )?;
        let resumed = present(&loc.destination).map_err(bundle_error)?;
        if resumed && !loc.resumed(&preview.bundle_sha256).map_err(bundle_error)? {
            return Err(conflict());
        }

        let tree = loc.pending.join("tree");
        let project = if resumed { &loc.destination } else { &tree };
        let bundles = project.join("bundles");
        let archives = bundles.join("imported");
        let archive = archives.join(target);
        let mut stage = Stage {
            path: loc.pending.clone(),
            remove_on_drop: false,
        };
        if resumed {
            verify_stage(&archive, m, &json).map_err(bundle_error)?;
        } else {
            if present(&loc.pending).map_err(bundle_error)? {
                real_directory(&loc.pending).map_err(bundle_error)?;
                fs::remove_dir_all(&loc.pending).map_err(bundle_error)?;
            }
            create_directory(&loc.pending).map_err(bundle_error)?;
            stage.remove_on_drop = true;
            for dir in [&tree, &bundles] {
                create_directory(dir).map_err(bundle_error)?;
            }
            import_bundle_atomic(path, &archives, target, approval).map_err(bundle_error)?;
        }
        tx.execute(
            "INSERT INTO desktop_projects(id,name) VALUES(?1,?2)",
            params![target, title],
        )
        .map_err(sql_error)?;
        tx.execute_batch(publication::SCHEMA).map_err(sql_error)?;
        for (name, e) in embedded(m) {
            let a = &e.artifact;
            let bytes = read_bounded(&archive.join(name), a.size_bytes).map_err(bundle_error)?;
            check_payload(&bytes, name, e).map_err(bundle_error)?;
            match e.kind {
                EntryKind::Artifact { .. } | EntryKind::Manuscript => {
                    publication::validate(&publication::Publication {
                        name: &a.artifact_id,
                        media_type: &a.media_type,
                        bytes: &bytes,
                    })?;
                    tx.execute("INSERT INTO native_publications(project,name,version,media_type,digest,bytes) VALUES(?1,?2,?3,?4,?5,?6)",
                        params![target,a.artifact_id,i64::try_from(a.version).map_err(bundle_error)?,a.media_type,a.sha256,bytes]).map_err(sql_error)?;
                }
                EntryKind::Notebook => {
                    if let Some(file) = notebook_name(e, &bytes)? {
                        if !component_ok(&file) {
                            return Err(bundle_error("Invalid notebook filename"));
                        }
                        let notebooks = project.join("notebooks");
                        if resumed {
                            if digest_file(&notebooks.join(file), a.size_bytes)
                                .map_err(bundle_error)?
                                != a.sha256
                            {
                                return Err(bundle_error("Interrupted notebook import changed"));
                            }
                        } else {
                            ensure_directory(&notebooks).map_err(bundle_error)?;
                            write_new_synced(&notebooks.join(file), &bytes)
                                .map_err(bundle_error)?;
                            sync_directory(&notebooks).map_err(bundle_error)?;
                        }
                    }
                }
                EntryKind::Dataset { .. } => (),
            }
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS desktop_bundle_imports(project TEXT PRIMARY KEY REFERENCES desktop_projects(id), manifest BLOB NOT NULL) STRICT").map_err(sql_error)?;
        tx.execute(
            "INSERT INTO desktop_bundle_imports(project,manifest) VALUES(?1,?2)",
            params![target, json],
        )
        .map_err(sql_error)?;
        if !resumed {
            for path in [bundles.join("import.sha256"), loc.pending.join("approval")] {
                write_new_synced(&path, preview.bundle_sha256.as_bytes()).map_err(bundle_error)?;
            }
            for dir in [&bundles, &tree, &loc.pending, &loc.root] {
                sync_directory(dir).map_err(bundle_error)?;
            }
            rename_new(&tree, &loc.destination).map_err(bundle_error)?;
            // The durable approval is needed if SQLite fails after publication.
            stage.remove_on_drop = false;
        }
        sync_directory(&loc.root).map_err(bundle_error)?;
        sync_directory(&loc.pending).map_err(bundle_error)?;
        before_commit()?;
        tx.commit().map_err(sql_error)?;
        let _ = fs::remove_dir_all(loc.pending);
        Ok(preview.manifest)
    }
}

fn write_new_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
