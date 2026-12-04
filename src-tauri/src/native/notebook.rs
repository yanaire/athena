//! Project-scoped scientific notebook IPC. The POSIX worker runs trusted host code.
#![forbid(unsafe_code)]
// Wave 8 registers these commands in the central invoke handler.
#![allow(dead_code)]

use super::{host, require_selected_project, unavailable, NativeHost, Result, Selection, WINDOW};
use athena_core::{
    v040::{KernelRef, NotebookRef},
    EngineError,
};
use athena_runtime::CancellationToken;
use athena_storage::publication::Receipt;
use athena_tooling::notebook::{
    CellKind, CellOutput, Environment, NotebookCell, NotebookDocument, PythonKernelSession, Stream,
    Variable,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufWriter, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::Duration,
};
use tauri::{AppHandle, Emitter, EventTarget, Manager};
use uuid::Uuid;

const DOCUMENT_BYTES: usize = 32 * 1024 * 1024;
const STREAM_EVENT: &str = "athena-notebook-stream";

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_notebook", message)
}
fn storage() -> EngineError {
    EngineError::new(
        "notebook_storage",
        "Cannot access private notebook storage.",
    )
}
fn no_kernel() -> EngineError {
    EngineError::new(
        "kernel_not_started",
        "Start a local host kernel for this notebook.",
    )
}
fn cancelled() -> EngineError {
    EngineError::new("cancelled", "The notebook's project selection ended.")
}
fn segment(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(invalid(
            "Expected a notebook identifier of 1–64 ASCII letters, digits, hyphens or underscores.",
        ));
    }
    Ok(())
}

// The store validates each existing component. Bootstrap one private component
// at a time and reject links before using that component as a parent.
fn directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(path);
    match created {
        Ok(()) => Ok(()),
        Err(e)
            if e.kind() == ErrorKind::AlreadyExists
                && fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(())
        }
        _ => Err(storage()),
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KernelTrustBoundary {
    LocalHostPython,
    WasiSandbox,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KernelChoice {
    #[serde(flatten)]
    kernel: KernelRef,
    trust_boundary: KernelTrustBoundary,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct KernelGrant {
    kernel_id: String,
    trust_boundary: KernelTrustBoundary,
    approve_local_host: bool,
    seed: u32,
}
impl KernelGrant {
    fn check(&self) -> Result<()> {
        if self.approve_local_host && self.trust_boundary == KernelTrustBoundary::LocalHostPython {
            Ok(())
        } else {
            Err(EngineError::new(
                "kernel_approval_required",
                "Explicit local host Python approval is required.",
            ))
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CellInput {
    cell_id: String,
    kind: CellKind,
    source: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Edition {
    notebook_ref: NotebookRef,
    document: NotebookDocument,
}
impl Edition {
    fn new(document: NotebookDocument) -> Result<Self> {
        Ok(Self {
            notebook_ref: document.notebook_ref()?,
            document,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExecuteCell {
    pin: NotebookRef,
    cell_id: String,
    cell_version: u64,
    request_id: String,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaveCell {
    pin: NotebookRef,
    cell_id: String,
    cell_version: u64,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Restore {
    pin: NotebookRef,
    version: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OutputPin {
    pin: NotebookRef,
    cell_id: String,
    output_index: usize,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DatasetInput {
    pin: NotebookRef,
    dataset_id: String,
    version: i64,
    sha256: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttachedDataset {
    project_id: String,
    notebook_id: String,
    dataset_id: String,
    version: i64,
    sha256: String,
    relative_path: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chunk<'a> {
    project_id: &'a str,
    notebook_id: &'a str,
    request_id: &'a str,
    cell_id: &'a str,
    stream: Stream,
    text: &'a str,
}

#[derive(Default)]
struct Slot {
    lifetime: CancellationToken,
    kernel: Mutex<Option<PythonKernelSession>>,
    // Independent of the session mutex held throughout blocking execution.
    running: Mutex<Option<CancellationToken>>,
}
impl Slot {
    fn ensure_active(&self) -> Result<()> {
        if self.lifetime.is_cancelled() {
            return Err(cancelled());
        }
        Ok(())
    }
    fn available(&self) -> Result<MutexGuard<'_, Option<PythonKernelSession>>> {
        let kernel = self.kernel.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => {
                EngineError::new("notebook_busy", "Another notebook operation is running.")
            }
            TryLockError::Poisoned(_) => unavailable(),
        })?;
        self.ensure_active()?;
        Ok(kernel)
    }
    fn interrupt(&self) -> Result<()> {
        if let Some(token) = self.running.lock().map_err(|_| unavailable())?.as_ref() {
            token.cancel();
        }
        Ok(())
    }
    fn shutdown(&self) -> Result<()> {
        self.interrupt()?;
        if let Some(mut kernel) = self.kernel.lock().map_err(|_| unavailable())?.take() {
            kernel.shutdown();
        }
        Ok(())
    }
}

#[derive(Default)]
struct ProjectPool {
    project: Option<String>,
    lifetime: CancellationToken,
    slots: HashMap<String, Arc<Slot>>,
}

impl ProjectPool {
    fn shutdown(self) {
        self.lifetime.cancel();
        for slot in self.slots.values() {
            let _ = slot.shutdown();
        }
    }
}

pub(super) struct ProjectKernels(Mutex<Option<ProjectPool>>);

impl Default for ProjectKernels {
    fn default() -> Self {
        Self(Mutex::new(Some(ProjectPool::default())))
    }
}

impl ProjectKernels {
    pub(super) fn change_selection<T>(
        &self,
        change: impl FnOnce() -> Result<(T, Selection)>,
    ) -> Result<(T, Selection)> {
        // Keep the previous pool closed through disposal, even if the next selection returns to it.
        let mut pool = self.0.lock().map_err(|_| unavailable())?;
        let (value, selection) = change()?;
        if let Some(pool) = pool.as_mut() {
            if pool.project.is_some() && pool.project != selection.selected_project_id {
                std::mem::take(pool).shutdown();
            }
        }
        Ok((value, selection))
    }

    fn shutdown_all(&self) {
        if let Ok(mut pool) = self.0.lock() {
            if let Some(pool) = pool.take() {
                pool.shutdown();
            }
        }
    }
}

impl Drop for ProjectKernels {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

pub(crate) struct NotebookService {
    host: Arc<NativeHost>,
    root: PathBuf,
}

impl NotebookService {
    pub(crate) fn new(host: Arc<NativeHost>, database: &Path) -> Self {
        Self {
            host,
            root: database.with_extension("v040"),
        }
    }
    fn selected(&self, project: &str) -> Result<()> {
        require_selected_project(&self.host.store, project)
    }
    fn project_dir(&self, project: &str) -> Result<PathBuf> {
        self.selected(project)?;
        segment(project)?;
        let project_dir = self.root.join(project);
        for path in [&self.root, &project_dir, &project_dir.join("notebooks")] {
            directory(path)?;
        }
        self.host.store.v040_project_dir(project, "notebooks")
    }
    fn path(&self, project: &str, id: &str) -> Result<PathBuf> {
        segment(id)?;
        Ok(self.project_dir(project)?.join(format!("book-{id}.json")))
    }
    fn slot(&self, project: &str, id: &str) -> Result<Arc<Slot>> {
        let mut pool = self
            .host
            .notebook_kernels
            .0
            .lock()
            .map_err(|_| unavailable())?;
        let pool = pool.as_mut().ok_or_else(unavailable)?;
        let path = self.path(project, id)?;
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
            return Err(invalid("Notebook unavailable in the selected project."));
        }
        if pool.project.as_deref() != Some(project) {
            std::mem::take(pool).shutdown();
            pool.project = Some(project.into());
        }
        Ok(pool
            .slots
            .entry(id.into())
            .or_insert_with(|| {
                Arc::new(Slot {
                    lifetime: pool.lifetime.child_token(),
                    ..Slot::default()
                })
            })
            .clone())
    }
    fn read(&self, project: &str, id: &str) -> Result<Edition> {
        let path = self.path(project, id)?;
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Err(invalid("Notebook unavailable in the selected project."));
        }
        let mut options = File::options();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(&path).map_err(|_| storage())?;
        let meta = file.metadata().map_err(|_| storage())?;
        if !meta.is_file() || meta.len() > DOCUMENT_BYTES as u64 {
            return Err(invalid("Invalid notebook file or size."));
        }
        let mut bytes = Vec::new();
        file.take(DOCUMENT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| storage())?;
        if bytes.len() > DOCUMENT_BYTES {
            return Err(invalid("Notebook exceeds 32 MiB."));
        }
        let doc: NotebookDocument =
            serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid notebook JSON."))?;
        if doc.project_id != project || doc.notebook_id != id {
            return Err(invalid("Persisted notebook identity mismatch."));
        }
        Edition::new(doc)
    }
    fn pinned(&self, project: &str, id: &str, pin: &NotebookRef) -> Result<Edition> {
        let edition = self.read(project, id)?;
        if &edition.notebook_ref != pin {
            return Err(EngineError::new(
                "stale_notebook",
                "Reopen the current notebook edition.",
            ));
        }
        Ok(edition)
    }
    fn save(&self, doc: NotebookDocument, create: bool) -> Result<Edition> {
        let edition = Edition::new(doc)?;
        let doc = &edition.document;
        let path = self.path(&doc.project_id, &doc.notebook_id)?;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(storage)?)
            .map_err(|_| storage())?;
        {
            let mut writer = BufWriter::new(tmp.as_file_mut());
            serde_json::to_writer(&mut writer, doc).map_err(|_| storage())?;
            writer.flush().map_err(|_| storage())?;
        }
        if tmp.as_file().metadata().map_err(|_| storage())?.len() > DOCUMENT_BYTES as u64 {
            return Err(invalid("Notebook with history exceeds 32 MiB."));
        }
        tmp.as_file().sync_all().map_err(|_| storage())?;
        self.selected(&doc.project_id)?;
        if create {
            tmp.persist_noclobber(&path).map_err(|err| {
                if err.error.kind() == ErrorKind::AlreadyExists {
                    EngineError::new(
                        "notebook_exists",
                        "A notebook with this identity already exists.",
                    )
                } else {
                    storage()
                }
            })?;
        } else {
            tmp.persist(&path).map_err(|_| storage())?;
        }
        #[cfg(unix)]
        File::open(path.parent().ok_or_else(storage)?)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| storage())?;
        Ok(edition)
    }

    pub(crate) fn create(
        &self,
        project: &str,
        id: Option<String>,
        cells: Vec<CellInput>,
    ) -> Result<Edition> {
        let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
        self.path(project, &id)?;
        let cells = cells
            .into_iter()
            .map(|c| NotebookCell::new(&c.cell_id, c.kind, &c.source))
            .collect();
        self.save(NotebookDocument::new(project, &id, cells), true)
    }
    pub(crate) fn open(&self, project: &str, id: &str) -> Result<Edition> {
        let edition = self.read(project, id)?;
        self.selected(project)?;
        Ok(edition)
    }

    fn edit(
        &self,
        project: &str,
        id: &str,
        pin: &NotebookRef,
        update: impl FnOnce(&mut NotebookDocument) -> Result<()>,
    ) -> Result<Edition> {
        let slot = self.slot(project, id)?;
        // Serialize selection changes, kernel execution and notebook edits through publication.
        let _selection = self
            .host
            .notebook_kernels
            .0
            .lock()
            .map_err(|_| unavailable())?;
        let _kernel = slot.available()?;
        let mut doc = self.pinned(project, id, pin)?.document;
        update(&mut doc)?;
        self.save(doc, false)
    }

    pub(crate) fn save_cell(&self, project: &str, id: &str, cell: SaveCell) -> Result<Edition> {
        segment(&cell.cell_id)?;
        if cell.source.len() > DOCUMENT_BYTES {
            return Err(invalid("Notebook cell source exceeds 32 MiB."));
        }
        self.edit(project, id, &cell.pin, |doc| {
            doc.edit_cell_source(&cell.cell_id, cell.cell_version, cell.source)
        })
    }

    pub(crate) fn add_cell(
        &self,
        project: &str,
        id: &str,
        pin: &NotebookRef,
        kind: CellKind,
    ) -> Result<Edition> {
        self.edit(project, id, pin, |doc| {
            doc.snapshot()?;
            doc.current
                .cells
                .push(NotebookCell::new(&Uuid::new_v4().to_string(), kind, ""));
            Ok(())
        })
    }

    pub(crate) fn list(&self, project: &str) -> Result<Vec<NotebookRef>> {
        let mut refs = vec![];
        for entry in fs::read_dir(self.project_dir(project)?).map_err(|_| storage())? {
            let name = entry.map_err(|_| storage())?.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|n| n.strip_prefix("book-"))
                .and_then(|n| n.strip_suffix(".json"))
            {
                refs.push(self.read(project, id)?.notebook_ref);
            }
        }
        refs.sort_by(|a, b| a.notebook_id.cmp(&b.notebook_id));
        self.selected(project)?;
        Ok(refs)
    }
    pub(crate) fn import_ipynb(
        &self,
        project: &str,
        id: Option<String>,
        ipynb: &str,
    ) -> Result<Edition> {
        self.selected(project)?;
        if ipynb.len() > DOCUMENT_BYTES {
            return Err(invalid("Import exceeds 32 MiB."));
        }
        let value: Value =
            serde_json::from_str(ipynb).map_err(|_| invalid("Invalid Jupyter JSON."))?;
        let id = id
            .or_else(|| {
                value
                    .pointer("/metadata/athena/notebook_id")?
                    .as_str()
                    .map(String::from)
            })
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        segment(&id)?;
        let doc = NotebookDocument::from_ipynb(&value, project, &id)?;
        let pin = doc.notebook_ref()?;
        match self.save(doc, true) {
            Err(e) if e.code == "notebook_exists" => self.pinned(project, &id, &pin),
            result => result,
        }
    }
    pub(crate) fn export_ipynb(&self, project: &str, id: &str) -> Result<Value> {
        self.open(project, id)?.document.to_ipynb()
    }

    pub(crate) fn attach_dataset(
        &self,
        project: &str,
        id: &str,
        input: &DatasetInput,
    ) -> Result<AttachedDataset> {
        #[cfg(not(unix))]
        {
            let _ = (project, id, input);
            Err(EngineError::new(
                "notebook_input_unsupported",
                "Dataset attachment requires a supported local Python notebook.",
            ))
        }
        #[cfg(unix)]
        {
            use athena_storage::{
                notebook_input::MAX_INPUT_BYTES, DatasetFormat, ScientificBlobStore, StoreQuota,
            };
            use std::sync::atomic::AtomicBool;

            let slot = self.slot(project, id)?;
            self.pinned(project, id, &input.pin)?;
            let blobs = ScientificBlobStore::open_with_helper(
                &self
                    .host
                    .migration_backups
                    .with_file_name("scientific-blobs"),
                StoreQuota::default(),
                self.host.windows_storage_helper.as_deref(),
            )?;
            let entry = blobs
                .registry()
                .get(project, &input.dataset_id, input.version)?;
            if entry.blob.project_id != project || entry.blob.sha256 != input.sha256 {
                return Err(invalid("Dataset edition or digest changed."));
            }
            if entry.blob.size_bytes > MAX_INPUT_BYTES {
                return Err(EngineError::new(
                    "notebook_input_quota",
                    "Each notebook input can contain up to 16 MiB.",
                ));
            }
            let extension = match entry.format {
                Some(DatasetFormat::Csv) => "csv",
                Some(DatasetFormat::Nifti) => "nii",
                _ => "bin",
            };
            let name = format!(
                "dataset-{}-v{}.{extension}",
                entry.dataset_id, entry.version
            );
            let mut bytes = Vec::with_capacity(entry.blob.size_bytes as usize);
            blobs.backup(project, &input.sha256, &mut bytes, &AtomicBool::new(false))?;

            // Match the project-switch lock order and keep the edition pinned through publication.
            let _selection = self
                .host
                .notebook_kernels
                .0
                .lock()
                .map_err(|_| unavailable())?;
            let _kernel = slot.available()?;
            self.pinned(project, id, &input.pin)?;
            self.host
                .store
                .write_notebook_input(project, id, &name, &bytes)?;
            Ok(AttachedDataset {
                project_id: project.into(),
                notebook_id: id.into(),
                dataset_id: entry.dataset_id,
                version: entry.version,
                sha256: input.sha256.clone(),
                relative_path: format!("inputs/{name}"),
            })
        }
    }

    pub(crate) fn kernels(&self, project: &str) -> Result<Vec<KernelChoice>> {
        self.discover_kernels(project, &CancellationToken::new())
    }
    fn discover_kernels(
        &self,
        project: &str,
        _cancel: &CancellationToken,
    ) -> Result<Vec<KernelChoice>> {
        self.selected(project)?;
        #[cfg(unix)]
        let choices = athena_tooling::notebook::discover_python_kernels_with_cancel(_cancel)
            .into_iter()
            .filter(|k| k.runtime_kind == athena_core::v040::KernelRuntimeKind::LocalPython)
            .map(|kernel| KernelChoice {
                kernel,
                trust_boundary: KernelTrustBoundary::LocalHostPython,
            })
            .collect();
        #[cfg(not(unix))]
        let choices = Vec::new();
        self.selected(project)?;
        Ok(choices)
    }
    fn kernel_start(
        &self,
        project: &str,
        id: &str,
        grant: &KernelGrant,
        slot: &Slot,
    ) -> Result<Environment> {
        grant.check()?;
        let mut session = slot.available()?;
        self.read(project, id)?;
        if session.as_ref().is_some_and(|k| k.process_id().is_some()) {
            return Err(EngineError::new(
                "kernel_active",
                "This notebook already has a kernel.",
            ));
        }
        let kernels = self.discover_kernels(project, &slot.lifetime);
        slot.ensure_active()?;
        let kernel = kernels?
            .into_iter()
            .find(|k| k.kernel.kernel_id == grant.kernel_id)
            .ok_or_else(|| invalid("Select an available local Python kernel."))?
            .kernel;
        let dir = self.project_dir(project)?.join(format!("work-{id}"));
        directory(&dir)?;
        let worker = PythonKernelSession::start_with_cancel(
            &kernel,
            project,
            &dir,
            grant.seed,
            &slot.lifetime,
        )?;
        slot.ensure_active()?;
        self.selected(project)?;
        let environment = worker.environment().clone();
        *session = Some(worker);
        Ok(environment)
    }
    pub(crate) fn execute_cell(
        &self,
        project: &str,
        id: &str,
        cell: &ExecuteCell,
        mut emit: impl FnMut(Chunk<'_>),
    ) -> Result<Edition> {
        segment(&cell.request_id)?;
        let slot = self.slot(project, id)?;
        let mut running = slot.running.lock().map_err(|_| unavailable())?;
        let mut session = slot.available()?;
        let kernel = session.as_mut().ok_or_else(no_kernel)?;
        let mut doc = self.pinned(project, id, &cell.pin)?.document;
        if !doc.current.cells.iter().any(|c| {
            c.cell_id == cell.cell_id
                && c.cell_version == cell.cell_version
                && c.kind == CellKind::Code
        }) {
            return Err(invalid("Stale or unknown code cell."));
        }
        let cancel = slot.lifetime.child_token();
        *running = Some(cancel.clone());
        drop(running);
        let result = kernel.execute_document_cell_streaming(
            &mut doc,
            &cell.cell_id,
            Duration::from_millis(cell.timeout_ms.unwrap_or(30_000)),
            cancel.clone(),
            |stream, text| {
                if cancel.is_cancelled() || self.selected(project).is_err() {
                    cancel.cancel();
                } else {
                    emit(Chunk {
                        project_id: project,
                        notebook_id: id,
                        request_id: &cell.request_id,
                        cell_id: &cell.cell_id,
                        stream,
                        text,
                    });
                }
            },
        );
        slot.running.lock().map_err(|_| unavailable())?.take();
        result?;
        slot.ensure_active()?;
        self.save(doc, false)
    }
    pub(crate) fn interrupt(&self, project: &str, id: &str) -> Result<()> {
        self.slot(project, id)?.interrupt()
    }
    pub(crate) fn restart(&self, project: &str, id: &str) -> Result<Environment> {
        let slot = self.slot(project, id)?;
        let mut session = slot.available()?;
        let kernel = session.as_mut().ok_or_else(no_kernel)?;
        kernel.restart_with_cancel(&slot.lifetime)?;
        slot.ensure_active()?;
        self.selected(project)?;
        Ok(kernel.environment().clone())
    }
    pub(crate) fn shutdown(&self, project: &str, id: &str) -> Result<()> {
        self.slot(project, id)?.shutdown()
    }
    pub(crate) fn variables(&self, project: &str, id: &str) -> Result<Vec<Variable>> {
        let slot = self.slot(project, id)?;
        let variables = slot
            .available()?
            .as_mut()
            .ok_or_else(no_kernel)?
            .inspect_variables_with_cancel(&slot.lifetime)?;
        slot.ensure_active()?;
        self.selected(project)?;
        Ok(variables)
    }
    pub(crate) fn history(
        &self,
        project: &str,
        id: &str,
        restore: Option<Restore>,
    ) -> Result<Edition> {
        let Some(restore) = restore else {
            return self.open(project, id);
        };
        let slot = self.slot(project, id)?;
        let mut kernel = slot.available()?;
        let mut doc = self.pinned(project, id, &restore.pin)?.document;
        let mut restored = doc
            .history
            .iter()
            .find(|v| v.version == restore.version)
            .cloned()
            .ok_or_else(|| invalid("Unknown historical version."))?;
        doc.snapshot()?;
        restored.version = doc.current.version;
        doc.current = restored;
        let edition = self.save(doc, false)?;
        // Historical cells describe a different namespace. A fresh start requires approval.
        kernel.take();
        Ok(edition)
    }
    pub(crate) fn publish_artifact(
        &self,
        project: &str,
        id: &str,
        artifact: &OutputPin,
    ) -> Result<Receipt> {
        let doc = self.pinned(project, id, &artifact.pin)?.document;
        let output = doc
            .current
            .cells
            .iter()
            .find(|c| c.cell_id == artifact.cell_id)
            .and_then(|c| c.outputs.get(artifact.output_index))
            .filter(|o| o.sha256() == artifact.sha256)
            .ok_or_else(|| invalid("Unknown or changed notebook output."))?;
        let (media, ext) = match output {
            CellOutput::ImagePngBase64 { .. } => ("image/png", "png"),
            CellOutput::Text { .. } => ("text/plain", "txt"),
            CellOutput::Error { .. } | CellOutput::TableJson { .. } => ("application/json", "json"),
        };
        let bytes = output.artifact_bytes()?;
        let name = format!(
            "nb-{id}-{}-{}.{ext}",
            artifact.cell_id, artifact.output_index
        );
        self.selected(project)?;
        let receipt = self
            .host
            .store
            .publish(project, &name, media, None, &bytes)?;
        let (verified, _) = super::publications::verified_edition(
            &self.host.store,
            project,
            &name,
            receipt.version,
            output.sha256(),
        )?;
        Ok(verified)
    }
}

fn service(app: &AppHandle) -> Result<Arc<NotebookService>> {
    if app.try_state::<Arc<NotebookService>>().is_none() {
        let native = host(app)?;
        // startup_native opens this database beside NativeHost's migration directory.
        let database = native
            .migration_backups
            .with_file_name("athena-core.sqlite");
        let service = Arc::new(NotebookService::new(native, &database));
        let window = app.get_webview_window(WINDOW).ok_or_else(unavailable)?;
        if app.manage(service.clone()) {
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    service.host.notebook_kernels.shutdown_all();
                }
            });
        }
    }
    Ok(app.state::<Arc<NotebookService>>().inner().clone())
}
async fn blocking<T: Send + 'static>(
    app: &AppHandle,
    op: impl FnOnce(&NotebookService) -> Result<T> + Send + 'static,
) -> Result<T> {
    let svc = service(app)?;
    tauri::async_runtime::spawn_blocking(move || op(&svc))
        .await
        .map_err(|_| unavailable())?
}

#[tauri::command]
pub(crate) async fn native_notebook_create(
    app: AppHandle,
    project_id: String,
    notebook_id: Option<String>,
    cells: Vec<CellInput>,
) -> Result<Edition> {
    blocking(&app, move |s| s.create(&project_id, notebook_id, cells)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_open(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
) -> Result<Edition> {
    blocking(&app, move |s| s.open(&project_id, &notebook_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_list(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<NotebookRef>> {
    blocking(&app, move |s| s.list(&project_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_import_ipynb(
    app: AppHandle,
    project_id: String,
    notebook_id: Option<String>,
    ipynb: String,
) -> Result<Edition> {
    blocking(&app, move |s| {
        s.import_ipynb(&project_id, notebook_id, &ipynb)
    })
    .await
}
#[tauri::command]
pub(crate) async fn native_notebook_export_ipynb(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
) -> Result<Value> {
    blocking(&app, move |s| s.export_ipynb(&project_id, &notebook_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_attach_dataset(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    input: DatasetInput,
) -> Result<AttachedDataset> {
    blocking(&app, move |s| {
        s.attach_dataset(&project_id, &notebook_id, &input)
    })
    .await
}
#[tauri::command]
pub(crate) async fn native_notebook_kernels(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<KernelChoice>> {
    blocking(&app, move |s| s.kernels(&project_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_kernel_start(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    grant: KernelGrant,
) -> Result<Environment> {
    grant.check()?;
    let service = service(&app)?;
    let slot = service.slot(&project_id, &notebook_id)?;
    let confirmation = super::research_api::workflow::confirm(&app, format!(
        "Start local host Python for notebook {notebook_id} in project {project_id}?\nInterpreter: {}\nTrusted cells can access files, processes and the network as your OS account. This approval lasts for this kernel session.", grant.kernel_id
    ));
    tokio::select! {
        biased;
        _ = slot.lifetime.cancelled() => return Err(cancelled()),
        result = confirmation => result?,
    }
    tauri::async_runtime::spawn_blocking(move || {
        service.kernel_start(&project_id, &notebook_id, &grant, &slot)
    })
    .await
    .map_err(|_| unavailable())?
}
#[tauri::command]
pub(crate) async fn native_notebook_execute_cell(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    cell: ExecuteCell,
) -> Result<Edition> {
    let events = app.clone();
    blocking(&app, move |s| {
        s.execute_cell(&project_id, &notebook_id, &cell, |chunk| {
            let _ = events.emit_to(EventTarget::webview_window(WINDOW), STREAM_EVENT, chunk);
        })
    })
    .await
}
#[tauri::command]
pub(crate) async fn native_notebook_save_cell(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    cell: SaveCell,
) -> Result<Edition> {
    blocking(&app, move |s| s.save_cell(&project_id, &notebook_id, cell)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_add_cell(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    pin: NotebookRef,
    kind: CellKind,
) -> Result<Edition> {
    blocking(&app, move |s| {
        s.add_cell(&project_id, &notebook_id, &pin, kind)
    })
    .await
}
#[tauri::command]
pub(crate) async fn native_notebook_interrupt(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
) -> Result<()> {
    blocking(&app, move |s| s.interrupt(&project_id, &notebook_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_restart(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
) -> Result<Environment> {
    blocking(&app, move |s| s.restart(&project_id, &notebook_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_shutdown(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
) -> Result<()> {
    blocking(&app, move |s| s.shutdown(&project_id, &notebook_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_variables(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
) -> Result<Vec<Variable>> {
    blocking(&app, move |s| s.variables(&project_id, &notebook_id)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_history(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    restore: Option<Restore>,
) -> Result<Edition> {
    blocking(&app, move |s| s.history(&project_id, &notebook_id, restore)).await
}
#[tauri::command]
pub(crate) async fn native_notebook_publish_artifact(
    app: AppHandle,
    project_id: String,
    notebook_id: String,
    artifact: OutputPin,
) -> Result<Receipt> {
    blocking(&app, move |s| {
        s.publish_artifact(&project_id, &notebook_id, &artifact)
    })
    .await
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(unix)]
    use std::sync::OnceLock;
    use std::thread;

    const PROJECT: &str = "study";
    const BOOK: &str = "signals";
    struct Fixture {
        service: NotebookService,
        db: PathBuf,
        _temp: tempfile::TempDir,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let db = temp.path().join("private/athena-core.sqlite");
            let host = NativeHost::open(
                &db,
                super::super::test_storage_helper(),
                "http://127.0.0.1:11434",
            )
            .unwrap();
            host.store.create_project("other", "Other").unwrap();
            host.store.create_project(PROJECT, "Study").unwrap();
            Self {
                service: NotebookService::new(host, &db),
                db,
                _temp: temp,
            }
        }
        fn book(&self, id: &str, sources: &[(&str, &str)]) -> Edition {
            let cells = sources
                .iter()
                .map(|&(name, source)| CellInput {
                    cell_id: name.into(),
                    kind: CellKind::Code,
                    source: source.into(),
                })
                .collect();
            self.service
                .create(PROJECT, Some(id.into()), cells)
                .unwrap()
        }
        #[cfg(unix)]
        fn start(&self, id: &str, grant: &KernelGrant) -> Environment {
            self.start_for(id, grant).unwrap()
        }
        fn start_for(&self, id: &str, grant: &KernelGrant) -> Result<Environment> {
            let slot = self.service.slot(PROJECT, id)?;
            self.service.kernel_start(PROJECT, id, grant, &slot)
        }
        #[cfg(unix)]
        fn run(&self, id: &str, name: &str) -> Result<Edition> {
            let edition = self.service.open(PROJECT, id)?;
            self.service
                .execute_cell(PROJECT, id, &request(&edition, name), |_| {})
        }
        #[cfg(unix)]
        fn pid(&self, id: &str) -> u32 {
            self.service
                .slot(PROJECT, id)
                .unwrap()
                .available()
                .unwrap()
                .as_ref()
                .unwrap()
                .process_id()
                .unwrap()
        }
    }
    fn request(edition: &Edition, name: &str) -> ExecuteCell {
        ExecuteCell {
            pin: edition.notebook_ref.clone(),
            cell_id: name.into(),
            cell_version: edition
                .document
                .current
                .cells
                .iter()
                .find(|c| c.cell_id == name)
                .unwrap()
                .cell_version,
            request_id: Uuid::new_v4().to_string(),
            timeout_ms: Some(25_000),
        }
    }

    #[test]
    fn editing_and_adding_cells_use_the_current_pin_and_preserve_history() {
        use athena_tooling::notebook::CellExecution;

        let f = Fixture::new();
        let s = &f.service;
        let mut doc = f.book(BOOK, &[("edit", "40+2"), ("keep", "42")]).document;
        for (index, name) in ["edit", "keep"].into_iter().enumerate() {
            doc.record_execution(
                name,
                CellExecution {
                    execution_count: index as u64 + 1,
                    outputs: vec![CellOutput::Text {
                        stream: Stream::Result,
                        text: "42".into(),
                        sha256: "73475cb40a568e8da8a045ced110137e159f890ac4da883b6b17dc651b3a8049"
                            .into(),
                    }],
                    environment: Environment {
                        python_version: "3.12".into(),
                        package_versions: Default::default(),
                    },
                    seed: 1729,
                },
            )
            .unwrap();
        }
        let mut existing_note = NotebookCell::new("existing-note", CellKind::Markdown, "");
        existing_note.artifact_refs = doc.current.cells[1].artifact_refs.clone();
        doc.current.cells.push(existing_note.clone());
        let executed = s.save(doc, false).unwrap();
        let notes = s
            .add_cell(PROJECT, BOOK, &executed.notebook_ref, CellKind::Markdown)
            .unwrap();
        let note = &notes.document.current.cells[3];
        assert_eq!(note.kind, CellKind::Markdown);
        assert_eq!(note.cell_version, 1);
        assert!(note.source.is_empty());
        assert_eq!(
            notes.document.history.last(),
            Some(&executed.document.current)
        );
        assert_eq!(
            s.add_cell(PROJECT, BOOK, &executed.notebook_ref, CellKind::Code)
                .unwrap_err()
                .code,
            "stale_notebook"
        );
        assert_eq!(
            s.add_cell("other", BOOK, &notes.notebook_ref, CellKind::Code)
                .unwrap_err()
                .code,
            "project_mismatch"
        );

        let change = || SaveCell {
            pin: notes.notebook_ref.clone(),
            cell_id: "edit".into(),
            cell_version: 1,
            source: "6*7".into(),
        };
        let slot = s.slot(PROJECT, BOOK).unwrap();
        let busy = slot.available().unwrap();
        assert_eq!(
            s.save_cell(PROJECT, BOOK, change()).unwrap_err().code,
            "notebook_busy"
        );
        drop(busy);
        let edited = s.save_cell(PROJECT, BOOK, change()).unwrap();
        let changed = &edited.document.current.cells[0];
        assert_eq!(changed.source, "6*7");
        assert_eq!(changed.cell_version, 2);
        assert_eq!(changed.execution_count, None);
        assert!(changed.outputs.is_empty() && changed.artifact_refs.is_empty());
        assert_eq!(
            edited.document.current.cells[1],
            executed.document.current.cells[1]
        );
        assert_eq!(
            edited.document.history.last(),
            Some(&notes.document.current)
        );
        assert_eq!(
            s.save_cell(PROJECT, BOOK, change()).unwrap_err().code,
            "stale_notebook"
        );
        assert!(s
            .save_cell(
                PROJECT,
                BOOK,
                SaveCell {
                    pin: edited.notebook_ref.clone(),
                    ..change()
                },
            )
            .is_err());

        let edited_notes = s
            .save_cell(
                PROJECT,
                BOOK,
                SaveCell {
                    pin: edited.notebook_ref,
                    cell_id: existing_note.cell_id,
                    cell_version: 1,
                    source: "# Notes\n\nDetails".into(),
                },
            )
            .unwrap();
        let added_code = s
            .add_cell(PROJECT, BOOK, &edited_notes.notebook_ref, CellKind::Code)
            .unwrap();
        assert_eq!(
            added_code.document.current.cells[2].source,
            "# Notes\n\nDetails"
        );
        assert_eq!(
            added_code.document.current.cells[2].artifact_refs,
            existing_note.artifact_refs
        );
        let code = added_code.document.current.cells.last().unwrap();
        assert_eq!(
            (code.kind, code.cell_version, code.source.as_str()),
            (CellKind::Code, 1, "")
        );
        assert_eq!(s.open(PROJECT, BOOK).unwrap().document, added_code.document);
        assert_eq!(
            s.variables(PROJECT, BOOK).unwrap_err().code,
            "kernel_not_started"
        );
    }

    #[cfg(unix)]
    fn dataset_fixture(s: &NotebookService, project: &str) -> Result<athena_storage::DatasetEntry> {
        use athena_storage::{DatasetFormat, ScientificBlobStore, StoreQuota};
        let blobs = ScientificBlobStore::open(
            &s.host.migration_backups.with_file_name("scientific-blobs"),
            StoreQuota::default(),
        )?;
        let blob = blobs.import(
            project,
            "text/csv",
            &b"sample\n9\n"[..],
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        blobs.registry().register_with_format(
            project,
            "observations",
            &blob.sha256,
            Some(DatasetFormat::Csv),
        )
    }

    #[cfg(unix)]
    #[test]
    fn dataset_attachment_requires_current_pins_and_publishes_noclobber() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let f = Fixture::new();
        let edition = f.book(BOOK, &[]);
        let registered = dataset_fixture(&f.service, PROJECT).unwrap();
        let mut pin = DatasetInput {
            pin: edition.notebook_ref,
            dataset_id: registered.dataset_id,
            version: registered.version,
            sha256: registered.blob.sha256.clone(),
        };
        let dir =
            f.db.with_extension("v040")
                .join(PROJECT)
                .join("notebooks")
                .join(format!("work-{BOOK}"));
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), &dir).unwrap();
        assert!(f.service.attach_dataset(PROJECT, BOOK, &pin).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        fs::remove_file(&dir).unwrap();

        pin.pin.version += 1;
        assert_eq!(
            f.service
                .attach_dataset(PROJECT, BOOK, &pin)
                .err()
                .unwrap()
                .code,
            "stale_notebook"
        );
        pin.pin.version -= 1;
        pin.sha256 = "0".repeat(64);
        assert!(f.service.attach_dataset(PROJECT, BOOK, &pin).is_err());
        pin.sha256 = registered.blob.sha256;
        f.service
            .host
            .change_selection(|store| store.select_project("other"))
            .unwrap();
        assert!(f.service.attach_dataset(PROJECT, BOOK, &pin).is_err());
        f.service
            .host
            .change_selection(|store| store.select_project(PROJECT))
            .unwrap();
        assert!(!dir.exists());

        let input = f.service.attach_dataset(PROJECT, BOOK, &pin).unwrap();
        let path = dir.join(input.relative_path);
        assert_eq!(fs::read(&path).unwrap(), b"sample\n9\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o400
        );
        assert_eq!(
            f.service
                .attach_dataset(PROJECT, BOOK, &pin)
                .err()
                .unwrap()
                .code,
            "notebook_input_exists"
        );

        fs::remove_file(&path).unwrap();
        let sentinel = outside.path().join("sentinel");
        fs::write(&sentinel, b"unchanged").unwrap();
        symlink(&sentinel, &path).unwrap();
        assert!(f.service.attach_dataset(PROJECT, BOOK, &pin).is_err());
        assert_eq!(fs::read(sentinel).unwrap(), b"unchanged");
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        fs::remove_file(&path).unwrap();

        let quota_fixture = path.with_file_name("dataset-quota-v1.bin");
        File::create(&quota_fixture)
            .unwrap()
            .set_len(32 * 1024 * 1024)
            .unwrap();
        assert_eq!(
            f.service
                .attach_dataset(PROJECT, BOOK, &pin)
                .err()
                .unwrap()
                .code,
            "notebook_input_quota"
        );
        assert!(!path.exists());
        fs::remove_file(quota_fixture).unwrap();
        let stage = path.with_file_name(".dataset-stage.tmp");
        fs::write(&stage, b"interrupted staging").unwrap();
        f.service.attach_dataset(PROJECT, BOOK, &pin).unwrap();
        assert!(!stage.exists());
        assert_eq!(fs::read(path).unwrap(), b"sample\n9\n");
    }

    #[cfg(unix)]
    fn live(packages: &[&str]) -> Option<KernelGrant> {
        use athena_tooling::notebook::{discover_python_environments, PythonEnvironment};
        static ENVS: OnceLock<Vec<PythonEnvironment>> = OnceLock::new();
        let envs = ENVS.get_or_init(discover_python_environments);
        let Some(env) = envs.iter().find(|e| {
            packages
                .iter()
                .all(|p| e.environment.package_versions.contains_key(*p))
        }) else {
            assert_ne!(
                std::env::var("ATHENA_REQUIRE_LIVE_SCIENCE").as_deref(),
                Ok("1"),
                "Missing live Python or required packages {packages:?}"
            );
            eprintln!("SKIPPED live notebook fixture: missing Python or {packages:?}");
            return None;
        };
        Some(KernelGrant {
            kernel_id: env.kernel.kernel_id.clone(),
            trust_boundary: KernelTrustBoundary::LocalHostPython,
            approve_local_host: true,
            seed: 1729,
        })
    }
    #[cfg(unix)]
    fn reaped(pid: u32) {
        #[cfg(target_os = "linux")]
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "Worker {pid} still present"
        );
        #[cfg(target_os = "macos")]
        {
            let result = std::process::Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .env("LC_ALL", "C")
                .output()
                .unwrap();
            assert!(
                !result.status.success()
                    && String::from_utf8_lossy(&result.stderr).contains("No such process"),
                "Worker {pid} still present: {result:?}"
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = pid;
    }

    #[test]
    #[cfg(unix)]
    fn scientific_flow_and_verified_publications() {
        let Some(grant) = live(&["numpy", "scipy", "matplotlib", "pandas"]) else {
            return;
        };
        let f = Fixture::new();
        let initial = f.book(
            BOOK,
            &[(
                "filter",
                r#"import os, numpy as np, pandas as pd
from scipy.signal import butter, sosfiltfilt
import matplotlib.pyplot as plt
t = np.arange(1000) / 1000
clean = np.sin(2*np.pi*10*t)
raw = clean + np.sin(2*np.pi*150*t)
filtered = sosfiltfilt(butter(4, 40, fs=1000, output="sos"), raw)
assert np.mean((filtered-clean)**2) < 0.01
assert plt.get_backend().lower() == "agg"
os.write(1,b"filtered")
os.write(2,b"measured")
plt.plot(t[:100], filtered[:100])
df = pd.DataFrame({"samples": [len(filtered)], "peak": [float(filtered.max())]})
df"#,
            )],
        );
        let env = f.start(BOOK, &grant);
        assert!(f
            .service
            .kernels(PROJECT)
            .unwrap()
            .iter()
            .all(|k| k.trust_boundary == KernelTrustBoundary::LocalHostPython));
        let mut streams = Vec::new();
        let edition = f
            .service
            .execute_cell(PROJECT, BOOK, &request(&initial, "filter"), |c| {
                assert_eq!(
                    (c.project_id, c.notebook_id, c.cell_id),
                    (PROJECT, BOOK, "filter")
                );
                streams.push((c.stream, c.text.to_owned()));
            })
            .unwrap();
        assert!(streams.contains(&(Stream::Stdout, "filtered".into())));
        assert!(streams.contains(&(Stream::Stderr, "measured".into())));
        let cell = &edition.document.current.cells[0];
        assert_eq!(cell.execution_count, Some(1));
        let mut types = Vec::new();
        for (i, o) in cell.outputs.iter().enumerate() {
            let bytes = o.artifact_bytes().unwrap();
            if let CellOutput::TableJson { table, .. } = o {
                assert_eq!(table.data[0][0], 1000);
            }
            let receipt = f
                .service
                .publish_artifact(
                    PROJECT,
                    BOOK,
                    &OutputPin {
                        pin: edition.notebook_ref.clone(),
                        cell_id: cell.cell_id.clone(),
                        output_index: i,
                        sha256: o.sha256().into(),
                    },
                )
                .unwrap();
            assert_eq!(receipt.sha256, cell.artifact_refs[i].sha256);
            assert_eq!(
                f.service
                    .host
                    .store
                    .publication(PROJECT, &receipt.name, receipt.version)
                    .unwrap()
                    .1,
                bytes
            );
            if receipt.media_type == "image/png" {
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                println!("Agg PNG {} bytes SHA-256 {}", bytes.len(), receipt.sha256);
            }
            types.push(receipt.media_type);
        }
        assert!(types.iter().any(|t| t == "image/png"));
        assert!(types.iter().any(|t| t == "application/json"));
        assert!(f
            .service
            .variables(PROJECT, BOOK)
            .unwrap()
            .iter()
            .any(|v| v.name == "df" && v.shape.as_deref() == Some(&[1, 2])));
        let exported = f.service.export_ipynb(PROJECT, BOOK).unwrap();
        assert_eq!(exported["nbformat"], 4);
        assert_eq!(
            f.service
                .import_ipynb(PROJECT, None, &exported.to_string())
                .unwrap()
                .document,
            edition.document
        );
        assert_eq!(
            f.service.list(PROJECT).unwrap(),
            vec![edition.notebook_ref.clone()]
        );
        assert_eq!(
            f.service
                .history(PROJECT, BOOK, None)
                .unwrap()
                .document
                .history[0],
            initial.document.current
        );
        let restored = f
            .service
            .history(
                PROJECT,
                BOOK,
                Some(Restore {
                    pin: edition.notebook_ref.clone(),
                    version: 1,
                }),
            )
            .unwrap();
        assert_eq!(restored.document.current.version, 3);
        assert!(restored.document.current.cells[0].outputs.is_empty());
        assert_eq!(restored.document.history[1], edition.document.current);
        assert_eq!(
            f.service.variables(PROJECT, BOOK).unwrap_err().code,
            "kernel_not_started"
        );
        println!(
            "{} Python {} {:?}; {} verified output receipts",
            grant.kernel_id,
            env.python_version,
            env.package_versions,
            types.len()
        );
    }

    #[test]
    #[cfg(unix)]
    fn dead_worker_recovers_on_restart_and_on_new_start() {
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        f.book(
            BOOK,
            &[
                ("crash", "import os\nos._exit(1)"),
                ("ok", "sentinel = 42\nsentinel"),
            ],
        );
        f.start(BOOK, &grant);
        for explicit_restart in [true, false] {
            let old = f.pid(BOOK);
            let before = f.service.open(PROJECT, BOOK).unwrap().notebook_ref;
            assert_eq!(f.run(BOOK, "crash").unwrap_err().code, "kernel_transport");
            reaped(old);
            assert_eq!(f.service.open(PROJECT, BOOK).unwrap().notebook_ref, before);
            if explicit_restart {
                f.service.restart(PROJECT, BOOK).unwrap();
            } else {
                f.start(BOOK, &grant);
            }
            assert!(f.service.variables(PROJECT, BOOK).unwrap().is_empty());
            assert_eq!(
                f.run(BOOK, "ok").unwrap().document.current.cells[1].execution_count,
                Some(1)
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn interrupt_and_timeout_reap_infinite_loop() {
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        let edition = f.book(BOOK, &[("loop", "import os, signal\nsignal.signal(signal.SIGINT, signal.SIG_IGN)\nos.write(1,b'ready')\nwhile True: pass")]);
        f.start(BOOK, &grant);
        let old = f.pid(BOOK);
        let (tx, rx) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let task = scope.spawn(|| {
                f.service
                    .execute_cell(PROJECT, BOOK, &request(&edition, "loop"), |c| {
                        if c.text == "ready" {
                            tx.send(()).unwrap();
                        }
                    })
            });
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            f.service.interrupt(PROJECT, BOOK).unwrap();
            assert_eq!(task.join().unwrap().unwrap_err().code, "cancelled");
        });
        reaped(old);
        f.service.restart(PROJECT, BOOK).unwrap();
        let old = f.pid(BOOK);
        let mut cell = request(&edition, "loop");
        cell.timeout_ms = Some(100);
        assert_eq!(
            f.service
                .execute_cell(PROJECT, BOOK, &cell, |_| {})
                .unwrap_err()
                .code,
            "tool_timeout"
        );
        reaped(old);
        assert_eq!(
            f.service.open(PROJECT, BOOK).unwrap().notebook_ref,
            edition.notebook_ref
        );
    }

    #[test]
    fn project_switch_revokes_pending_approval_even_after_return() {
        let f = Fixture::new();
        f.book(BOOK, &[]);
        let approval = f.service.slot(PROJECT, BOOK).unwrap();
        let host = &f.service.host;
        host.change_selection(|store| store.select_project(PROJECT))
            .unwrap();
        assert!(host
            .change_selection(|store| store.select_project("missing"))
            .is_err());
        assert!(!approval.lifetime.is_cancelled());
        host.change_selection(|store| store.create_session("other", "s", "Session"))
            .unwrap();
        assert!(approval.lifetime.is_cancelled());
        host.change_selection(|store| store.select_project(PROJECT))
            .unwrap();
        let grant = KernelGrant {
            kernel_id: String::new(),
            trust_boundary: KernelTrustBoundary::LocalHostPython,
            approve_local_host: true,
            seed: 1,
        };
        assert_eq!(
            f.service
                .kernel_start(PROJECT, BOOK, &grant, &approval)
                .unwrap_err()
                .code,
            "cancelled"
        );
        assert!(!f
            .service
            .slot(PROJECT, BOOK)
            .unwrap()
            .lifetime
            .is_cancelled());
    }

    #[test]
    #[cfg(unix)]
    fn project_switch_reaps_idle_and_silent_workers() {
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        let edition = f.book(BOOK, &[("wait", "from pathlib import Path\nfrom time import sleep\nPath('started').touch()\nsleep(20)")]);
        f.book("idle", &[]);
        f.start(BOOK, &grant);
        f.start("idle", &grant);
        let old_workers = [f.pid(BOOK), f.pid("idle")];
        let marker = f
            .service
            .project_dir(PROJECT)
            .unwrap()
            .join(format!("work-{BOOK}/started"));
        thread::scope(|scope| {
            let task = scope.spawn(|| {
                f.service
                    .execute_cell(PROJECT, BOOK, &request(&edition, "wait"), |_| {
                        panic!("unexpected cell output")
                    })
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !marker.exists() {
                assert!(std::time::Instant::now() < deadline, "Cell did not start");
                thread::sleep(Duration::from_millis(10));
            }
            f.service
                .host
                .change_selection(|store| store.create_project("next", "Next"))
                .unwrap();
            assert_eq!(task.join().unwrap().unwrap_err().code, "cancelled");
        });
        for pid in old_workers {
            reaped(pid);
        }
        f.service
            .host
            .change_selection(|store| store.select_project(PROJECT))
            .unwrap();
        assert_eq!(
            f.service.open(PROJECT, BOOK).unwrap().notebook_ref,
            edition.notebook_ref
        );
        for id in [BOOK, "idle"] {
            assert_eq!(
                f.service.restart(PROJECT, id).unwrap_err().code,
                "kernel_not_started"
            );
        }
        f.start(BOOK, &grant);
    }

    #[test]
    #[cfg(unix)]
    fn concurrent_notebooks_have_separate_sessions_and_directories() {
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        let ids = ["first", "second"];
        let books = ids.map(|id| {
            let source = format!("import os\nfrom pathlib import Path\nmarker = '{id}'\nPath('marker').write_text(marker)\nos.write(1,b'ready')\nos.getcwd()");
            let edition = f.book(id, &[("run", &source)]);
            f.start(id, &grant);
            edition
        });
        let (tx, rx) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let mut releases = Vec::new();
            let mut tasks = Vec::new();
            for (id, book) in ids.into_iter().zip(&books) {
                let (release, wait) = std::sync::mpsc::channel();
                releases.push(release);
                let (service, tx) = (&f.service, tx.clone());
                tasks.push(scope.spawn(move || {
                    service
                        .execute_cell(PROJECT, id, &request(book, "run"), |c| {
                            if c.text == "ready" {
                                tx.send(()).unwrap();
                                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                            }
                        })
                        .unwrap()
                }));
            }
            for _ in &ids {
                rx.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            for release in releases {
                release.send(()).unwrap();
            }
            for (id, task) in ids.into_iter().zip(tasks) {
                let edition = task.join().unwrap();
                let dir = f
                    .service
                    .project_dir(PROJECT)
                    .unwrap()
                    .join(format!("work-{id}"));
                assert_eq!(fs::read_to_string(dir.join("marker")).unwrap(), id);
                assert!(edition.document.current.cells[0].outputs.iter().any(|o| matches!(o, CellOutput::Text {stream:Stream::Result, text, ..} if text.contains(dir.to_str().unwrap()))));
                assert!(f
                    .service
                    .variables(PROJECT, id)
                    .unwrap()
                    .iter()
                    .any(|v| v.name == "marker" && v.summary == format!("'{id}'")));
            }
        });
        f.service.restart(PROJECT, "first").unwrap();
        assert!(f.service.variables(PROJECT, "first").unwrap().is_empty());
        assert!(f
            .service
            .variables(PROJECT, "second")
            .unwrap()
            .iter()
            .any(|v| v.name == "marker"));
        let pid = f.pid("second");
        f.service.shutdown(PROJECT, "second").unwrap();
        reaped(pid);
    }

    #[test]
    fn foreign_notebooks_and_unapproved_grants_fail_closed() {
        let f = Fixture::new();
        let book = f.book(BOOK, &[("run", "42")]);
        let grant = KernelGrant {
            kernel_id: "local-python:/usr/bin/python3".into(),
            trust_boundary: KernelTrustBoundary::WasiSandbox,
            approve_local_host: true,
            seed: 1,
        };
        assert_eq!(
            f.start_for(BOOK, &grant).unwrap_err().code,
            "kernel_approval_required"
        );
        let grant = KernelGrant {
            trust_boundary: KernelTrustBoundary::LocalHostPython,
            approve_local_host: false,
            ..grant
        };
        assert_eq!(
            f.start_for(BOOK, &grant).unwrap_err().code,
            "kernel_approval_required"
        );
        #[cfg(not(unix))]
        assert!(f.service.kernels(PROJECT).unwrap().is_empty());
        let export = f.service.export_ipynb(PROJECT, BOOK).unwrap();
        f.service
            .host
            .change_selection(|store| store.select_project("other"))
            .unwrap();
        let artifact = OutputPin {
            pin: book.notebook_ref.clone(),
            cell_id: "run".into(),
            output_index: 0,
            sha256: "0".repeat(64),
        };
        for project in [PROJECT, "other"] {
            assert!(f.service.open(project, BOOK).is_err());
            assert!(f
                .service
                .execute_cell(project, BOOK, &request(&book, "run"), |_| panic!(
                    "foreign stream"
                ))
                .is_err());
            assert!(f
                .service
                .publish_artifact(project, BOOK, &artifact)
                .is_err());
        }
        assert!(f.service.list("other").unwrap().is_empty());
        assert!(f
            .service
            .import_ipynb("other", None, &export.to_string())
            .is_err());
        f.service
            .create("other", Some(BOOK.into()), vec![])
            .unwrap();
        assert_eq!(
            f.service
                .publish_artifact("other", BOOK, &artifact)
                .unwrap_err()
                .code,
            "stale_notebook"
        );
        assert!(f.service.open("other", "../study").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn oversized_stdout_is_bounded_and_worker_is_reaped() {
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        let edition = f.book(BOOK, &[("output", "print('x' * 3_000_000)")]);
        f.start(BOOK, &grant);
        let old = f.pid(BOOK);
        let mut streamed = 0;
        let error = f
            .service
            .execute_cell(PROJECT, BOOK, &request(&edition, "output"), |c| {
                streamed += c.text.len()
            })
            .unwrap_err();
        assert_eq!(error.code, "tool_output_limit");
        assert!((1..=athena_tooling::notebook::OUTPUT_LIMIT_BYTES).contains(&streamed));
        reaped(old);
        assert_eq!(
            f.service.open(PROJECT, BOOK).unwrap().document,
            edition.document
        );
    }

    #[test]
    #[cfg(unix)]
    fn environment_is_scrubbed() {
        // Set canaries only on a dedicated test process, never on other parallel tests.
        let keys = ["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "SSH_AUTH_SOCK"];
        if std::env::var_os("ATHENA_NOTEBOOK_ENV_FIXTURE").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "native::notebook::tests::environment_is_scrubbed",
                    "--nocapture",
                ])
                .env("ATHENA_NOTEBOOK_ENV_FIXTURE", "1")
                .envs(keys.iter().map(|key| (*key, "notebook-test-canary")))
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        assert!(keys
            .iter()
            .all(|key| std::env::var(key).as_deref() == Ok("notebook-test-canary")));
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        f.book(BOOK, &[("env", "import os\n[k for k in ('OPENAI_API_KEY','ANTHROPIC_API_KEY','SSH_AUTH_SOCK') if k in os.environ]")]);
        f.start(BOOK, &grant);
        assert!(
            matches!(&f.run(BOOK,"env").unwrap().document.current.cells[0].outputs[..], [CellOutput::Text {stream: Stream::Result, text, ..}] if text=="[]")
        );
    }

    #[test]
    #[cfg(unix)]
    fn restart_persistence_and_drop_reap() {
        let Some(grant) = live(&[]) else { return };
        let f = Fixture::new();
        let initial = f.book(BOOK, &[("summary", "x=41\nx+1")]);
        f.start(BOOK, &grant);
        let edition = f.run(BOOK, "summary").unwrap();
        assert_eq!(
            f.service
                .execute_cell(PROJECT, BOOK, &request(&initial, "summary"), |_| {})
                .unwrap_err()
                .code,
            "stale_notebook"
        );
        let pid = f.pid(BOOK);
        let db = f.db.clone();
        drop(f.service);
        reaped(pid);
        let host = NativeHost::open(
            &db,
            super::super::test_storage_helper(),
            "http://127.0.0.1:11434",
        )
        .unwrap();
        let fresh = NotebookService::new(host, &db);
        let opened = fresh.open(PROJECT, BOOK).unwrap();
        assert_eq!(opened.document, edition.document);
        assert_eq!(opened.notebook_ref, edition.notebook_ref);
        assert_eq!(opened.document.history.len(), 1);
        assert_eq!(
            opened.document.current.cells[0].outputs[0].sha256(),
            "73475cb40a568e8da8a045ced110137e159f890ac4da883b6b17dc651b3a8049"
        );
        assert_eq!(
            fresh.variables(PROJECT, BOOK).unwrap_err().code,
            "kernel_not_started"
        );
    }

    // Link the real service to the Node DOM test without registering a production
    // IPC command or requiring a graphical Tauri window on the test runner.
    pub(in crate::native) fn renderer_request(s: &NotebookService, msg: &Value) -> Result<Value> {
        fn arg<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T> {
            serde_json::from_value(v.clone())
                .map_err(|_| invalid("Invalid renderer test argument."))
        }
        let a = &msg["args"];
        let p = a["projectId"]
            .as_str()
            .ok_or_else(|| invalid("Missing projectId."))?;
        let id = a["notebookId"].as_str().unwrap_or_default();
        let result = match msg["command"].as_str().unwrap_or_default() {
            "select_test_project" => json!(
                s.host
                    .change_selection(|store| store.select_project(p))?
                    .selection
            ),
            "native_notebook_create" => {
                json!(s.create(p, arg(&a["notebookId"])?, arg(&a["cells"])?)?)
            }
            "native_notebook_open" => json!(s.open(p, id)?),
            "native_notebook_list" => json!(s.list(p)?),
            "native_notebook_import_ipynb" => json!(s.import_ipynb(
                p,
                arg(&a["notebookId"])?,
                a["ipynb"]
                    .as_str()
                    .ok_or_else(|| invalid("Expected JSON text."))?
            )?),
            "native_notebook_export_ipynb" => s.export_ipynb(p, id)?,
            "native_notebook_attach_dataset" => {
                json!(s.attach_dataset(p, id, &arg(&a["input"])?)?)
            }
            #[cfg(unix)]
            "register_test_notebook_dataset" => json!(dataset_fixture(s, p)?),
            "native_notebook_kernels" => json!(s.kernels(p)?),
            "native_notebook_kernel_start" => {
                let slot = s.slot(p, id)?;
                json!(s.kernel_start(p, id, &arg(&a["grant"])?, &slot)?)
            }
            "native_notebook_execute_cell" => {
                json!(s.execute_cell(p, id, &arg(&a["cell"])?, |chunk| {
                    println!("NOTEBOOK {}", json!({"event":STREAM_EVENT,"payload":chunk}));
                })?)
            }
            "native_notebook_save_cell" => json!(s.save_cell(p, id, arg(&a["cell"])?)?),
            "native_notebook_add_cell" => {
                json!(s.add_cell(p, id, &arg(&a["pin"])?, arg(&a["kind"])?)?)
            }
            "native_notebook_interrupt" => {
                s.interrupt(p, id)?;
                Value::Null
            }
            "native_notebook_restart" => json!(s.restart(p, id)?),
            "native_notebook_shutdown" => {
                s.shutdown(p, id)?;
                Value::Null
            }
            "native_notebook_variables" => json!(s.variables(p, id)?),
            "native_notebook_history" => json!(s.history(p, id, arg(&a["restore"])?)?),
            "native_notebook_publish_artifact" => {
                json!(s.publish_artifact(p, id, &arg(&a["artifact"])?)?)
            }
            _ => return Err(invalid("Unknown renderer test command.")),
        };
        Ok(result)
    }

    #[test]
    fn renderer_ipc_contract() {
        use std::io::BufRead;
        let f = Fixture::new();
        if std::env::var_os("ATHENA_NOTEBOOK_RENDERER_TEST").is_none() {
            let create =
                json!({"command":"native_notebook_create","args":{"projectId":PROJECT,"cells":[]}});
            let value = renderer_request(&f.service, &create).unwrap();
            assert_eq!(value["document"]["schema_version"], 1);
            assert_eq!(value["notebookRef"]["projectId"], PROJECT);
            let notebook = &value["notebookRef"]["notebookId"];
            let added = renderer_request(&f.service, &json!({
                "command":"native_notebook_add_cell",
                "args":{"projectId":PROJECT,"notebookId":notebook,"pin":value["notebookRef"],"kind":"markdown"}
            })).unwrap();
            let saved = renderer_request(&f.service, &json!({
                "command":"native_notebook_save_cell",
                "args":{"projectId":PROJECT,"notebookId":notebook,"cell":{
                    "pin":added["notebookRef"],"cellId":added["document"]["cells"][0]["cell_id"],"cellVersion":1,"source":"# Notes"
                }}
            })).unwrap();
            assert_eq!(saved["notebookRef"]["version"], 3);
            assert_eq!(saved["document"]["cells"][0]["source"], "# Notes");
            return;
        }
        println!("NOTEBOOK {}", json!({"ready":true}));
        thread::scope(|scope| {
            for line in std::io::stdin().lock().lines() {
                let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let service = &f.service;
                scope.spawn(move || {
                    let reply = match renderer_request(service, &msg) {
                        Ok(value) => json!({"id":msg["id"],"value":value}),
                        Err(error) => json!({"id":msg["id"],"error":error}),
                    };
                    println!("NOTEBOOK {reply}");
                });
            }
        });
    }
}
