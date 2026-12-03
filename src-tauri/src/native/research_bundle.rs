//! Project-scoped desktop research bundle IPC. Wave 8 registers the commands.
#![forbid(unsafe_code)]
#![allow(dead_code)]

use super::{host, require_selected_project, unavailable, NativeHost, Result};
use athena_core::{
    surface::VerificationLevel,
    v040::{ArtifactRef, ExecutionReceipt, ReproductionManifest},
    EngineError,
};
use athena_storage::{
    research_bundle::{
        self as bundle, BundleEntry, BundleLimits, BundleManifest, BundleSnapshot,
        DatasetInclusionPolicy, EntryKind, ImportApproval, NumericalTolerance, ReproductionAudit,
    },
    DesktopStore, ScientificBlobStore, StoreQuota,
};
use athena_tooling::notebook::NotebookDocument;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_bundle", message)
}
fn io_error(e: io::Error) -> EngineError {
    if e.kind() == io::ErrorKind::AlreadyExists {
        return EngineError::new("bundle_conflict", "The destination already exists.");
    }
    if e.to_string().to_lowercase().contains("credential") {
        return EngineError::new("bundle_secret", "Secret scan blocked the bundle.");
    }
    invalid(&e.to_string())
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DatasetChoice {
    dataset_id: String,
    version: u64,
    sha256: String,
    license: String,
    policy: DatasetInclusionPolicy,
}

const REDISTRIBUTION_LICENSES: &[&str] = &[
    "CC0-1.0",
    "CC-BY-4.0",
    "CC-BY-SA-4.0",
    "PDDL-1.0",
    "ODC-By-1.0",
    "MIT",
    "Apache-2.0",
];

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExportOptions {
    datasets: Vec<DatasetChoice>,
    expected_metrics: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    project_id: String,
    target_project_id: String,
    bundle_sha256: Option<String>,
    artifact_count: usize,
    notebook_count: usize,
    receipt_count: usize,
    total_bytes: u64,
    licenses: BTreeSet<String>,
    datasets: Vec<DatasetChoice>,
    redistribution_licenses: &'static [&'static str],
    inherited_policies: BTreeMap<String, DatasetInclusionPolicy>,
    digest_only: Vec<String>,
    entries: BTreeMap<String, BundleEntry>,
    conflict: bool,
    secret_scan: &'static str,
}

impl Preview {
    fn from_manifest(active: &str, m: BundleManifest, sha: Option<String>, conflict: bool) -> Self {
        let mut p = Self {
            project_id: active.into(),
            target_project_id: m.reproduction.project_id,
            bundle_sha256: sha,
            artifact_count: 0,
            notebook_count: 0,
            receipt_count: m.receipts.len(),
            total_bytes: 0,
            licenses: BTreeSet::new(),
            datasets: Vec::new(),
            redistribution_licenses: REDISTRIBUTION_LICENSES,
            inherited_policies: BTreeMap::new(),
            digest_only: Vec::new(),
            entries: m.entries,
            conflict,
            secret_scan: "clear",
        };
        for (path, e) in &p.entries {
            match &e.kind {
                EntryKind::Notebook => p.notebook_count += 1,
                EntryKind::Artifact { .. } | EntryKind::Manuscript => p.artifact_count += 1,
                EntryKind::Dataset { license, policy } => {
                    p.licenses.insert(license.clone());
                    p.datasets.push(DatasetChoice {
                        dataset_id: e.artifact.artifact_id.clone(),
                        version: e.artifact.version,
                        sha256: e.artifact.sha256.clone(),
                        license: license.clone(),
                        policy: policy.clone(),
                    });
                    if matches!(
                        policy,
                        DatasetInclusionPolicy::NonRedistributableDigestRef { .. }
                    ) {
                        p.digest_only.push(path.clone());
                        continue;
                    }
                }
            }
            p.total_bytes += e.artifact.size_bytes;
        }
        p
    }
}

struct Collection {
    inherited_policies: BTreeMap<String, DatasetInclusionPolicy>,
    snapshot: BundleSnapshot,
    total: u64,
}

impl Collection {
    fn reserve(&mut self, size: u64) -> Result<()> {
        let caps = BundleLimits::default();
        if self.snapshot.manifest.entries.len() >= caps.max_entries as usize
            || size > caps.max_entry_bytes
            || size > caps.max_total_bytes - self.total
        {
            return Err(invalid("Project exceeds bundle limits."));
        }
        self.total += size;
        Ok(())
    }
    fn add(&mut self, path: String, entry: BundleEntry, bytes: Option<Vec<u8>>) -> Result<()> {
        let m = &mut self.snapshot.manifest;
        if m.entries.contains_key(&path) {
            return Err(invalid("Duplicate bundle entry."));
        }
        if matches!(entry.kind, EntryKind::Dataset { .. }) {
            m.reproduction.dataset_digests.push(entry.artifact.clone());
        } else {
            m.reproduction.artifact_digests.push(entry.artifact.clone());
        }
        if let Some(bytes) = bytes {
            self.snapshot.payloads.insert(path.clone(), bytes);
        }
        m.entries.insert(path, entry);
        Ok(())
    }
}

fn notebook_filename(entry: &BundleEntry, bytes: &[u8]) -> Result<Option<String>> {
    // Foreign notebook formats remain available as immutable archive entries.
    if !entry.artifact.artifact_id.starts_with("notebook:") {
        return Ok(None);
    }
    let doc: NotebookDocument =
        serde_json::from_slice(bytes).map_err(|_| invalid("Invalid native notebook."))?;
    let pin = doc.notebook_ref()?;
    if doc.project_id != entry.artifact.project_id
        || entry.artifact.artifact_id != format!("notebook:{}", doc.notebook_id)
        || pin.version != entry.artifact.version
        || doc.notebook_id.len() > 64
        || doc.notebook_id.is_empty()
        || !doc
            .notebook_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(invalid("Native notebook identity mismatch."));
    }
    Ok(Some(format!("book-{}.json", doc.notebook_id)))
}

pub(crate) struct ResearchBundleService<'a> {
    store: &'a DesktopStore,
    blob_root: PathBuf,
    helper: Option<&'a Path>,
}

impl<'a> ResearchBundleService<'a> {
    fn for_host(host: &'a NativeHost) -> Self {
        Self {
            store: &host.store,
            blob_root: host.migration_backups.with_file_name("scientific-blobs"),
            helper: host.windows_storage_helper.as_deref(),
        }
    }

    fn snapshot(&self, project: &str, options: ExportOptions) -> Result<Collection> {
        require_selected_project(self.store, project)?;
        let title = self
            .store
            .selection()?
            .projects
            .into_iter()
            .find(|p| p.id == project)
            .ok_or_else(unavailable)?
            .name;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| unavailable())?
            .as_secs()
            .to_string();
        let previous = self.store.imported_bundle_manifest(project)?;
        let mut manifest = previous.unwrap_or_else(|| BundleManifest {
            reproduction: ReproductionManifest {
                schema_version: 1,
                bundle_id: uuid::Uuid::new_v4().to_string(),
                project_id: project.into(),
                created_at: now.clone(),
                artifact_digests: vec![],
                dataset_digests: vec![],
                execution_receipts: vec![],
                environment_spec: Default::default(),
                includes_secrets: false,
            },
            project_metadata: Default::default(),
            kernels: vec![],
            packages: Default::default(),
            seeds: Default::default(),
            parameters: Default::default(),
            expected_metrics: Default::default(),
            receipts: vec![],
            provenance: vec![],
            entries: Default::default(),
        });
        manifest.project_metadata.insert("title".into(), title);
        manifest.expected_metrics.extend(options.expected_metrics);
        let previous = std::mem::take(&mut manifest.entries);
        manifest.reproduction.artifact_digests.clear();
        manifest.reproduction.dataset_digests.clear();
        let mut result = Collection {
            inherited_policies: BTreeMap::new(),
            snapshot: BundleSnapshot {
                manifest,
                payloads: BTreeMap::new(),
            },
            total: 0,
        };
        let mut cursor = None;
        loop {
            let page = self.store.publications_page(project, cursor.as_ref())?;
            for r in page.editions {
                result.reserve(r.size as u64)?;
                let (_, bytes) = self.store.publication(project, &r.name, r.version)?;
                let prior = previous.iter().find(|(_, e)| {
                    matches!(e.kind, EntryKind::Artifact { .. } | EntryKind::Manuscript)
                        && e.artifact.artifact_id == r.name
                        && e.artifact.version == r.version
                });
                let (path, entry) = match prior {
                    Some((path, e)) => (path.clone(), e.clone()),
                    None => {
                        let kind = if matches!(
                            r.media_type.as_str(),
                            "text/markdown" | "application/x-tex"
                        ) {
                            EntryKind::Manuscript
                        } else {
                            EntryKind::Artifact {
                                deterministic: true,
                            }
                        };
                        (
                            format!("publications/{}/{}", r.version, digest(r.name.as_bytes())),
                            BundleEntry {
                                recorded_at: now.clone(),
                                kind,
                                artifact: ArtifactRef {
                                    project_id: project.into(),
                                    artifact_id: r.name,
                                    version: r.version,
                                    sha256: r.sha256,
                                    media_type: r.media_type,
                                    size_bytes: r.size as u64,
                                    verification_level: VerificationLevel::IntegrityVerified,
                                },
                            },
                        )
                    }
                };
                result.add(path, entry, Some(bytes))?;
            }
            cursor = page.next_after;
            if cursor.is_none() {
                break;
            }
        }
        if let Some(dir) = self.store.bundle_source_dir(project, "notebooks")? {
            for file in fs::read_dir(dir).map_err(io_error)? {
                let path = file.map_err(io_error)?.path();
                let Some(name) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|n| n.starts_with("book-") && n.ends_with(".json"))
                else {
                    continue;
                };
                let bytes = bundle::read_bounded(&path, BundleLimits::default().max_entry_bytes)
                    .map_err(io_error)?;
                result.reserve(bytes.len() as u64)?;
                let doc: NotebookDocument = serde_json::from_slice(&bytes)
                    .map_err(|_| invalid("Invalid notebook document."))?;
                let entry = BundleEntry {
                    kind: EntryKind::Notebook,
                    recorded_at: now.clone(),
                    artifact: ArtifactRef {
                        project_id: project.into(),
                        artifact_id: format!("notebook:{}", doc.notebook_id),
                        version: doc.current.version,
                        size_bytes: bytes.len() as u64,
                        sha256: digest(&bytes),
                        media_type: "application/json".into(),
                        verification_level: VerificationLevel::IntegrityVerified,
                    },
                };
                if notebook_filename(&entry, &bytes)?.as_deref() != Some(name) {
                    return Err(invalid("Notebook file identity mismatch."));
                }
                result.add(format!("notebooks/{name}"), entry, Some(bytes))?;
            }
        }
        let mut choices = BTreeMap::new();
        for choice in options.datasets {
            if choices
                .insert((choice.dataset_id.clone(), choice.version), choice)
                .is_some()
            {
                return Err(invalid("Duplicate dataset selection."));
            }
        }
        // Preserve licenses and digest-only references received from another workspace.
        let mut imported_datasets = BTreeMap::new();
        for (name, mut e) in previous {
            let embed = match &e.kind {
                EntryKind::Dataset { license, policy } => {
                    let key = (e.artifact.artifact_id.clone(), e.artifact.version);
                    result
                        .inherited_policies
                        .insert(name.clone(), policy.clone());
                    imported_datasets.insert(key.clone(), e.artifact.sha256.clone());
                    if let Some(c) = choices.remove(&key) {
                        if c.sha256 != e.artifact.sha256
                            || &c.license != license
                            || (external(policy) && !external(&c.policy))
                        {
                            return Err(invalid("Imported dataset license or digest mismatch."));
                        }
                        e.kind = EntryKind::Dataset {
                            license: c.license,
                            policy: c.policy,
                        };
                    }
                    !matches!(&e.kind,EntryKind::Dataset {policy,..} if external(policy))
                }
                EntryKind::Notebook if !e.artifact.artifact_id.starts_with("notebook:") => true,
                _ => continue,
            };
            result.reserve(if embed { e.artifact.size_bytes } else { 0 })?;
            let bytes = if embed {
                let root = self.store.v040_project_dir(project, "bundles")?;
                Some(
                    bundle::read_bounded(
                        &root.join("imported").join(project).join(&name),
                        e.artifact.size_bytes,
                    )
                    .map_err(io_error)?,
                )
            } else {
                None
            };
            result.add(name, e, bytes)?;
        }
        if self.blob_root.try_exists().map_err(io_error)? {
            let blobs = ScientificBlobStore::open_with_helper(
                &self.blob_root,
                StoreQuota::default(),
                self.helper,
            )?;
            for d in blobs.registry().list(project)? {
                let b = d.blob;
                let key = (d.dataset_id.clone(), d.version as u64);
                if let Some(pin) = imported_datasets.get(&key) {
                    if pin != &b.sha256 {
                        return Err(invalid("Dataset history conflicts with imported edition."));
                    }
                    continue;
                }
                let choice = choices.remove(&key).unwrap_or_else(|| DatasetChoice {
                    dataset_id: d.dataset_id.clone(),
                    version: key.1,
                    sha256: b.sha256.clone(),
                    license: "Unspecified".into(),
                    policy: DatasetInclusionPolicy::NonRedistributableDigestRef {
                        acquisition: "Request access from the dataset custodian.".into(),
                    },
                });
                if choice.sha256 != b.sha256 || b.project_id != project {
                    return Err(invalid("Stale or foreign dataset."));
                }
                if !external(&choice.policy)
                    && !REDISTRIBUTION_LICENSES.contains(&choice.license.as_str())
                {
                    return Err(invalid(
                        "Embedding requires a supported redistribution license.",
                    ));
                }
                let embed = !external(&choice.policy);
                result.reserve(if embed { b.size_bytes } else { 0 })?;
                let cancel = AtomicBool::new(false);
                let bytes = if embed {
                    let mut bytes = Vec::new();
                    blobs.backup(project, &b.sha256, &mut bytes, &cancel)?;
                    Some(bytes)
                } else {
                    blobs.verify(project, &b.sha256, &cancel)?;
                    None
                };
                result.add(
                    format!("datasets/{}/{}", d.version, digest(d.dataset_id.as_bytes())),
                    BundleEntry {
                        recorded_at: b.created_at.to_string(),
                        kind: EntryKind::Dataset {
                            license: choice.license,
                            policy: choice.policy,
                        },
                        artifact: ArtifactRef {
                            project_id: project.into(),
                            artifact_id: d.dataset_id,
                            version: key.1,
                            size_bytes: b.size_bytes,
                            media_type: b.media_type,
                            sha256: b.sha256,
                            verification_level: VerificationLevel::IntegrityVerified,
                        },
                    },
                    bytes,
                )?;
            }
        }
        if !choices.is_empty() {
            return Err(invalid("Unknown dataset edition."));
        }
        self.receipts(project, &mut result.snapshot.manifest)?;
        result.snapshot.scan().map_err(io_error)?;
        require_selected_project(self.store, project)?;
        Ok(result)
    }

    fn receipts(&self, project: &str, m: &mut BundleManifest) -> Result<()> {
        #[derive(Deserialize)]
        struct Run {
            result: RunResult,
        }
        #[derive(Deserialize)]
        struct RunResult {
            receipt: ExecutionReceipt,
        }
        let Some(dir) = self.store.bundle_source_dir(project, "plugin_sdk")? else {
            return Ok(());
        };
        let packages = dir.join("packages");
        if !packages.try_exists().map_err(io_error)? {
            return Ok(());
        }
        for package in fs::read_dir(packages).map_err(io_error)? {
            let runs = package.map_err(io_error)?.path().join("runs");
            if !runs.try_exists().map_err(io_error)? {
                continue;
            }
            for file in fs::read_dir(runs).map_err(io_error)? {
                let path = file.map_err(io_error)?.path();
                // The SDK persists committed invocations under the hash of the invocation ID.
                if !path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.len() == 64 && n.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    continue;
                }
                let bytes = bundle::read_bounded(&path, 1 << 20).map_err(io_error)?;
                let run: Run = serde_json::from_slice(&bytes)
                    .map_err(|_| invalid("Invalid stored plugin run."))?;
                let receipt = run.result.receipt;
                receipt.validate()?;
                if receipt.project_id != project
                    || path.file_name().and_then(|s| s.to_str())
                        != Some(&digest(receipt.invocation_id.as_bytes()))
                {
                    return Err(invalid("Foreign or mismatched execution receipt."));
                }
                if let Some(prior) = m
                    .receipts
                    .iter()
                    .find(|r| r.receipt_id == receipt.receipt_id)
                {
                    if prior != &receipt {
                        return Err(invalid("Conflicting execution receipts."));
                    }
                    continue;
                }
                m.reproduction
                    .execution_receipts
                    .push(receipt.receipt_id.clone());
                m.receipts.push(receipt);
            }
        }
        Ok(())
    }

    fn export_preview(&self, project: &str, options: ExportOptions) -> Result<Preview> {
        let collection = self.snapshot(project, options)?;
        let mut preview =
            Preview::from_manifest(project, collection.snapshot.manifest, None, false);
        preview.inherited_policies = collection.inherited_policies;
        Ok(preview)
    }
    fn export(&self, project: &str, options: ExportOptions) -> Result<PathBuf> {
        let snapshot = self.snapshot(project, options)?.snapshot;
        let path = self
            .store
            .bundle_export_dir(project)?
            .join("project.athena");
        snapshot.export(&path).map_err(io_error)?;
        Ok(path)
    }
    fn import_preview(&self, active: &str, path: &Path) -> Result<Preview> {
        require_selected_project(self.store, active)?;
        let p = bundle::preview_bundle(path).map_err(io_error)?;
        let conflict = self.store.bundle_conflict(&p)?;
        require_selected_project(self.store, active)?;
        Ok(Preview::from_manifest(
            active,
            p.manifest,
            Some(p.bundle_sha256),
            conflict,
        ))
    }
    fn import_atomic(
        &self,
        active: &str,
        target: &str,
        path: &Path,
        approval: &ImportApproval,
    ) -> Result<()> {
        self.store
            .import_desktop_bundle(active, target, path, approval, notebook_filename, || Ok(()))
    }
    fn verify_reproduction(
        &self,
        project: &str,
        metrics: BTreeMap<String, f64>,
        tolerance: NumericalTolerance,
    ) -> Result<ReproductionAudit> {
        require_selected_project(self.store, project)?;
        let m = self
            .store
            .imported_bundle_manifest(project)?
            .ok_or_else(|| invalid("Select an imported project."))?;
        let mut outputs = BTreeMap::new();
        for (name, e) in &m.entries {
            if matches!(
                e.kind,
                EntryKind::Artifact {
                    deterministic: true
                }
            ) {
                let (_, bytes) =
                    self.store
                        .publication(project, &e.artifact.artifact_id, e.artifact.version)?;
                outputs.insert(name.clone(), bytes);
            }
        }
        let audit =
            bundle::verify_reproduction(&m, &metrics, &outputs, tolerance).map_err(io_error)?;
        require_selected_project(self.store, project)?;
        Ok(audit)
    }
}

fn external(p: &DatasetInclusionPolicy) -> bool {
    matches!(
        p,
        DatasetInclusionPolicy::NonRedistributableDigestRef { .. }
    )
}

async fn work<T: Send + 'static>(
    app: AppHandle,
    run: impl FnOnce(ResearchBundleService<'_>) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let owner = host(&app)?;
        run(ResearchBundleService::for_host(&owner))
    })
    .await
    .map_err(|_| unavailable())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Exported {
    project_id: String,
    path: PathBuf,
}
#[tauri::command]
pub(crate) async fn native_bundle_export_preview(
    app: AppHandle,
    project_id: String,
    options: ExportOptions,
) -> Result<Preview> {
    work(app, move |s| s.export_preview(&project_id, options)).await
}
#[tauri::command]
pub(crate) async fn native_bundle_export(
    app: AppHandle,
    project_id: String,
    options: ExportOptions,
) -> Result<Exported> {
    work(app, move |s| {
        Ok(Exported {
            path: s.export(&project_id, options)?,
            project_id,
        })
    })
    .await
}

struct Picked {
    active: String,
    target: String,
    sha: String,
    path: PathBuf,
}
#[derive(Default)]
struct Picker(Mutex<Option<Picked>>);

#[tauri::command]
pub(crate) async fn native_bundle_import_preview(
    app: AppHandle,
    project_id: String,
) -> Result<Option<Preview>> {
    require_selected_project(&host(&app)?.store, &project_id)?;
    app.manage(Picker::default());
    app.state::<Picker>()
        .0
        .lock()
        .map_err(|_| unavailable())?
        .take();
    let (send, recv) = tokio::sync::oneshot::channel();
    let picker = app
        .dialog()
        .file()
        .set_title("Preview research bundle")
        .add_filter("Athena research bundle", &["athena"]);
    #[cfg(not(target_os = "macos"))]
    let picker = picker.set_parent(
        &app.get_webview_window(super::WINDOW)
            .ok_or_else(unavailable)?,
    );
    picker.pick_file(move |p| {
        let _ = send.send(p);
    });
    let Some(file) = recv.await.map_err(|_| unavailable())? else {
        return Ok(None);
    };
    let path = file
        .into_path()
        .map_err(|_| invalid("Select a local bundle."))?;
    let candidate = path.clone();
    let preview = work(app.clone(), move |s| {
        s.import_preview(&project_id, &candidate)
    })
    .await?;
    if !preview.conflict {
        *app.state::<Picker>().0.lock().map_err(|_| unavailable())? = Some(Picked {
            active: preview.project_id.clone(),
            target: preview.target_project_id.clone(),
            sha: preview.bundle_sha256.clone().ok_or_else(unavailable)?,
            path,
        });
    }
    Ok(Some(preview))
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Imported {
    project_id: String,
    imported_project_id: String,
}
#[tauri::command]
pub(crate) async fn native_bundle_import_atomic(
    app: AppHandle,
    project_id: String,
    target_project_id: String,
    approval: ImportApproval,
) -> Result<Imported> {
    let path = {
        let state = app
            .try_state::<Picker>()
            .ok_or_else(|| invalid("Preview a bundle first."))?;
        let lock = state.0.lock().map_err(|_| unavailable())?;
        lock.as_ref()
            .filter(|p| {
                p.active == project_id
                    && p.target == target_project_id
                    && p.sha == approval.bundle_sha256
            })
            .ok_or_else(|| invalid("Approval does not match the preview."))?
            .path
            .clone()
    };
    work(app, move |s| {
        s.import_atomic(&project_id, &target_project_id, &path, &approval)?;
        Ok(Imported {
            project_id,
            imported_project_id: target_project_id,
        })
    })
    .await
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Audit {
    project_id: String,
    audit: ReproductionAudit,
}
#[tauri::command]
pub(crate) async fn native_bundle_verify_reproduction(
    app: AppHandle,
    project_id: String,
    metrics: BTreeMap<String, f64>,
    tolerance: Option<NumericalTolerance>,
) -> Result<Audit> {
    work(app, move |s| {
        Ok(Audit {
            audit: s.verify_reproduction(&project_id, metrics, tolerance.unwrap_or_default())?,
            project_id,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const PROJECT: &str = "sampling";
    const ACTIVE: &str = "receiving-lab";
    const INPUT: &[u8] = &[3, 7, 11];
    const CONTROLLED: &[u8] = b"controlled source observations";

    struct Workspace {
        store: DesktopStore,
        db: PathBuf,
        root: TempDir,
    }

    impl Workspace {
        fn new(id: &str, title: &str) -> Self {
            let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let db = root.path().join("private/desktop.sqlite");
            let store = DesktopStore::open(&db, None).unwrap();
            store.create_project(id, title).unwrap();
            Self { store, db, root }
        }
        fn service(&self) -> ResearchBundleService<'_> {
            ResearchBundleService {
                store: &self.store,
                blob_root: self.root.path().join("blobs"),
                helper: None,
            }
        }
        fn dataset(&self, name: &str, bytes: &[u8]) {
            let blobs = ScientificBlobStore::open(&self.service().blob_root, StoreQuota::default())
                .unwrap();
            let blob = blobs
                .import(
                    PROJECT,
                    "application/octet-stream",
                    bytes,
                    &AtomicBool::new(false),
                )
                .unwrap();
            blobs
                .registry()
                .register(PROJECT, name, &blob.sha256)
                .unwrap();
        }
    }

    fn source() -> Workspace {
        let w = Workspace::new(PROJECT, "Sampling study");
        w.store
            .publish(PROJECT, "sum.txt", "text/plain", None, b"21")
            .unwrap();
        w
    }

    fn approval(preview: &Preview) -> ImportApproval {
        ImportApproval {
            bundle_sha256: preview.bundle_sha256.clone().unwrap(),
        }
    }

    #[test]
    fn product_round_trip_registers_reopens_and_reproduces() {
        let a = source();
        a.store
            .publish(
                PROJECT,
                "notes.md",
                "text/markdown",
                None,
                b"Sampling notes",
            )
            .unwrap();
        a.dataset("observations", INPUT);
        a.dataset("controlled", CONTROLLED);
        let service = a.service();
        let defaults = service
            .export_preview(PROJECT, ExportOptions::default())
            .unwrap();
        assert_eq!(defaults.digest_only.len(), 2);
        let mut datasets = defaults.datasets;
        for d in &mut datasets {
            if d.dataset_id == "observations" {
                d.license = "CC0-1.0".into();
                d.policy = DatasetInclusionPolicy::RedistributableEmbed;
            } else {
                d.license = "Institutional agreement".into();
            }
        }
        let options = || ExportOptions {
            datasets: datasets.clone(),
            expected_metrics: BTreeMap::from([("sum".into(), 21.)]),
        };
        let preview = service.export_preview(PROJECT, options()).unwrap();
        assert_eq!(preview.artifact_count, 2);
        assert_eq!(preview.digest_only.len(), 1);
        let path = service.export(PROJECT, options()).unwrap();
        assert_eq!(path.file_name().unwrap(), "project.athena");
        let wire = fs::read(&path).unwrap();
        assert!(!wire
            .windows(CONTROLLED.len())
            .any(|chunk| chunk == CONTROLLED));

        let mut b = Workspace::new(ACTIVE, "Receiving lab");
        let preview = b.service().import_preview(ACTIVE, &path).unwrap();
        assert!(!preview.conflict);
        assert_eq!(preview.target_project_id, PROJECT);
        assert_eq!(preview.bundle_sha256, Some(digest(&wire)));
        assert_eq!(
            preview.licenses,
            BTreeSet::from(["Institutional agreement".into(), "CC0-1.0".into()])
        );
        assert!(b.store.require_project(PROJECT).is_err());
        b.service()
            .import_atomic(ACTIVE, PROJECT, &path, &approval(&preview))
            .unwrap();
        let selection = b.store.selection().unwrap();
        assert!(selection
            .projects
            .iter()
            .any(|p| p.id == PROJECT && p.name == "Sampling study"));
        assert_eq!(selection.selected_project_id.as_deref(), Some(ACTIVE));

        b.store.select_project(PROJECT).unwrap();
        b.store = DesktopStore::open_existing(&b.db).unwrap();
        assert_eq!(
            b.store.selection().unwrap().selected_project_id.as_deref(),
            Some(PROJECT)
        );
        let manifest = b.store.imported_bundle_manifest(PROJECT).unwrap().unwrap();
        assert_eq!(manifest.entries, preview.entries);
        let archive = b
            .store
            .v040_project_dir(PROJECT, "bundles")
            .unwrap()
            .join("imported")
            .join(PROJECT);
        let embedded = manifest
            .entries
            .iter()
            .find(|(_, e)| e.artifact.artifact_id == "observations")
            .unwrap();
        let input = fs::read(archive.join(embedded.0)).unwrap();
        assert_eq!(embedded.1.artifact.sha256, digest(&input));
        assert_eq!(input, INPUT);
        let controlled = &preview.digest_only[0];
        assert_eq!(
            manifest.entries[controlled].artifact.sha256,
            digest(CONTROLLED)
        );
        assert!(!archive.join(controlled).exists());
        let sum: u64 = input.iter().map(|x| u64::from(*x)).sum();
        let (pin, output) = b.store.publication(PROJECT, "sum.txt", 1).unwrap();
        assert_eq!(output, sum.to_string().as_bytes());
        assert_eq!(pin.sha256, digest(&output));
        assert_eq!(
            b.store.publication(PROJECT, "notes.md", 1).unwrap().1,
            b"Sampling notes"
        );
        let audit = b
            .service()
            .verify_reproduction(
                PROJECT,
                BTreeMap::from([("sum".into(), sum as f64)]),
                NumericalTolerance::default(),
            )
            .unwrap();
        assert!(audit.passed && audit.metrics["sum"].passed);
        assert_eq!(audit.artifacts.len(), 1);
        assert!(audit.artifacts.values().all(|check| check.passed));
        let replay = b
            .service()
            .export_preview(PROJECT, ExportOptions::default())
            .unwrap();
        assert_eq!(replay.entries, preview.entries);
    }

    #[test]
    fn conflicting_identity_preserves_existing_project_files_and_publications() {
        let a = source();
        let path = a
            .service()
            .export(PROJECT, ExportOptions::default())
            .unwrap();
        let b = Workspace::new(PROJECT, "Existing research");
        b.store
            .publish(PROJECT, "sum.txt", "text/plain", None, b"original")
            .unwrap();
        let dir = b.store.bundle_export_dir(PROJECT).unwrap();
        fs::write(dir.join("existing"), b"intact").unwrap();
        b.store.create_project(ACTIVE, "Receiving lab").unwrap();
        let preview = b.service().import_preview(ACTIVE, &path).unwrap();
        assert!(preview.conflict);
        assert_eq!(
            b.service()
                .import_atomic(ACTIVE, PROJECT, &path, &approval(&preview))
                .unwrap_err()
                .code,
            "bundle_conflict"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read(dir.join("existing")).unwrap(), b"intact");
        assert_eq!(
            b.store.publication(PROJECT, "sum.txt", 1).unwrap().1,
            b"original"
        );
        assert!(b.store.imported_bundle_manifest(PROJECT).unwrap().is_none());
    }

    #[test]
    fn credentials_block_preview_and_export_without_disclosure() {
        for marker in [
            ["sk", "-synthetic"].concat(),
            ["gho", "_synthetic"].concat(),
            ["ssh://user:", "synthetic@host"].concat(),
            ["-----BEGIN ", "RSA PRIVATE KEY-----"].concat(),
        ] {
            let a = source();
            a.store
                .publish(PROJECT, "notes.txt", "text/plain", None, marker.as_bytes())
                .unwrap();
            let service = a.service();
            for err in [
                service
                    .export_preview(PROJECT, ExportOptions::default())
                    .unwrap_err(),
                service
                    .export(PROJECT, ExportOptions::default())
                    .unwrap_err(),
            ] {
                assert_eq!(err.code, "bundle_secret");
                assert!(!err.message.contains(&marker));
            }
            assert!(a
                .store
                .bundle_source_dir(PROJECT, "bundles")
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn mismatched_scope_and_approval_leave_destination_unregistered() {
        let a = source();
        let path = a
            .service()
            .export(PROJECT, ExportOptions::default())
            .unwrap();
        let b = Workspace::new(ACTIVE, "Receiving lab");
        let preview = b.service().import_preview(ACTIVE, &path).unwrap();
        let approved = approval(&preview);
        assert_eq!(
            b.service()
                .import_atomic(ACTIVE, "different", &path, &approved)
                .unwrap_err()
                .code,
            "bundle_approval"
        );
        assert_eq!(
            b.service()
                .import_atomic(
                    ACTIVE,
                    PROJECT,
                    &path,
                    &ImportApproval {
                        bundle_sha256: "0".repeat(64)
                    }
                )
                .unwrap_err()
                .code,
            "bundle_approval"
        );
        b.store.create_project("other", "Other project").unwrap();
        assert_eq!(
            b.service()
                .export_preview(ACTIVE, ExportOptions::default())
                .unwrap_err()
                .code,
            "project_mismatch"
        );
        assert_eq!(
            b.service().import_preview(ACTIVE, &path).unwrap_err().code,
            "project_mismatch"
        );
        assert!(b
            .service()
            .import_atomic(ACTIVE, PROJECT, &path, &approved)
            .is_err());
        assert!(b.store.require_project(PROJECT).is_err());
        assert!(!b.db.with_extension("v040").exists());
    }

    #[test]
    fn process_exit_after_rename_recovers_before_registration() {
        const CHILD_DB: &str = "ATHENA_DESKTOP_BUNDLE_CRASH_DB";
        const CHILD_BUNDLE: &str = "ATHENA_DESKTOP_BUNDLE_CRASH_FILE";
        if let Some(db) = std::env::var_os(CHILD_DB) {
            let store = DesktopStore::open_existing(Path::new(&db)).unwrap();
            let path = PathBuf::from(std::env::var_os(CHILD_BUNDLE).unwrap());
            let preview = bundle::preview_bundle(&path).unwrap();
            let approved = ImportApproval {
                bundle_sha256: preview.bundle_sha256,
            };
            store
                .import_desktop_bundle(ACTIVE, PROJECT, &path, &approved, notebook_filename, || {
                    std::process::exit(86)
                })
                .unwrap();
            panic!("missed interruption");
        }
        let a = source();
        let path = a
            .service()
            .export(PROJECT, ExportOptions::default())
            .unwrap();
        let b = Workspace::new(ACTIVE, "Receiving lab");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "native::research_bundle::tests::process_exit_after_rename_recovers_before_registration"])
            .env(CHILD_DB,&b.db).env(CHILD_BUNDLE,&path).status().unwrap();
        assert_eq!(result.code(), Some(86));
        assert!(b.db.with_extension("v040").join(PROJECT).is_dir());
        assert!(b.store.require_project(PROJECT).is_err());
        let preview = b.service().import_preview(ACTIVE, &path).unwrap();
        assert!(!preview.conflict);
        b.service()
            .import_atomic(ACTIVE, PROJECT, &path, &approval(&preview))
            .unwrap();
        assert_eq!(b.store.publication(PROJECT, "sum.txt", 1).unwrap().1, b"21");
        assert_eq!(
            fs::read_dir(b.db.with_extension("v040")).unwrap().count(),
            1
        );
    }
}
