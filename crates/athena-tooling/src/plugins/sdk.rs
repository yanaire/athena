//! Version-one packages extend the first-party catalog with session-local installations.
#![forbid(unsafe_code)]

use super::{policy::ResourceLimits, process, schema};
use crate::{cancelled, digest, io_error};
use athena_core::{
    engineering::ExecutionStatus,
    v040::{
        CapabilityRef, ExecutionReceipt, PermissionGrant, ProvenanceRef, SurfacePlacement,
        ToolInvocation,
    },
    EngineError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

pub const RUNTIME_VERSION: &str = "0.4.0";
const MAX_MANIFEST: usize = 64 << 10;
const MAX_ENTRY: usize = 256 << 10;
const MAX_PACKAGE: usize = 1 << 20;
const MAX_PACKAGES: usize = 64;

type Result<T> = std::result::Result<T, EngineError>;

fn invalid(detail: &str) -> EngineError {
    EngineError::new("plugin_manifest", detail)
}

fn denied() -> EngineError {
    EngineError::new(
        "plugin_permission",
        "The active project requires an issued grant for this plugin and tool.",
    )
}

fn id(value: &str) -> bool {
    value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !value.contains("..")
        && !value.ends_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn semver(version: &str) -> bool {
    fn numeric(value: &str) -> bool {
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
    }
    fn identifiers(value: &str, prerelease: bool) -> bool {
        value.split('.').all(|s| {
            !s.is_empty()
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !(prerelease && numeric(s) && s.len() > 1 && s.starts_with('0'))
        })
    }
    let (release, build) = version
        .split_once('+')
        .map_or((version, None), |(r, b)| (r, Some(b)));
    let (core, pre) = release
        .split_once('-')
        .map_or((release, None), |(c, p)| (c, Some(p)));
    version.len() <= 128
        && core.split('.').count() == 3
        && core
            .split('.')
            .all(|n| numeric(n) && (n == "0" || !n.starts_with('0')))
        && pre.is_none_or(|p| identifiers(p, true))
        && build.is_none_or(|b| identifiers(b, false))
}

fn origin(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.origin().ascii_serialization() == value
            && url.port() != Some(0)
            && url.host_str().is_some_and(|h| {
                h.split('.').all(|label| {
                    !label.is_empty()
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                })
            })
    })
}

fn unique<'a>(values: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    values.into_iter().all(|v| seen.insert(v))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub schema_version: u16,
    pub plugin_id: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub runtime_compatibility: String,
    pub supported_platforms: Vec<String>,
    pub tools: Vec<ToolDescriptor>,
    pub required_permissions: Vec<CapabilityRef>,
    #[serde(default)]
    pub network_requirements: Option<Vec<String>>,
    pub surfaces: Vec<SurfaceDescriptor>,
    pub artifact_types: Vec<String>,
    pub installation_requirements: InstallationRequirements,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDescriptor {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallationRequirements {
    pub runtime: String,
    pub entry: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceDescriptor {
    pub id: String,
    pub placement: SurfacePlacement,
    pub media_type: String,
    pub entry: String,
    pub csp: SurfaceCsp,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceCsp {
    pub connect_domains: Vec<String>,
    pub resource_domains: Vec<String>,
}

impl PluginManifest {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1
            || !id(&self.plugin_id)
            || !semver(&self.version)
            || self.author.trim().is_empty()
            || self.license.trim().is_empty()
            || self.runtime_compatibility != RUNTIME_VERSION
        {
            return Err(invalid("Expected schema 1, plugin ID, SemVer, author, license and a compatible runtime pin."));
        }
        if self.supported_platforms.is_empty()
            || !self
                .supported_platforms
                .iter()
                .all(|s| matches!(s.as_str(), "linux" | "macos" | "windows"))
            || !unique(self.supported_platforms.iter().map(String::as_str))
            || self.installation_requirements.runtime != "python3"
            || !id(&self.installation_requirements.entry)
            || !self.installation_requirements.entry.ends_with(".py")
        {
            return Err(invalid("Invalid platform, runtime or package entry."));
        }
        if self.tools.is_empty()
            || self.tools.len() > 32
            || self.surfaces.len() > 16
            || !unique(self.tools.iter().map(|t| t.name.as_str()))
            || !unique(self.surfaces.iter().map(|s| s.id.as_str()))
        {
            return Err(invalid("Expected unique, bounded tool and surface IDs."));
        }
        let network = self.network_requirements.as_deref().unwrap_or_default();
        if network.len() > 16
            || !network.iter().all(|s| origin(s))
            || !unique(network.iter().map(String::as_str))
        {
            return Err(invalid(
                "Network access requires exact canonical HTTPS origins.",
            ));
        }
        let has = |cap: &str, scope: &str| {
            self.required_permissions
                .iter()
                .any(|p| p.capability_id == cap && p.scope == scope)
        };
        for tool in &self.tools {
            if !id(&tool.name) || tool.description.trim().is_empty() || !has("tool.run", &tool.name)
            {
                return Err(invalid(
                    "Each named tool requires a description and scoped tool.run permission.",
                ));
            }
            // The shared MCP parser rejects unsupported/missing schemas before matching any value.
            for schema in [&tool.input_schema, &tool.output_schema] {
                schema::matches(schema, &Value::Null)?;
            }
        }
        for surface in &self.surfaces {
            if !id(&surface.id)
                || !id(&surface.entry)
                || !surface.entry.ends_with(".html")
                || surface.media_type != "text/html"
                || !surface
                    .csp
                    .connect_domains
                    .iter()
                    .chain(&surface.csp.resource_domains)
                    .all(|s| network.contains(s))
            {
                return Err(invalid(
                    "Invalid HTML surface, package entry or undeclared CSP origin.",
                ));
            }
        }
        if !self.artifact_types.iter().all(|mime| {
            mime.split_once('/').is_some_and(|(a, b)| {
                id(a)
                    && !b.is_empty()
                    && b.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
            })
        }) {
            return Err(invalid("Expected concrete artifact media types."));
        }
        let mut capabilities = BTreeSet::new();
        for cap in &self.required_permissions {
            cap.validate()?;
            let valid_scope = match cap.capability_id.as_str() {
                "tool.run" => !cap.read_only && self.tools.iter().any(|t| t.name == cap.scope),
                "selection.send" | "artifact.read" => {
                    cap.read_only && self.surfaces.iter().any(|s| s.id == cap.scope)
                }
                "network.connect" => !cap.read_only && network.contains(&cap.scope),
                _ => false,
            };
            if !valid_scope
                || cap.version != "1"
                || !capabilities.insert((&cap.capability_id, &cap.scope))
            {
                return Err(invalid("Unknown, duplicate or unbounded capability."));
            }
        }
        if !network.iter().all(|s| has("network.connect", s)) {
            return Err(invalid(
                "Every network origin requires a matching capability.",
            ));
        }
        Ok(())
    }
}

/// Immutable snapshot of the reviewed package. Execution never reopens a mutable entry path.
pub struct PluginPackage {
    manifest: PluginManifest,
    code: Vec<u8>,
    html: BTreeMap<String, String>,
    pin: String,
}

impl PluginPackage {
    pub fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    pub fn digest(&self) -> &str {
        &self.pin
    }
    pub fn surface_html(&self, id: &str) -> Option<&str> {
        self.html.get(id).map(String::as_str)
    }

    fn load(mut read: impl FnMut(&str, usize) -> Result<Vec<u8>>) -> Result<Self> {
        let raw = read("plugin.json", MAX_MANIFEST)?;
        let manifest: PluginManifest =
            serde_json::from_slice(&raw).map_err(|e| invalid(&e.to_string()))?;
        manifest.validate()?;
        let code = read(&manifest.installation_requirements.entry, MAX_ENTRY)?;
        let mut pins = vec![digest(&raw), digest(&code)];
        let mut html = BTreeMap::new();
        let mut total = raw.len() + code.len();
        for s in &manifest.surfaces {
            let bytes = read(&s.entry, MAX_ENTRY)?;
            total += bytes.len();
            if total > MAX_PACKAGE {
                return Err(invalid("Package exceeds its byte limit."));
            }
            pins.push(digest(&bytes));
            html.insert(
                s.id.clone(),
                String::from_utf8(bytes).map_err(|_| invalid("Expected UTF-8 HTML."))?,
            );
        }
        Ok(Self {
            manifest,
            code,
            html,
            pin: digest(pins.concat().as_bytes()),
        })
    }

    /// Load one immediate child of a host-selected package directory.
    pub fn from_dir(parent: &Path, name: &str) -> Result<Self> {
        if !id(name) {
            return Err(invalid("Invalid package directory name."));
        }
        let parent = parent.canonicalize().map_err(io_error)?;
        let path = parent.join(name);
        if path.canonicalize().map_err(io_error)? != path || !path.is_dir() {
            return Err(invalid("Package directory escapes its root."));
        }
        #[cfg(unix)]
        {
            use rustix::fs::{open, openat, Mode, OFlags};
            let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            let root = open(&parent, flags | OFlags::DIRECTORY, Mode::empty())
                .map_err(|_| invalid("Invalid package root."))?;
            let dir = openat(&root, name, flags | OFlags::DIRECTORY, Mode::empty())
                .map_err(|_| invalid("Invalid package directory."))?;
            Self::load(|entry, cap| {
                let file = openat(&dir, entry, flags | OFlags::NONBLOCK, Mode::empty())
                    .map_err(|_| invalid("Invalid package file."))?;
                super::read_regular_file(File::from(file), cap)
            })
        }
        #[cfg(not(unix))]
        Self::load(|entry, cap| {
            let file = path.join(entry);
            if file.canonicalize().map_err(io_error)? != file {
                return Err(invalid("Unexpected package link."));
            }
            super::read_local_file(&path, entry, cap)
        })
    }
}

struct Installation {
    package: PluginPackage,
    enabled: bool,
    grants: BTreeMap<String, Vec<PermissionGrant>>,
}

/// Built-ins remain owned by the engineering catalog. Only external installations have local state.
#[derive(Default)]
pub struct PluginRuntime {
    installations: BTreeMap<String, Installation>,
}

pub enum CatalogEntry<'a> {
    BuiltIn(&'static super::Plugin),
    Package(&'a PluginPackage),
}

impl CatalogEntry<'_> {
    pub fn id(&self) -> &str {
        match self {
            Self::BuiltIn(p) => &p.manifest().plugin.id,
            Self::Package(p) => &p.manifest.plugin_id,
        }
    }
}

fn issued_at() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
        .to_string()
}

fn nonce() -> Result<String> {
    // The supplied executor and grant issuer currently run on Linux hosts.
    let mut bytes = [0; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(io_error)?;
    Ok(digest(&bytes))
}

impl PluginRuntime {
    pub fn list(&self) -> impl Iterator<Item = CatalogEntry<'_>> {
        super::list().map(CatalogEntry::BuiltIn).chain(
            self.installations
                .values()
                .map(|i| CatalogEntry::Package(&i.package)),
        )
    }

    pub fn discover_from_dir(dir: &Path) -> Result<Self> {
        let root = dir.canonicalize().map_err(io_error)?;
        let mut runtime = Self::default();
        for entry in fs::read_dir(&root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let ty = entry.file_type().map_err(io_error)?;
            if ty.is_symlink() {
                return Err(invalid("Package directory links are forbidden."));
            }
            if ty.is_dir() {
                let package = PluginPackage::from_dir(
                    &root,
                    entry
                        .file_name()
                        .to_str()
                        .ok_or_else(|| invalid("Invalid package name."))?,
                )?;
                runtime.register(package)?;
            }
        }
        Ok(runtime)
    }

    pub fn register(&mut self, package: PluginPackage) -> Result<()> {
        let id = &package.manifest.plugin_id;
        if self.installations.len() >= MAX_PACKAGES || self.list().any(|e| e.id() == id) {
            return Err(invalid(
                "Plugin catalog is full or ID is already registered.",
            ));
        }
        self.installations.insert(
            id.clone(),
            Installation {
                package,
                enabled: false,
                grants: BTreeMap::new(),
            },
        );
        Ok(())
    }

    fn installation_mut(&mut self, id: &str) -> Result<&mut Installation> {
        self.installations
            .get_mut(id)
            .ok_or_else(|| invalid("Unknown SDK installation."))
    }

    pub fn enable(&mut self, id: &str) -> Result<()> {
        let i = self.installation_mut(id)?;
        if !i
            .package
            .manifest
            .supported_platforms
            .iter()
            .any(|p| p == std::env::consts::OS)
        {
            return Err(invalid("Unsupported host platform."));
        }
        i.enabled = true;
        Ok(())
    }
    pub fn disable(&mut self, id: &str) -> Result<()> {
        let i = self.installation_mut(id)?;
        i.enabled = false;
        i.grants.clear();
        Ok(())
    }
    pub fn uninstall(&mut self, id: &str) -> Result<()> {
        self.installations
            .remove(id)
            .ok_or_else(|| invalid("Unknown SDK installation."))?;
        Ok(())
    }

    /// Atomically replace this project's approval. The caller is the trusted host approval broker.
    pub fn negotiate_permissions(
        &mut self,
        project_id: &str,
        plugin_id: &str,
        approved_capabilities: &[CapabilityRef],
    ) -> Result<Vec<PermissionGrant>> {
        let i = self.installation_mut(plugin_id)?;
        let required = &i.package.manifest.required_permissions;
        if !i.enabled
            || !id(project_id)
            || approved_capabilities.len() != required.len()
            || !required.iter().all(|c| approved_capabilities.contains(c))
        {
            return Err(denied());
        }
        let mut grants = Vec::new();
        for cap in required {
            grants.push(PermissionGrant {
                grant_id: nonce()?,
                project_id: project_id.into(),
                capability: cap.clone(),
                single_use: false,
                issued_at: issued_at(),
                expires_at: None,
                scope_digest: Some(digest(
                    json!([project_id, plugin_id, i.package.pin, cap])
                        .to_string()
                        .as_bytes(),
                )),
            });
        }
        i.grants.insert(project_id.into(), grants.clone());
        Ok(grants)
    }

    pub async fn invoke_tool(
        &self,
        invocation: ToolInvocation,
        executor: &PythonExecutor,
        cancel: &CancellationToken,
    ) -> Result<ToolResult> {
        invocation.validate()?;
        let i = invocation
            .plugin_id
            .as_ref()
            .and_then(|id| self.installations.get(id))
            .ok_or_else(denied)?;
        let manifest = &i.package.manifest;
        let grant = invocation.grant.as_ref().ok_or_else(denied)?;
        if !i.enabled
            || manifest.runtime_compatibility != RUNTIME_VERSION
            || grant.capability.capability_id != "tool.run"
            || grant.capability.scope != invocation.tool_name
            || !i
                .grants
                .get(&invocation.project_id)
                .is_some_and(|g| g.contains(grant))
        {
            return Err(denied());
        }
        let tool = manifest
            .tools
            .iter()
            .find(|t| t.name == invocation.tool_name)
            .ok_or_else(denied)?;
        let arguments =
            serde_json::to_vec(&invocation.arguments).map_err(|_| invalid("Invalid arguments."))?;
        if arguments.len() > MAX_ENTRY
            || !schema::matches(&tool.input_schema, &invocation.arguments)?
        {
            return Err(EngineError::new(
                "plugin_input",
                "Input does not match the tool schema or byte limit.",
            ));
        }
        let started_at = issued_at();
        let execution = executor
            .execute(&i.package.code, tool, &arguments, cancel)
            .await;
        let (output, status, exit_code, summary) = match execution {
            Ok(value) => (
                Some(value),
                ExecutionStatus::Completed,
                Some(0),
                "completed",
            ),
            Err((error, code)) => {
                let status = match error.code {
                    "cancelled" => ExecutionStatus::Cancelled,
                    "tool_timeout" => ExecutionStatus::TimedOut,
                    _ => ExecutionStatus::Failed,
                };
                (None, status, code, error.code)
            }
        };
        let finished_at = issued_at();
        let receipt = ExecutionReceipt {
            receipt_id: nonce()?,
            invocation_id: invocation.invocation_id,
            project_id: invocation.project_id.clone(),
            status,
            started_at,
            finished_at: finished_at.clone(),
            summary: summary.into(),
            exit_code,
            output_digests: output
                .iter()
                .map(|v| digest(v.to_string().as_bytes()))
                .collect(),
            provenance: ProvenanceRef {
                source_kind: "plugin_tool".into(),
                source_id: format!("{}/{}", manifest.plugin_id, tool.name),
                project_id: invocation.project_id,
                digest: Some(i.package.pin.clone()),
                tool_version: Some(manifest.version.clone()),
                seed: None,
                recorded_at: Some(finished_at),
            },
        };
        receipt.validate()?;
        Ok(ToolResult { output, receipt })
    }
}

#[derive(Debug, Serialize)]
pub struct ToolResult {
    pub output: Option<Value>,
    pub receipt: ExecutionReceipt,
}

/// Fixed compute-only Python transport. Hosts may lower the wall-time and output ceilings.
pub struct PythonExecutor {
    limits: ResourceLimits,
}

impl Default for PythonExecutor {
    fn default() -> Self {
        Self {
            limits: ResourceLimits {
                timeout: Duration::from_secs(5),
                max_stream_bytes: MAX_ENTRY,
            },
        }
    }
}

impl PythonExecutor {
    pub fn new(limits: ResourceLimits) -> Result<Self> {
        if limits.timeout.is_zero()
            || limits.timeout > Duration::from_secs(10)
            || !(1..=MAX_ENTRY).contains(&limits.max_stream_bytes)
        {
            return Err(invalid("Invalid executor limits."));
        }
        Ok(Self { limits })
    }

    async fn execute(
        &self,
        code: &[u8],
        tool: &ToolDescriptor,
        args: &[u8],
        cancel: &CancellationToken,
    ) -> std::result::Result<Value, (EngineError, Option<i32>)> {
        let no_exit = |err| (err, None);
        if cancel.is_cancelled() {
            return Err(no_exit(cancelled()));
        }
        if !cfg!(target_os = "linux") {
            return Err(no_exit(EngineError::new(
                "plugin_platform",
                "The Python executor requires Linux seccomp.",
            )));
        }
        let work = tempfile::tempdir().map_err(io_error).map_err(no_exit)?;
        for (name, bytes) in [("tool.py", code), ("input.json", args)] {
            fs::write(work.path().join(name), bytes)
                .map_err(io_error)
                .map_err(no_exit)?;
        }
        let mut cmd = process::command(Path::new("/usr/bin/python3"), work.path());
        cmd.args(["-I", "-S", "-B", "-c", PYTHON_WORKER, &tool.name]);
        let out = process::run(
            &mut cmd,
            self.limits.timeout,
            self.limits.max_stream_bytes,
            cancel,
        )
        .await
        .map_err(no_exit)?;
        let bad_output = || {
            (
                EngineError::new("plugin_output", "Worker failed or produced invalid output."),
                out.code,
            )
        };
        if out.code != Some(0) {
            return Err(bad_output());
        }
        let output = serde_json::from_slice(&out.stdout).map_err(|_| bad_output())?;
        if !schema::matches(&tool.output_schema, &output).map_err(no_exit)? {
            return Err(bad_output());
        }
        Ok(output)
    }
}

// All imports and staging reads happen in trusted code. Only CPU/memory, clocks,
// stdio and normal interpreter shutdown remain available when guest code begins.
const PYTHON_WORKER: &str = r#"
import csv, ctypes, errno, io, json, math, os, resource, statistics, sys
for kind, limit in [(resource.RLIMIT_CORE, 0), (resource.RLIMIT_FSIZE, 0),
                    (resource.RLIMIT_AS, 128 << 20), (resource.RLIMIT_CPU, 10)]:
    soft, hard = resource.getrlimit(kind)
    ceiling = min(n for n in (soft, hard, limit) if n >= 0)
    resource.setrlimit(kind, (ceiling, ceiling))
with open('tool.py', 'rb') as f:
    source = f.read()
with open('input.json', 'rb') as f:
    arguments = json.load(f)
lib = ctypes.CDLL('libseccomp.so.2')
lib.seccomp_init.argtypes = [ctypes.c_uint32]
lib.seccomp_init.restype = ctypes.c_void_p
lib.seccomp_syscall_resolve_name.argtypes = [ctypes.c_char_p]
lib.seccomp_rule_add.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int, ctypes.c_uint]
lib.seccomp_load.argtypes = [ctypes.c_void_p]
lib.seccomp_release.argtypes = [ctypes.c_void_p]
ctx = lib.seccomp_init(0x00050000 | errno.EPERM)
if not ctx:
    raise RuntimeError('seccomp unavailable')
for name in ('read', 'write', 'close', 'brk', 'mmap', 'munmap', 'mremap', 'mprotect',
             'madvise', 'futex', 'clock_gettime', 'rt_sigreturn', 'exit', 'exit_group'):
    number = lib.seccomp_syscall_resolve_name(name.encode('ascii'))
    if number < 0 or lib.seccomp_rule_add(ctx, 0x7fff0000, number, 0):
        raise RuntimeError('seccomp rule unavailable')
os.closerange(3, os.sysconf('SC_OPEN_MAX'))
if lib.seccomp_load(ctx):
    raise RuntimeError('seccomp unavailable')
lib.seccomp_release(ctx)
guest = {'__name__': 'athena_plugin'}
exec(compile(source, 'tool.py', 'exec'), guest)
print(json.dumps(guest['execute'](sys.argv[1], arguments), allow_nan=False))
"#;
