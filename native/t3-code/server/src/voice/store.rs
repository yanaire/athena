//! Only manifests checked into this release can select a download URL.
//! The host does not execute code from a linked model directory.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tempfile::{NamedTempFile, TempDir};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

static CATALOG: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../contracts/voice.json")).expect("pinned audio catalog")
});
const LINKS: &str = "voice.files";
const MAX_RUNTIME: u64 = 128 * 1024 * 1024;
pub const DEFAULT: &str = "handy-computer/parakeet-unified-en-0.6b-gguf";

pub fn target() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os}-{arch}")
}
pub fn runtime(speak: bool) -> Result<&'static Value> {
    CATALOG[if speak { "speak" } else { "transcribe" }]
        .get(target())
        .context("Speech is unavailable on this platform")
}
pub fn selected(settings: &Value) -> &str {
    settings["speechModelId"]
        .as_str()
        .filter(|v| model(v, false).is_ok())
        .unwrap_or(DEFAULT)
}
fn models(speak: bool) -> &'static [Value] {
    CATALOG[if speak { "synthesis" } else { "models" }]
        .as_array()
        .unwrap()
}
pub fn model(id: &str, speak: bool) -> Result<&'static Value> {
    if speak && id == "word-timing" {
        return Ok(&CATALOG["aligner"]);
    }
    models(speak)
        .iter()
        .find(|m| m["id"] == id)
        .context("Unknown speech model")
}
fn files(model: &Value) -> Vec<&Value> {
    if model["file"].is_null() {
        return vec![model];
    }
    let mut list = vec![&model["file"]];
    list.extend(model.get("espeakData"));
    for item in model["voices"].as_array().into_iter().flatten() {
        list.extend(item.get("file"));
        list.extend(item["clip"].get("file"));
    }
    let mut seen = HashSet::new();
    list.retain(|v| seen.insert(v["sha256"].as_str()));
    list
}
fn key(file: &Value) -> &str {
    file["sha256"].as_str().unwrap()
}
fn dir(host: &Host) -> PathBuf {
    host.state.join("speech")
}
fn owned(host: &Host, file: &Value) -> PathBuf {
    let suffix = file["filename"]
        .as_str()
        .and_then(|s| Path::new(s).extension())
        .and_then(|v| v.to_str())
        .unwrap_or("bin");
    dir(host).join(format!("{}.{suffix}", key(file)))
}
fn archive(host: &Host, speak: bool) -> Result<PathBuf> {
    let spec = runtime(speak)?;
    let prefix = if speak { "speech" } else { "asr" };
    Ok(dir(host).join(format!(
        "{prefix}-{:x}.archive",
        Sha256::digest(required(spec, "url")?)
    )))
}
fn valid(path: &Path, size: u64) -> bool {
    !path.is_symlink()
        && path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == size)
}
fn lookup(host: &Host, links: &HashMap<String, PathBuf>, file: &Value) -> Option<(PathBuf, bool)> {
    let expected = file["size"].as_u64()?;
    let path = owned(host, file);
    if valid(&path, expected) {
        return Some((path, false));
    }
    let linked = links.get(key(file))?;
    valid(linked, expected).then(|| (linked.clone(), true))
}
fn links(host: &Host) -> Result<HashMap<String, PathBuf>> {
    Ok(host
        .database
        .list(LINKS)?
        .into_iter()
        .filter_map(|v| {
            Some((
                v["hash"].as_str()?.to_owned(),
                PathBuf::from(v["path"].as_str()?),
            ))
        })
        .collect())
}
fn verify(path: &Path, file: &Value) -> Result<()> {
    let mut fd = fs::File::open(path)?;
    ensure!(fd.metadata()?.is_file(), "Missing audio file");
    let mut data = vec![0; 128 * 1024];
    let mut sha = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut received = 0u64;
    let limit = file["size"].as_u64().unwrap_or(MAX_RUNTIME);
    loop {
        let count = fd.read(&mut data)?;
        if count == 0 {
            break;
        }
        received += count as u64;
        ensure!(received <= limit, "Audio file exceeds expected size");
        if file["sha512"].is_string() {
            sha512.update(&data[..count]);
        } else {
            sha.update(&data[..count]);
        }
    }
    if let Some(digest) = file["sha512"].as_str() {
        ensure!(
            digest == STANDARD.encode(sha512.finalize()),
            "Audio runtime integrity check failed"
        );
    } else {
        ensure!(
            received == limit && format!("{:x}", sha.finalize()) == key(file),
            "Audio file integrity check failed"
        );
    }
    Ok(())
}
pub fn detector(host: &Host) -> Option<PathBuf> {
    verified(host, &CATALOG["vad"]).ok()
}
pub fn verified(host: &Host, file: &Value) -> Result<PathBuf> {
    let (path, _) = lookup(host, &links(host)?, file).context("Install this speech model first")?;
    verify(&path, file)?;
    Ok(path)
}

struct Transfer {
    id: String,
    cancel: CancellationToken,
    downloaded: AtomicU64,
    verifying: AtomicBool,
}
#[derive(Default)]
pub struct Downloads {
    current: std::sync::Mutex<Option<Arc<Transfer>>>,
}
struct Guard<'a>(&'a Downloads);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.current.lock().unwrap().take();
    }
}
impl Downloads {
    fn start(&self, id: &str) -> Result<(Arc<Transfer>, Guard<'_>)> {
        let mut slot = self.current.lock().unwrap();
        ensure!(slot.is_none(), "Another speech installation is in progress");
        let transfer = Arc::new(Transfer {
            id: id.to_owned(),
            cancel: CancellationToken::new(),
            downloaded: 0.into(),
            verifying: false.into(),
        });
        *slot = Some(transfer.clone());
        Ok((transfer, Guard(self)))
    }
    pub fn cancel(&self, id: &str) {
        let current = self.current.lock().unwrap();
        if let Some(job) = current.as_ref().filter(|job| job.id == id) {
            job.cancel.cancel();
        }
    }
    fn progress(&self, id: &str) -> Option<(u64, bool)> {
        let current = self.current.lock().unwrap();
        let job = current.as_ref().filter(|job| job.id == id)?;
        Some((
            job.downloaded.load(Ordering::Relaxed),
            job.verifying.load(Ordering::Relaxed),
        ))
    }
}

fn install_state(
    host: &Host,
    links: &HashMap<String, PathBuf>,
    id: &str,
    m: &Value,
    show_path: bool,
) -> Value {
    let list = files(m);
    let size = list.iter().filter_map(|f| f["size"].as_u64()).sum::<u64>();
    if let Some((count, verifying)) = host.voice.downloads.progress(id) {
        return json!({"state":if verifying{"verifying"}else{"downloading"},"size":size,"downloaded":count.min(size)});
    }
    let mut state = json!({"size":size,"state":"installed"});
    for file in list {
        match lookup(host, links, file) {
            Some((path, true)) if show_path => state["linkedFrom"] = json!(path),
            None => return json!({"size":size,"state":"downloadable"}),
            _ => {}
        }
    }
    state
}

pub fn installed(host: &Host, m: &Value) -> Result<bool> {
    let all = links(host)?;
    Ok(files(m).iter().all(|f| lookup(host, &all, f).is_some()))
}

pub fn catalog(host: &Host, speak: bool, show_path: bool, benchmarks: bool) -> Result<Value> {
    let all = links(host)?;
    let settings = host.database.settings()?;
    let selected = selected(&settings);
    let mut list = Vec::new();
    for model in models(speak) {
        let id = required(model, "id")?;
        let install = install_state(host, &all, id, model, show_path);
        let mut row = json!({"id":id,"name":model["name"],"description":model["description"],"languages":model["languages"],"recommended":model["recommended"]==true});
        if speak {
            row["install"] = install;
            let voices = model["voices"].as_array().unwrap();
            row["voices"] = Value::Array(voices.iter().map(|voice| voice["id"].clone()).collect());
            row["voiceNames"] = Value::Object(
                voices
                    .iter()
                    .filter_map(|v| Some((v["id"].as_str()?.to_string(), v.get("name")?.clone())))
                    .collect(),
            );
            row["speedAppliedByProvider"] = json!(model["appliesSpeed"] == true);
        } else {
            row["active"] = json!(id == selected && install["state"] == "installed");
            row["accuracy"] = json!(0);
            row["speed"] = json!(0);
            for key in [
                "supportsStreaming",
                "supportsLanguageDetection",
                "supportsTranslation",
            ] {
                row[key] = model[key].clone();
            }
            if benchmarks && model["benchmark"].is_object() {
                let bench = &model["benchmark"];
                let times = &bench["secondsPer30s"];
                let mut data = json!({"accuracy":bench["accuracy"],"secondsPer30s":times.get("accelerated").unwrap_or(&times["cpu"])});
                if let Some(cpu) = times.get("cpu") {
                    data["cpuSecondsPer30s"] = cpu.clone();
                }
                if data["secondsPer30s"].is_number() {
                    row["benchmark"] = data;
                }
            }
            row.as_object_mut()
                .unwrap()
                .extend(install.as_object().unwrap().clone());
        }
        list.push(row);
    }
    if !speak {
        return Ok(json!({"models":list}));
    }
    let alignment = install_state(host, &all, "word-timing", &CATALOG["aligner"], show_path);
    Ok(
        json!({"models":list,"defaultModel":models(true)[0]["id"],"apiKeyProvider":null,
        "supportsModelSelection":true,"supportsVoiceSelection":true,"speedAppliedByProvider":true,
        "wordTimings":if alignment["state"]=="installed"{"provider"}else{"estimated"},"wordTimingModel":alignment}),
    )
}

fn url(file: &Value) -> Result<String> {
    if let Some(url) = file["url"].as_str() {
        return Ok(url.to_owned());
    }
    Ok(format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        required(file, "id")?,
        required(file, "revision")?,
        required(file, "filename")?
    ))
}

async fn acquire(
    host: &Host,
    job: &Transfer,
    spec: &'static Value,
    dest: PathBuf,
    progress: bool,
) -> Result<()> {
    let part = NamedTempFile::new_in(dir(host))?;
    let source = url(spec)?;
    let expected = spec["size"].as_u64().unwrap_or(MAX_RUNTIME);
    let mut handle = tokio::fs::File::from_std(part.reopen()?);
    let mut total = 0u64;
    let mut receive = |len: usize| -> Result<()> {
        total += len as u64;
        ensure!(total <= expected, "Unexpected download size");
        if progress {
            job.downloaded.fetch_add(len as u64, Ordering::Relaxed);
        }
        Ok(())
    };
    // Distributions and offline hosts may provide a read-only cache of
    // exact release assets. Its contents undergo the same integrity checks.
    if let Some(cache) = std::env::var_os("T3_VOICE_CACHE") {
        use tokio::io::AsyncReadExt;
        let path = Path::new(&cache).join(source.rsplit('/').next().unwrap());
        let mut file = tokio::fs::File::open(&path)
            .await
            .context("Missing file in the offline voice cache")?;
        let mut buffer = vec![0; 128 * 1024];
        loop {
            let count = file.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            receive(count)?;
            handle.write_all(&buffer[..count]).await?;
        }
    } else {
        let client = reqwest::Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(75))
            .timeout(Duration::from_secs(7200))
            .build()?;
        let mut response = client
            .get(source)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Cannot reach the audio download server"))?;
        ensure!(
            response.status().is_success(),
            "Voice download failed ({})",
            response.status().as_u16()
        );
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("Voice download interrupted"))?
        {
            receive(chunk.len())?;
            handle.write_all(&chunk).await?;
        }
    }
    handle.flush().await?;
    handle.sync_all().await?;
    drop(handle);
    job.verifying.store(true, Ordering::Relaxed);
    let file = tokio::task::spawn_blocking(move || -> Result<_> {
        verify(part.path(), spec)?;
        Ok(part)
    })
    .await??;
    ensure!(!job.cancel.is_cancelled(), "Download cancelled");
    file.persist(dest)?;
    job.verifying.store(false, Ordering::Relaxed);
    Ok(())
}

async fn install_runtime(host: &Host, speak: bool, transfer: &Transfer) -> Result<()> {
    let dest = archive(host, speak)?;
    let spec = runtime(speak)?;
    let check = dest.clone();
    if check.is_file()
        && !check.is_symlink()
        && tokio::task::spawn_blocking(move || verify(&check, spec))
            .await?
            .is_ok()
    {
        return Ok(());
    }
    acquire(host, transfer, spec, dest, false).await
}

pub async fn download(host: &Shared, id: &str, speak: bool) -> Result<bool> {
    let model = model(id, speak)?;
    let (job, _guard) = host.voice.downloads.start(id)?;
    let work = async {
        install_runtime(host, speak, &job).await?;
        let all = links(host)?;
        for file in files(model) {
            if let Some((path, _)) = lookup(host, &all, file)
                && tokio::task::spawn_blocking(move || verify(&path, file))
                    .await?
                    .is_ok()
            {
                job.downloaded
                    .fetch_add(file["size"].as_u64().unwrap_or(0), Ordering::Relaxed);
                continue;
            }
            acquire(host, &job, file, owned(host, file), true).await?;
            host.database.delete(LINKS, key(file))?;
        }
        if !speak && !owned(host, &CATALOG["vad"]).exists() {
            // Silence filtering can also use the energy gate without a VAD model.
            let _ = acquire(
                host,
                &job,
                &CATALOG["vad"],
                owned(host, &CATALOG["vad"]),
                false,
            )
            .await;
        }
        Ok(false)
    };
    tokio::select! {
        biased;
        _=job.cancel.cancelled()=>Ok(true),
        _=host.shutdown.cancelled()=>Ok(true),
        result=work=>result,
    }
}

pub async fn link(host: &Shared, path: &Path, speak: bool, desktop: bool) -> Result<()> {
    let dir = if desktop {
        path.canonicalize()?
    } else {
        host.roots.resolve(path)?
    };
    let (job, _guard) = host.voice.downloads.start("link")?;
    let cloned = job.clone();
    let found = tokio::task::spawn_blocking(move || -> Result<Vec<_>> {
        let mut found = HashMap::new();
        let mut by_length: HashMap<_, Vec<_>> = HashMap::new();
        for file in models(speak)
            .iter()
            .chain(speak.then_some(&CATALOG["aligner"]))
            .flat_map(files)
        {
            by_length
                .entry(file["size"].as_u64().unwrap())
                .or_default()
                .push(file);
        }
        for entry in walkdir::WalkDir::new(&dir)
            .follow_links(false)
            .max_depth(6)
            .into_iter()
            .flatten()
            .take(20000)
        {
            if cloned.cancel.is_cancelled() {
                bail!("Model scan cancelled");
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let Some(choices) = entry.metadata().ok().and_then(|m| by_length.get(&m.len())) else {
                continue;
            };
            for file in choices {
                if !found.contains_key(key(file)) && verify(entry.path(), file).is_ok() {
                    found.insert(key(file), entry.path().to_owned());
                    break;
                }
            }
        }
        ensure!(
            !found.is_empty(),
            "No matching speech model files with valid checksums were found"
        );
        Ok(found.into_iter().collect())
    })
    .await??;
    install_runtime(host, speak, &job).await?;
    host.database.edit_records(|db| {
        for (hash, path) in found {
            crate::db::records::put(db, LINKS, hash, &json!({"hash":hash,"path":path}))?;
        }
        Ok(())
    })?;
    if !speak {
        pick_available(host)?;
    }
    Ok(())
}

fn pick_available(host: &Host) -> Result<()> {
    let settings = host.database.settings()?;
    let current = selected(&settings);
    let paths = links(host)?;
    if lookup(host, &paths, model(current, false)?).is_some() {
        return Ok(());
    }
    let next = models(false)
        .iter()
        .find(|m| lookup(host, &paths, m).is_some())
        .map_or(DEFAULT, |m| m["id"].as_str().unwrap());
    if next != current {
        host.database
            .update_settings(host, &json!({"speechModelId":next}), None)?;
    }
    Ok(())
}

pub fn remove(host: &Host, id: &str, speak: bool) -> Result<()> {
    let m = model(id, speak)?;
    let (_job, _guard) = host.voice.downloads.start(id)?;
    let paths = links(host)?;
    let retained: HashSet<_> = models(speak)
        .iter()
        .filter(|other| {
            other["id"] != id && lookup(host, &paths, other.get("file").unwrap_or(other)).is_some()
        })
        .flat_map(files)
        .map(key)
        .collect();
    for file in files(m) {
        if retained.contains(key(file)) {
            continue;
        }
        let path = owned(host, file);
        if path.exists() {
            fs::remove_file(path)?;
        }
        host.database.delete(LINKS, key(file))?;
    }
    if !speak {
        pick_available(host)?;
    }
    Ok(())
}

pub struct LibraryDir {
    pub _temp: TempDir,
    pub library: PathBuf,
}
fn copy_runtime(path: &Path, reader: &mut impl Read, remaining: &mut u64) -> Result<()> {
    let mut file = fs::File::create_new(path)?;
    let size = std::io::copy(&mut reader.take(*remaining + 1), &mut file)?;
    ensure!(size <= *remaining, "Oversized runtime");
    *remaining -= size;
    Ok(())
}
pub fn extract(host: &Host, speak: bool) -> Result<LibraryDir> {
    let spec = runtime(speak)?;
    let asset = archive(host, speak)?;
    ensure!(!asset.is_symlink(), "Invalid speech archive");
    // Verify and unpack the exact same bytes. Never load a mutable library
    // from the project directory, model directory or a remote mount.
    use std::io::Write;
    let mut input =
        fs::File::open(&asset).context("Reinstall the model to obtain its matching engine")?;
    let mut tmp = NamedTempFile::new_in(dir(host))?;
    let size = std::io::copy(
        &mut std::io::Read::by_ref(&mut input).take(MAX_RUNTIME + 1),
        &mut tmp,
    )?;
    ensure!(size <= MAX_RUNTIME, "Oversized audio runtime");
    tmp.flush()?;
    verify(tmp.path(), spec)?;
    let reader = tmp.reopen()?;
    let folder = tempfile::Builder::new()
        .prefix("audio-")
        .tempdir_in(dir(host))?;
    let entry = Path::new(required(spec, "library")?);
    let root = entry.parent().unwrap();
    let dest = folder.path();
    let mut remaining = 512 * 1024 * 1024;
    if required(spec, "url")?.ends_with(".zip") {
        let mut package = zip::ZipArchive::new(reader)?;
        for i in 0..package.len() {
            let mut item = package.by_index(i)?;
            if let Some(path) = item.enclosed_name().filter(|p| p.parent() == Some(root))
                && item.is_file()
                && !item.is_symlink()
            {
                copy_runtime(
                    &dest.join(path.file_name().unwrap()),
                    &mut item,
                    &mut remaining,
                )?;
            }
        }
    } else {
        let mut package = tar::Archive::new(flate2::read::GzDecoder::new(reader));
        let mut aliases = vec![];
        for item in package.entries()? {
            let mut item = item?;
            let name = item.path()?.into_owned();
            let name = name.strip_prefix(".").unwrap_or(&name);
            if name.parent() != Some(root) {
                continue;
            }
            let Some(file) = name.file_name() else {
                continue;
            };
            let path = dest.join(file);
            if item.header().entry_type().is_file() {
                copy_runtime(&path, &mut item, &mut remaining)?;
            } else if item.header().entry_type().is_symlink()
                && let Some(target) = item
                    .link_name()?
                    .and_then(|t| t.file_name().map(|v| v.to_owned()))
            {
                aliases.push((path, dest.join(target)));
            }
        }
        for _ in 0..3 {
            for (name, target) in &aliases {
                if target.is_file() && !name.exists() {
                    fs::hard_link(target, name)?;
                }
            }
        }
    }
    let library = dest.join(entry.file_name().unwrap());
    ensure!(library.is_file(), "Missing audio runtime for this platform");
    Ok(LibraryDir {
        _temp: folder,
        library,
    })
}
