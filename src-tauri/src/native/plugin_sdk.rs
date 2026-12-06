//! Project-owned SDK packages and approvals. The renderer never supplies a filesystem path.
#![forbid(unsafe_code)]
// Command registration belongs to the desktop integration wave.
#![allow(dead_code)]

use super::{host, require_selected_project, Result};
use athena_core::{
    engineering::Receipt,
    v040::{CapabilityRef, ExecutionReceipt, PermissionGrant, SurfacePlacement, ToolInvocation},
    EngineError,
};
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use athena_tooling::plugins::sdk::{
    PluginManifest, PluginPackage, PluginRuntime, PythonExecutor, ToolResult,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tauri::AppHandle;
use tempfile::{NamedTempFile, TempDir};

const MAX_ENTRY: usize = 256 * 1024;
const MAX_READ: usize = 8192;
const MAX_STATE: usize = 2 * 1024 * 1024;

fn storage(_: impl std::fmt::Display) -> EngineError {
    EngineError::new("plugin_storage", "Cannot access the private plugin store.")
}
fn invalid() -> EngineError {
    EngineError::new(
        "plugin_integrity",
        "Package or artifact does not match its pin.",
    )
}
fn denied() -> EngineError {
    EngineError::new(
        "plugin_permission",
        "Current project and package approval required.",
    )
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn platform(os: &str) -> Result<()> {
    if os != "linux" {
        return Err(EngineError::new(
            "plugin_platform",
            "Unsupported host: the plugin executor requires Linux seccomp.",
        ));
    }
    Ok(())
}
fn component(id: &str) -> Result<&str> {
    if id.len() > 128
        || !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || id.contains("..")
        || id.ends_with('.')
    {
        return Err(invalid());
    }
    Ok(id)
}
fn directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(path);
    match created {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(storage(e)),
    }
    let info = fs::symlink_metadata(path).map_err(storage)?;
    if !info.is_dir() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if info.permissions().mode() & 0o077 != 0 {
            return Err(invalid());
        }
    }
    Ok(())
}

// v040_project_dir validates existing directories. Bootstrap only from the trusted
// database location, one private component at a time, before asking it to validate.
fn prepare(store: &DesktopStore, db: &Path, project: &str) -> Result<()> {
    platform(std::env::consts::OS)?;
    require_selected_project(store, project)?;
    if project.is_empty()
        || project.len() > 64
        || !project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(invalid());
    }
    let root = db.with_extension("v040");
    directory(&root)?;
    directory(&root.join(project))?;
    directory(&root.join(project).join("plugin_sdk"))
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600);
    }
    options.read(true);
    options
}
fn regular(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = options().open(path).map_err(storage)?;
    let info = file.metadata().map_err(storage)?;
    if !info.is_file() || info.len() > limit as u64 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(storage)?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    Ok(bytes)
}
fn load<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&regular(path, MAX_STATE)?).map_err(|_| invalid())
}
fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().ok_or_else(invalid)?;
    let mut temp = NamedTempFile::new_in(parent).map_err(storage)?;
    serde_json::to_writer(&mut temp, value).map_err(storage)?;
    if temp.as_file().metadata().map_err(storage)?.len() > MAX_STATE as u64 {
        return Err(invalid());
    }
    temp.as_file().sync_all().map_err(storage)?;
    temp.persist(path).map_err(storage)?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(storage)
}

// Embed the approved catalog so a packaged desktop never depends on a build-machine path.
fn bundled() -> Result<TempDir> {
    macro_rules! example {
        ($id:literal) => {
            (
                $id,
                [
                    (
                        "plugin.json",
                        include_bytes!(concat!("../../../examples/plugins/", $id, "/plugin.json"))
                            .as_slice(),
                    ),
                    (
                        "tool.py",
                        include_bytes!(concat!("../../../examples/plugins/", $id, "/tool.py"))
                            .as_slice(),
                    ),
                    (
                        "surface.html",
                        include_bytes!(concat!("../../../examples/plugins/", $id, "/surface.html"))
                            .as_slice(),
                    ),
                ],
            )
        };
    }
    let root = tempfile::tempdir().map_err(storage)?;
    for (id, files) in [
        example!("rc-circuit-analyzer"),
        example!("biosignal-stats"),
        example!("csv-experiment-compare"),
    ] {
        let dir = root.path().join(id);
        directory(&dir)?;
        for (name, bytes) in files {
            fs::write(dir.join(name), bytes).map_err(storage)?;
        }
    }
    Ok(root)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PackagePin {
    plugin_id: String,
    package_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Installation {
    pin: PackagePin,
    enabled: bool,
    grants: Vec<PermissionGrant>,
    latest_invocation: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InvocationResult {
    receipt: ExecutionReceipt,
    published_artifacts: Vec<Receipt>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    request_digest: String,
    result: InvocationResult,
}

// An interrupted publication is completed before the next project operation.
#[derive(Serialize, Deserialize)]
struct Pending {
    pin: PackagePin,
    run: Run,
    output: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    manifest: PluginManifest,
    package_sha256: String,
    installed: Option<Installation>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Approval {
    pin: PackagePin,
    capabilities: Vec<CapabilityRef>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enable {
    pin: PackagePin,
    enabled: bool,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Surface {
    pin: PackagePin,
    surface_id: String,
    placement: SurfacePlacement,
    invocation_id: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArtifactRead {
    surface: Surface,
    grant: PermissionGrant,
    artifact_id: String,
    version: u64,
    sha256: String,
    offset: usize,
    length: usize,
}

fn checked_package(root: &Path, id: &str, expected: Option<&str>) -> Result<PluginPackage> {
    let package = PluginPackage::from_dir(root, component(id)?)?;
    let m = package.manifest();
    if m.plugin_id != id || expected.is_some_and(|sha| sha != package.digest()) {
        return Err(invalid());
    }
    platform(std::env::consts::OS)?;
    if !m
        .supported_platforms
        .iter()
        .any(|p| p == std::env::consts::OS)
    {
        return Err(EngineError::new(
            "plugin_platform",
            "Unsupported package platform.",
        ));
    }
    if m.network_requirements
        .as_ref()
        .is_some_and(|domains| !domains.is_empty())
    {
        return Err(EngineError::new(
            "plugin_network",
            "The desktop plugin host requires an offline package.",
        ));
    }
    Ok(package)
}

pub(crate) struct PluginSdkService<'a> {
    store: &'a DesktopStore,
    project: &'a str,
    root: PathBuf,
    // Held from reload through commit, including execution. IPC uses a blocking worker.
    _lock: File,
}
impl<'a> PluginSdkService<'a> {
    pub(crate) fn reload_project(store: &'a DesktopStore, project: &'a str) -> Result<Self> {
        platform(std::env::consts::OS)?;
        require_selected_project(store, project)?;
        let root = store.v040_project_dir(project, "plugin_sdk")?;
        let lock = options()
            .write(true)
            .create(true)
            .open(root.join("lock"))
            .map_err(storage)?;
        if !lock.metadata().map_err(storage)?.is_file() {
            return Err(invalid());
        }
        lock.lock().map_err(storage)?;
        directory(&root.join("packages"))?;
        directory(&root.join("staging"))?;
        // Only this lock owner can have a live staging directory.
        for entry in fs::read_dir(root.join("staging")).map_err(storage)? {
            fs::remove_dir_all(entry.map_err(storage)?.path()).map_err(storage)?;
        }
        let service = Self {
            store,
            project,
            root,
            _lock: lock,
        };
        service.active()?;
        if service.pending().try_exists().map_err(storage)? {
            service.finish(load(&service.pending())?)?;
        }
        Ok(service)
    }
    fn active(&self) -> Result<()> {
        require_selected_project(self.store, self.project)
    }
    fn packages(&self) -> PathBuf {
        self.root.join("packages")
    }
    fn pending(&self) -> PathBuf {
        self.root.join("pending.json")
    }
    fn installed(&self, pin: &PackagePin) -> Result<(PluginPackage, Installation)> {
        self.active()?;
        let p = checked_package(&self.packages(), &pin.plugin_id, Some(&pin.package_sha256))?;
        let state: Installation = load(&self.packages().join(&pin.plugin_id).join("state.json"))?;
        if state.pin.plugin_id != pin.plugin_id || state.pin.package_sha256 != p.digest() {
            return Err(invalid());
        }
        let mut scopes = BTreeSet::new();
        let required = &p.manifest().required_permissions;
        for g in &state.grants {
            g.validate()?;
            let binding = digest(
                json!([self.project, pin.plugin_id, p.digest(), g.capability])
                    .to_string()
                    .as_bytes(),
            );
            if !state.enabled
                || g.project_id != self.project
                || !required.contains(&g.capability)
                || !scopes.insert((&g.capability.capability_id, &g.capability.scope))
                || g.scope_digest.as_deref() != Some(&binding)
            {
                return Err(denied());
            }
        }
        if !state.grants.is_empty() && state.grants.len() != required.len() {
            return Err(denied());
        }
        Ok((p, state))
    }
    fn validate(&self, catalog: &Path, pin: &PackagePin) -> Result<Listing> {
        self.active()?;
        let p = checked_package(catalog, &pin.plugin_id, Some(&pin.package_sha256))?;
        let installed = if self
            .packages()
            .join(&pin.plugin_id)
            .try_exists()
            .map_err(storage)?
        {
            Some(self.installed(pin)?.1)
        } else {
            None
        };
        Ok(Listing {
            manifest: p.manifest().clone(),
            package_sha256: p.digest().into(),
            installed,
        })
    }
    fn discover(&self, catalog: &Path) -> Result<Vec<Listing>> {
        self.active()?;
        let runtime = PluginRuntime::discover_from_dir(catalog)?;
        let mut entries = Vec::new();
        for entry in runtime.list() {
            if let athena_tooling::plugins::sdk::CatalogEntry::Package(p) = entry {
                entries.push(self.validate(
                    catalog,
                    &PackagePin {
                        plugin_id: p.manifest().plugin_id.clone(),
                        package_sha256: p.digest().into(),
                    },
                )?);
            }
        }
        Ok(entries)
    }
    fn install(&self, catalog: &Path, pin: PackagePin) -> Result<Installation> {
        let listing = self.validate(catalog, &pin)?;
        if listing.installed.is_some() {
            return Err(EngineError::new(
                "plugin_installed",
                "Package is already installed.",
            ));
        }
        let stage = TempDir::new_in(self.root.join("staging")).map_err(storage)?;
        let copy = stage.path().join(&pin.plugin_id);
        directory(&copy)?;
        let m = listing.manifest;
        let source = catalog.join(&pin.plugin_id);
        let entries: BTreeSet<_> = ["plugin.json", &m.installation_requirements.entry]
            .into_iter()
            .chain(m.surfaces.iter().map(|s| s.entry.as_str()))
            .collect();
        for name in entries {
            let bytes = regular(&source.join(name), MAX_ENTRY)?;
            let mut f = options()
                .write(true)
                .create_new(true)
                .open(copy.join(name))
                .map_err(storage)?;
            f.write_all(&bytes)
                .and_then(|_| f.sync_all())
                .map_err(storage)?;
        }
        let package = checked_package(stage.path(), &pin.plugin_id, Some(&pin.package_sha256))?;
        // Also rejects collisions with first-party tool IDs.
        PluginRuntime::default().register(package)?;
        directory(&copy.join("runs"))?;
        let destination = self.packages().join(&pin.plugin_id);
        let state = Installation {
            pin,
            enabled: false,
            grants: vec![],
            latest_invocation: None,
        };
        save(&copy.join("state.json"), &state)?;
        self.active()?;
        fs::rename(copy, destination).map_err(storage)?;
        File::open(self.packages())
            .and_then(|f| f.sync_all())
            .map_err(storage)?;
        Ok(state)
    }
    fn save_state(&self, state: &Installation) -> Result<()> {
        save(
            &self
                .packages()
                .join(&state.pin.plugin_id)
                .join("state.json"),
            state,
        )
    }
    fn set_enabled(&self, pin: &PackagePin, enabled: bool) -> Result<Installation> {
        let (_, mut state) = self.installed(pin)?;
        state.enabled = enabled;
        if !enabled {
            state.grants.clear();
        }
        self.save_state(&state)?;
        Ok(state)
    }
    fn runtime(&self, p: PluginPackage) -> Result<PluginRuntime> {
        let id = p.manifest().plugin_id.clone();
        let mut r = PluginRuntime::default();
        r.register(p)?;
        r.enable(&id)?;
        Ok(r)
    }
    fn approval_message(&self, approval: &Approval) -> Result<String> {
        let (p, state) = self.installed(&approval.pin)?;
        if !state.enabled || approval.capabilities != p.manifest().required_permissions {
            return Err(denied());
        }
        let scopes = approval
            .capabilities
            .iter()
            .map(|c| format!("{} ({})", c.capability_id, c.scope))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(format!(
            "Allow {} in project {}?\n\nPackage SHA-256 {}\n\n{}",
            approval.pin.plugin_id,
            self.project,
            p.digest(),
            scopes
        ))
    }
    fn request_permission(&self, approval: &Approval) -> Result<Vec<PermissionGrant>> {
        self.approval_message(approval)?;
        let (p, mut state) = self.installed(&approval.pin)?;
        state.grants = self.runtime(p)?.negotiate_permissions(
            self.project,
            &approval.pin.plugin_id,
            &approval.capabilities,
        )?;
        self.save_state(&state)?;
        Ok(state.grants)
    }
    fn run_path(&self, pin: &PackagePin, invocation: &str) -> PathBuf {
        self.packages()
            .join(&pin.plugin_id)
            .join("runs")
            .join(digest(invocation.as_bytes()))
    }
    async fn invoke(&self, mut call: ToolInvocation) -> Result<InvocationResult> {
        self.active()?;
        call.validate()?;
        if call.project_id != self.project {
            return Err(denied());
        }
        let id = component(call.plugin_id.as_deref().ok_or_else(denied)?)?;
        let state: Installation = load(&self.packages().join(id).join("state.json"))?;
        if state.pin.plugin_id != id {
            return Err(invalid());
        }
        let (p, state) = self.installed(&state.pin)?;
        let grant = call.grant.as_ref().ok_or_else(denied)?;
        if !state.enabled
            || grant.capability.capability_id != "tool.run"
            || grant.capability.scope != call.tool_name
            || !state.grants.contains(grant)
        {
            return Err(denied());
        }
        let request_digest = digest(&serde_json::to_vec(&call).map_err(storage)?);
        let path = self.run_path(&state.pin, &call.invocation_id);
        if path.try_exists().map_err(storage)? {
            let prior: Run = load(&path)?;
            return if prior.request_digest == request_digest {
                Ok(prior.result)
            } else {
                Err(invalid())
            };
        }
        // Runtime grants are session-local. Only after authenticating the complete saved
        // bearer grant do we exchange it for the same capability in this runtime instance.
        let caps = p.manifest().required_permissions.clone();
        let mut runtime = self.runtime(p)?;
        call.grant = runtime
            .negotiate_permissions(self.project, id, &caps)?
            .into_iter()
            .find(|g| g.capability == grant.capability);
        let ToolResult { receipt, output } = runtime
            .invoke_tool(call, &PythonExecutor::default(), &CancellationToken::new())
            .await?;
        self.active()?;
        let pending = Pending {
            pin: state.pin,
            run: Run {
                request_digest,
                result: InvocationResult {
                    receipt,
                    published_artifacts: vec![],
                },
            },
            output: output.map(|v| v.to_string()),
        };
        save(&self.pending(), &pending)?;
        self.finish(pending)
    }
    fn finish(&self, mut pending: Pending) -> Result<InvocationResult> {
        let (_, mut state) = self.installed(&pending.pin)?;
        let receipt = &pending.run.result.receipt;
        receipt.validate()?;
        if receipt.project_id != self.project
            || receipt.provenance.digest.as_ref() != Some(&state.pin.package_sha256)
            || receipt.output_digests
                != pending
                    .output
                    .iter()
                    .map(|s| digest(s.as_bytes()))
                    .collect::<Vec<_>>()
        {
            return Err(invalid());
        }
        if let Some(output) = pending.output {
            let name = format!("plugin-{}.json", component(&receipt.receipt_id)?);
            let published = match self.store.publication(self.project, &name, 1) {
                Ok((r, bytes)) if bytes == output.as_bytes() => r,
                Ok(_) => return Err(invalid()),
                Err(e) if e.code == "publication_not_found" => self.store.publish(
                    self.project,
                    &name,
                    "application/json",
                    None,
                    output.as_bytes(),
                )?,
                Err(e) => return Err(e),
            };
            pending.run.result.published_artifacts = vec![published];
        }
        save(
            &self.run_path(&pending.pin, &receipt.invocation_id),
            &pending.run,
        )?;
        state.latest_invocation = Some(receipt.invocation_id.clone());
        self.save_state(&state)?;
        fs::remove_file(self.pending()).map_err(storage)?;
        File::open(&self.root)
            .and_then(|f| f.sync_all())
            .map_err(storage)?;
        Ok(pending.run.result)
    }
    fn surface(&self, s: &Surface) -> Result<(PluginPackage, Installation)> {
        let (p, state) = self.installed(&s.pin)?;
        if !state.enabled
            || !p
                .manifest()
                .surfaces
                .iter()
                .any(|d| d.id == s.surface_id && d.placement == s.placement)
        {
            return Err(denied());
        }
        Ok((p, state))
    }
    fn edition(&self, s: &Surface) -> Result<(Receipt, Vec<u8>)> {
        let run: Run =
            load(&self.run_path(&s.pin, s.invocation_id.as_deref().ok_or_else(denied)?))?;
        let result = run.result;
        let [r] = result.published_artifacts.as_slice() else {
            return Err(invalid());
        };
        if r.project != self.project
            || result.receipt.project_id != self.project
            || result.receipt.provenance.digest.as_ref() != Some(&s.pin.package_sha256)
            || result.receipt.invocation_id != s.invocation_id.as_deref().unwrap_or_default()
            || result.receipt.output_digests.as_slice() != [r.sha256.as_str()]
        {
            return Err(invalid());
        }
        let edition = self.store.publication(self.project, &r.name, r.version)?;
        if &edition.0 != r {
            return Err(invalid());
        }
        Ok(edition)
    }
    fn surface_html(&self, s: &Surface) -> Result<Value> {
        let (p, state) = self.surface(s)?;
        let (mut artifact, mut data) = (None, None::<Value>);
        if s.invocation_id.is_some() {
            if state.grants.is_empty() {
                return Err(denied());
            }
            let (r, bytes) = self.edition(s)?;
            // Initial render data is this install's own tool output. Allow room for the
            // Surface SDK's 64 KiB message envelope. Larger editions use approved ranges.
            if bytes.len() <= 63 * 1024 {
                data = Some(serde_json::from_slice(&bytes).map_err(storage)?);
            }
            artifact = Some(r);
        }
        self.active()?;
        Ok(
            json!({"manifest":p.manifest(),"packageSha256":p.digest(),"html":p.surface_html(&s.surface_id).ok_or_else(invalid)?,
            "grants":state.grants,"artifact":artifact,"data":data}),
        )
    }
    fn read_artifact(&self, req: &ArtifactRead) -> Result<Vec<u8>> {
        let (_, state) = self.surface(&req.surface)?;
        let cap = &req.grant.capability;
        if cap.capability_id != "artifact.read"
            || cap.scope != req.surface.surface_id
            || !cap.read_only
            || !state.grants.contains(&req.grant)
            || !(1..=MAX_READ).contains(&req.length)
        {
            return Err(denied());
        }
        let (r, bytes) = self.edition(&req.surface)?;
        if req.artifact_id != r.name || req.version != r.version || req.sha256 != r.sha256 {
            return Err(invalid());
        }
        let end = req.offset.checked_add(req.length).ok_or_else(invalid)?;
        let range = bytes.get(req.offset..end).ok_or_else(invalid)?;
        self.active()?;
        Ok(range.to_vec())
    }
    fn uninstall(&self, pin: &PackagePin) -> Result<()> {
        self.active()?;
        let id = component(&pin.plugin_id)?;
        // A corrupt package can still be revoked. No guest file is read or executed.
        let dir = self.packages().join(id);
        if !fs::symlink_metadata(&dir).map_err(storage)?.is_dir() {
            return Err(invalid());
        }
        let state: Installation = load(&dir.join("state.json"))?;
        if state.pin.plugin_id != id || state.pin.package_sha256 != pin.package_sha256 {
            return Err(invalid());
        }
        let trash = TempDir::new_in(self.root.join("staging")).map_err(storage)?;
        fs::rename(dir, trash.path().join("removed")).map_err(storage)?;
        trash.close().map_err(storage)?;
        File::open(self.packages())
            .and_then(|f| f.sync_all())
            .map_err(storage)
    }
}

#[derive(Deserialize)]
#[serde(tag = "command", content = "request", rename_all = "snake_case")]
enum Operation {
    Discover,
    Validate(PackagePin),
    Install(PackagePin),
    SetEnabled(Enable),
    RequestPermission(Approval),
    Invoke(Box<ToolInvocation>),
    SurfaceHtml(Surface),
    ReadArtifact(Box<ArtifactRead>),
    Uninstall(PackagePin),
}

impl Operation {
    async fn execute(self, s: &PluginSdkService<'_>, catalog: Option<&Path>) -> Result<Value> {
        let root = || catalog.ok_or_else(invalid);
        Ok(match self {
            Self::Discover => json!(s.discover(root()?)?),
            Self::Validate(pin) => json!(s.validate(root()?, &pin)?),
            Self::Install(pin) => json!(s.install(root()?, pin)?),
            Self::SetEnabled(request) => json!(s.set_enabled(&request.pin, request.enabled)?),
            Self::RequestPermission(request) => json!(s.request_permission(&request)?),
            Self::Invoke(call) => json!(s.invoke(*call).await?),
            Self::SurfaceHtml(request) => s.surface_html(&request)?,
            Self::ReadArtifact(request) => json!(s.read_artifact(&request)?),
            Self::Uninstall(pin) => {
                s.uninstall(&pin)?;
                Value::Null
            }
        })
    }
}

async fn with_project<T: Send + 'static>(
    app: &AppHandle,
    project: String,
    work: impl FnOnce(&PluginSdkService<'_>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let owner = host(app)?;
    tauri::async_runtime::spawn_blocking(move || {
        // NativeHost's migration sibling and the database share startup_native's trusted data directory.
        prepare(
            &owner.store,
            &owner.migration_backups.with_file_name("athena-core.sqlite"),
            &project,
        )?;
        let service = PluginSdkService::reload_project(&owner.store, &project)?;
        let result = work(&service)?;
        service.active()?;
        Ok(result)
    })
    .await
    .map_err(storage)?
}

async fn dispatch(app: &AppHandle, project: String, op: Operation) -> Result<Value> {
    with_project(app, project, move |s| {
        let catalog = matches!(
            op,
            Operation::Discover | Operation::Validate(_) | Operation::Install(_)
        )
        .then(bundled)
        .transpose()?;
        tauri::async_runtime::block_on(op.execute(s, catalog.as_ref().map(TempDir::path)))
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_plugin_sdk_discover(
    app: AppHandle,
    project_id: String,
) -> Result<Value> {
    dispatch(&app, project_id, Operation::Discover).await
}

#[tauri::command]
pub(crate) async fn native_plugin_sdk_request_permission(
    app: AppHandle,
    project_id: String,
    request: Approval,
) -> Result<Value> {
    let review = request.clone();
    let message = with_project(&app, project_id.clone(), move |s| {
        s.approval_message(&review)
    })
    .await?;
    super::research_api::workflow::confirm(&app, message).await?;
    dispatch(&app, project_id, Operation::RequestPermission(request)).await
}

macro_rules! command {
    ($name:ident, $request:ty, $op:ident) => {
        #[tauri::command]
        pub(crate) async fn $name(
            app: AppHandle,
            project_id: String,
            request: $request,
        ) -> Result<Value> {
            dispatch(&app, project_id, Operation::$op(request.into())).await
        }
    };
}
command!(native_plugin_sdk_validate, PackagePin, Validate);
command!(native_plugin_sdk_install, PackagePin, Install);
command!(native_plugin_sdk_set_enabled, Enable, SetEnabled);
command!(native_plugin_sdk_invoke, ToolInvocation, Invoke);
command!(native_plugin_sdk_surface_html, Surface, SurfaceHtml);
command!(native_plugin_sdk_read_artifact, ArtifactRead, ReadArtifact);
command!(native_plugin_sdk_uninstall, PackagePin, Uninstall);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_hosts_reject_the_executor() {
        for os in ["windows", "macos", "freebsd"] {
            assert_eq!(platform(os).unwrap_err().code, "plugin_platform");
        }
        #[cfg(not(target_os = "linux"))]
        assert!(platform(std::env::consts::OS).is_err());
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::*;
        use athena_core::engineering::ExecutionStatus;

        const PROJECT: &str = "study";
        const RC: &str = "rc-circuit-analyzer";
        const BIO: &str = "biosignal-stats";
        const CSV: &str = "csv-experiment-compare";

        struct Fixture {
            _workspace: TempDir,
            db: PathBuf,
            store: DesktopStore,
            catalog: TempDir,
        }
        impl Fixture {
            fn new() -> Self {
                let workspace = tempfile::tempdir().unwrap();
                let db = workspace.path().join("private/workspace.sqlite");
                let store = DesktopStore::open(&db, None).unwrap();
                store.create_project("other", "Other").unwrap();
                store.create_project(PROJECT, "Study").unwrap();
                prepare(&store, &db, PROJECT).unwrap();
                Self {
                    _workspace: workspace,
                    db,
                    store,
                    catalog: bundled().unwrap(),
                }
            }
            fn service(&self) -> PluginSdkService<'_> {
                PluginSdkService::reload_project(&self.store, PROJECT).unwrap()
            }
            fn pin(&self, id: &str) -> PackagePin {
                let dir = self.catalog.path().join(id);
                let parts = ["plugin.json", "tool.py", "surface.html"]
                    .map(|name| digest(&fs::read(dir.join(name)).unwrap()));
                PackagePin {
                    plugin_id: id.into(),
                    package_sha256: digest(parts.concat().as_bytes()),
                }
            }
            fn approve(&self, s: &PluginSdkService<'_>, pin: &PackagePin) -> Vec<PermissionGrant> {
                let listing = s.validate(self.catalog.path(), pin).unwrap();
                s.install(self.catalog.path(), pin.clone()).unwrap();
                let approval = Approval {
                    pin: pin.clone(),
                    capabilities: listing.manifest.required_permissions,
                };
                assert!(s.request_permission(&approval).is_err());
                s.set_enabled(pin, true).unwrap();
                s.request_permission(&approval).unwrap()
            }
        }
        fn invocation(id: &str, grants: &[PermissionGrant]) -> ToolInvocation {
            let (tool, args) = match id {
                RC => (
                    "analyze",
                    json!({"resistance_ohm":1000,"capacitance_f":0.000001}),
                ),
                BIO => ("summarize", json!({"csv":"ECG\n-3\n3\n","noise_rms":1})),
                CSV => (
                    "compare",
                    json!({"baseline_csv":"latency\n10\n","candidate_csv":"latency\n12\n","lower_is_better":["latency"]}),
                ),
                _ => unreachable!(),
            };
            ToolInvocation {
                invocation_id: format!("test-{id}"),
                project_id: PROJECT.into(),
                plugin_id: Some(id.into()),
                tool_name: tool.into(),
                arguments: args,
                grant: grants
                    .iter()
                    .find(|g| g.capability.capability_id == "tool.run")
                    .cloned(),
                selection: None,
            }
        }
        fn surface(pin: &PackagePin, call: &ToolInvocation) -> Surface {
            Surface {
                pin: pin.clone(),
                surface_id: "results".into(),
                placement: SurfacePlacement::Workspace,
                invocation_id: Some(call.invocation_id.clone()),
            }
        }
        fn read(s: &Surface, grant: &PermissionGrant, r: &Receipt) -> ArtifactRead {
            ArtifactRead {
                surface: s.clone(),
                grant: grant.clone(),
                artifact_id: r.name.clone(),
                version: r.version,
                sha256: r.sha256.clone(),
                offset: 0,
                length: r.size,
            }
        }
        async fn lifecycle(id: &str) {
            let f = Fixture::new();
            let s = f.service();
            let entries = s.discover(f.catalog.path()).unwrap();
            assert_eq!(entries.len(), 3);
            let pin = f.pin(id);
            assert!(entries
                .iter()
                .any(|item| item.package_sha256 == pin.package_sha256 && item.installed.is_none()));
            let grants = f.approve(&s, &pin);
            let call = invocation(id, &grants);
            let result = s.invoke(call.clone()).await.unwrap();
            let r = &result.published_artifacts[0];
            let (stored, bytes) = f.store.publication(PROJECT, &r.name, r.version).unwrap();
            assert_eq!(&stored, r);
            assert_eq!(r.sha256, digest(&bytes));
            assert_eq!(result.receipt.status, ExecutionStatus::Completed);
            assert_eq!(result.receipt.exit_code, Some(0));
            assert_eq!(
                result.receipt.output_digests,
                std::slice::from_ref(&r.sha256)
            );
            assert_eq!(
                result.receipt.provenance.digest.as_ref(),
                Some(&pin.package_sha256)
            );
            let output: Value = serde_json::from_slice(&bytes).unwrap();
            match id {
                RC => assert_eq!(output["time_constant_s"], 0.001),
                BIO => assert_eq!(output["channels"][0]["rms"], 3.0),
                CSV => assert_eq!(output["regressions"], 1),
                _ => unreachable!(),
            }
            drop(s);
            let reopened = DesktopStore::open_existing(&f.db).unwrap();
            let s = PluginSdkService::reload_project(&reopened, PROJECT).unwrap();
            let state = s
                .validate(f.catalog.path(), &pin)
                .unwrap()
                .installed
                .unwrap();
            assert!(state.enabled);
            assert_eq!(state.grants, grants);
            assert_eq!(state.latest_invocation.as_ref(), Some(&call.invocation_id));
            let surface = surface(&pin, &call);
            let view = s.surface_html(&surface).unwrap();
            assert_eq!(view["data"], output);
            assert_eq!(
                view["html"],
                fs::read_to_string(f.catalog.path().join(id).join("surface.html")).unwrap()
            );
            // These unmodified packages declare selection.send only for their surface.
            assert_eq!(
                s.read_artifact(&read(&surface, &grants[1], r))
                    .unwrap_err()
                    .code,
                "plugin_permission"
            );
            assert_eq!(
                s.invoke(call.clone()).await.unwrap().receipt,
                result.receipt
            );
            let mut next = call.clone();
            next.invocation_id.push_str("-after-restart");
            assert_eq!(
                s.invoke(next).await.unwrap().receipt.status,
                ExecutionStatus::Completed
            );
            s.set_enabled(&pin, false).unwrap();
            assert!(s.surface_html(&surface).is_err());
            s.set_enabled(&pin, true).unwrap();
            assert_eq!(
                s.invoke(call.clone()).await.unwrap_err().code,
                "plugin_permission"
            );
            s.uninstall(&pin).unwrap();
            assert!(!s.packages().join(id).exists());
            assert!(s.surface_html(&surface).is_err());
            assert!(s.invoke(call).await.is_err());
            assert_eq!(
                reopened.publication(PROJECT, &r.name, r.version).unwrap(),
                (stored, bytes)
            );
        }

        #[tokio::test]
        async fn rc_complete_lifecycle() {
            lifecycle(RC).await
        }
        #[tokio::test]
        async fn biosignal_complete_lifecycle() {
            lifecycle(BIO).await
        }
        #[tokio::test]
        async fn csv_complete_lifecycle() {
            lifecycle(CSV).await
        }

        #[tokio::test]
        async fn reads_require_current_surface_grant_project_edition_and_range() {
            let f = Fixture::new();
            let path = f.catalog.path().join(BIO).join("plugin.json");
            let mut manifest: PluginManifest = load(&path).unwrap();
            manifest.required_permissions.push(CapabilityRef {
                capability_id: "artifact.read".into(),
                scope: "results".into(),
                version: "1".into(),
                read_only: true,
            });
            save(&path, &manifest).unwrap();
            let pin = f.pin(BIO);
            let s = f.service();
            let grants = f.approve(&s, &pin);
            let call = invocation(BIO, &grants);
            let mut bad = call.clone();
            bad.grant = None;
            assert_eq!(
                s.invoke(bad.clone()).await.unwrap_err().code,
                "plugin_permission"
            );
            bad.grant = call.grant.clone();
            bad.grant.as_mut().unwrap().grant_id.push('0');
            assert!(s.invoke(bad).await.is_err());
            let mut foreign = call.clone();
            foreign.project_id = "other".into();
            assert!(s.invoke(foreign).await.is_err());
            let result = s.invoke(call.clone()).await.unwrap();
            let r = &result.published_artifacts[0];
            let scope = surface(&pin, &call);
            let mut req = read(&scope, grants.last().unwrap(), r);
            drop(s);
            let s = f.service();
            let bytes = f.store.publication(PROJECT, &r.name, r.version).unwrap().1;
            assert_eq!(s.read_artifact(&req).unwrap(), bytes);
            for (offset, length) in [(0, 0), (0, 8193), (bytes.len(), 1), (usize::MAX, 1)] {
                req.offset = offset;
                req.length = length;
                assert!(s.read_artifact(&req).is_err());
            }
            req.offset = bytes.len() - 1;
            req.length = 1;
            assert_eq!(s.read_artifact(&req).unwrap(), bytes[req.offset..]);
            req.sha256 = digest(b"other");
            assert!(s.read_artifact(&req).is_err());
            req.sha256.clone_from(&r.sha256);
            req.version += 1;
            assert!(s.read_artifact(&req).is_err());
            req.version = r.version;
            f.store.select_project("other").unwrap();
            assert_eq!(s.read_artifact(&req).unwrap_err().code, "project_mismatch");
            assert_eq!(
                s.invoke(call.clone()).await.unwrap_err().code,
                "project_mismatch"
            );
            prepare(&f.store, &f.db, "other").unwrap();
            let other = PluginSdkService::reload_project(&f.store, "other").unwrap();
            assert!(other.read_artifact(&req).is_err());
            assert!(other.invoke(call.clone()).await.is_err());
            drop(other);
            f.store.select_project(PROJECT).unwrap();
            s.set_enabled(&pin, false).unwrap();
            s.set_enabled(&pin, true).unwrap();
            assert!(s.read_artifact(&req).is_err());
            assert!(s.invoke(call).await.is_err());
        }

        #[test]
        fn rejects_tampering_traversal_symlinks_and_duplicate_installations() {
            let f = Fixture::new();
            let s = f.service();
            let catalog = f.catalog.path();
            let pin = f.pin(RC);
            let mut traversal = pin.clone();
            traversal.plugin_id = "../rc-circuit-analyzer".into();
            assert!(s.install(catalog, traversal).is_err());
            for name in ["plugin.json", "tool.py", "surface.html"] {
                let file = catalog.join(RC).join(name);
                let original = fs::read(&file).unwrap();
                OpenOptions::new()
                    .append(true)
                    .open(&file)
                    .unwrap()
                    .write_all(b"\n")
                    .unwrap();
                assert!(s.install(catalog, pin.clone()).is_err());
                fs::write(&file, &original).unwrap();
                let target = catalog.join(format!("copy-{name}"));
                fs::rename(&file, &target).unwrap();
                std::os::unix::fs::symlink(&target, &file).unwrap();
                assert!(s.install(catalog, pin.clone()).is_err());
                fs::remove_file(&file).unwrap();
                fs::rename(target, file).unwrap();
            }
            s.install(catalog, pin.clone()).unwrap();
            assert!(s.install(catalog, pin.clone()).is_err());
            s.set_enabled(&pin, true).unwrap();
            let scope = surface(&pin, &invocation(RC, &[]));
            for name in ["tool.py", "plugin.json", "surface.html"] {
                let path = s.packages().join(RC).join(name);
                OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(b"\n")
                    .unwrap();
                assert!(s.surface_html(&scope).is_err());
                assert!(s.validate(catalog, &pin).is_err());
                assert!(s.install(catalog, pin.clone()).is_err());
                fs::copy(catalog.join(RC).join(name), &path).unwrap();
            }
            s.uninstall(&pin).unwrap();
        }

        #[tokio::test]
        async fn interrupted_publication_reloads_without_duplicate_edition() {
            let f = Fixture::new();
            let pin = f.pin(RC);
            let s = f.service();
            let grants = f.approve(&s, &pin);
            let call = invocation(RC, &grants);
            let result = s.invoke(call.clone()).await.unwrap();
            let r = &result.published_artifacts[0];
            let output =
                String::from_utf8(f.store.publication(PROJECT, &r.name, 1).unwrap().1).unwrap();
            let path = s.run_path(&pin, &call.invocation_id);
            let run: Run = load(&path).unwrap();
            save(
                &s.pending(),
                &Pending {
                    pin,
                    run,
                    output: Some(output),
                },
            )
            .unwrap();
            fs::remove_file(path).unwrap();
            drop(s);
            let s = f.service();
            assert!(!s.pending().exists());
            assert_eq!(
                s.invoke(call).await.unwrap().published_artifacts,
                result.published_artifacts
            );
            assert!(f.store.publication(PROJECT, &r.name, 2).is_err());
        }

        // Node starts a fresh process per call. Only this ignored test accepts a fixture
        // root, a simulated OS, or a scripted answer in place of the native dialog.
        #[test]
        #[ignore = "stdio transport for plugin-product-lifecycle-test.cjs"]
        fn product_qa_transport() {
            fn dispatch_test() -> Result<Value> {
                let arg = |key| std::env::var(key).map_err(storage);
                platform(&arg("ATHENA_PLUGIN_QA_OS")?)?;
                let db = PathBuf::from(arg("ATHENA_PLUGIN_QA_DB")?);
                let fresh = !db.exists();
                let store = DesktopStore::open(&db, None)?;
                if fresh {
                    store.create_project(PROJECT, "Study")?;
                }
                let payload: Value =
                    serde_json::from_reader(io::stdin().lock()).map_err(storage)?;
                let project = payload["args"]["projectId"].as_str().ok_or_else(invalid)?;
                prepare(&store, &db, project)?;
                let s = PluginSdkService::reload_project(&store, project)?;
                let name = payload["command"]
                    .as_str()
                    .and_then(|c| c.strip_prefix("native_plugin_sdk_"))
                    .ok_or_else(invalid)?;
                let mut wire = json!({"command":name});
                if let Some(req) = payload["args"].get("request") {
                    wire["request"] = req.clone();
                }
                let op: Operation = serde_json::from_value(wire).map_err(storage)?;
                if let Operation::RequestPermission(ref req) = op {
                    s.approval_message(req)?;
                    if arg("ATHENA_PLUGIN_QA_APPROVE")? != "yes" {
                        return Err(EngineError::new("approval_declined", "Operator declined."));
                    }
                }
                let embedded = bundled()?;
                let catalog = std::env::var_os("ATHENA_PLUGIN_QA_CATALOG").map(PathBuf::from);
                tauri::async_runtime::block_on(
                    op.execute(&s, Some(catalog.as_deref().unwrap_or(embedded.path()))),
                )
            }
            let reply = match dispatch_test() {
                Ok(value) => json!({"ok":value}),
                Err(error) => json!({"error":error}),
            };
            println!("ATHENA_PLUGIN_REPLY {reply}");
        }
    }
}
