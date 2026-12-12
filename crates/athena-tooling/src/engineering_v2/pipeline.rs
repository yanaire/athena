//! Typed admission, bounded system-tool discovery, execution and evidence publication.
use super::workflows::*;
use crate::plugins::{
    policy::{ExecutionPolicy, FilesystemPolicy, ResourceLimits},
    process,
};
use athena_core::{
    engineering::ExecutionStatus,
    surface::VerificationLevel,
    v040::{
        ArtifactRef, CapabilityRef as GrantCapability, ExecutionReceipt, PermissionGrant,
        ProvenanceRef,
    },
    EngineError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

pub(super) fn invalid(message: &'static str) -> EngineError {
    EngineError::new("engineering_input", message)
}
pub(super) fn rejected(message: &'static str) -> EngineError {
    EngineError::new("engineering_verification", message)
}
fn denied() -> EngineError {
    EngineError::new(
        "engineering_permission",
        "A current authenticated project and workflow grant is required.",
    )
}
fn unavailable() -> EngineError {
    EngineError::new(
        "engineering_unavailable",
        "Required system tool or isolated launcher unavailable.",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SiUnit {
    Ohm,
    Farad,
    Henry,
    Hertz,
    Volt,
    Second,
    Millimeter,
    Meter,
    Dimensionless,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalQuantity {
    pub value: f64,
    pub unit: SiUnit,
}

impl PhysicalQuantity {
    pub const fn new(value: f64, unit: SiUnit) -> Self {
        Self { value, unit }
    }

    /// Return the positive value in base SI, after checking the requested dimension.
    pub fn positive_si(self, expected: SiUnit) -> Result<f64, EngineError> {
        let base = |unit| {
            if unit == SiUnit::Millimeter {
                SiUnit::Meter
            } else {
                unit
            }
        };
        if base(self.unit) != base(expected) {
            return Err(invalid("Incompatible physical dimension."));
        }
        let value = if self.unit == SiUnit::Millimeter {
            self.value * 1e-3
        } else {
            self.value
        };
        if !value.is_finite() || value <= 0. {
            return Err(invalid("Expected a positive finite SI quantity."));
        }
        Ok(value)
    }
}

/// Observed installation details, separate from the v040 permission capability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CapabilityRef {
    pub name: String,
    pub available: bool,
    pub status: InstallationStatus,
    pub version: Option<String>,
    pub binary_path: Option<PathBuf>,
    pub isolation_status: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InstallationStatus {
    Available,
    NotInstalled,
    ProbeFailed,
    Unsupported,
}

const PACKAGES: &[&str] = &["numpy", "scipy", "matplotlib", "pandas", "sklearn", "sympy"];
const OPTIONAL_CLI: &[(&str, &[&str])] = &[
    (
        "freecadcmd",
        &["freecadcmd", "FreeCADCmd", "freecadcmd-python3"],
    ),
    ("cadquery", &["cadquery", "cq-cli", "cadquery-cli"]),
    ("gmsh", &["gmsh"]),
];
const LIMIT: Duration = Duration::from_secs(60);
fn limits(timeout: Duration) -> ResourceLimits {
    ResourceLimits {
        timeout,
        max_stream_bytes: 64 << 10,
    }
}

/// The Windows launcher has no verified isolation for these external workflows.
pub fn isolation_status(os: &str) -> &'static str {
    if os == "linux"
        && cfg!(target_os = "linux")
        && ExecutionPolicy::for_native_host(limits(LIMIT)).filesystem
            == FilesystemPolicy::ReadOnlyHostWithWritableWorkdir
    {
        "linux_read_only_host_and_process_group"
    } else {
        "unsupported"
    }
}

struct Context<'a> {
    deadline: Instant,
    cancel: &'a CancellationToken,
}
impl Context<'_> {
    fn remaining(&self) -> Result<Duration, EngineError> {
        if self.cancel.is_cancelled() {
            return Err(crate::cancelled());
        }
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(crate::timeout)
    }

    async fn launch(
        &self,
        name: &str,
        path: &Path,
        args: &[&str],
        work: &Path,
    ) -> Result<process::ProcessOutput, EngineError> {
        if isolation_status(std::env::consts::OS) == "unsupported" {
            return Err(unavailable());
        }
        let out = process::execute(
            name,
            path,
            args,
            work,
            limits(self.remaining()?),
            self.cancel,
        )
        .await?;
        if out.receipt.cancelled {
            return Err(crate::cancelled());
        }
        if out.receipt.timed_out {
            return Err(crate::timeout());
        }
        Ok(out)
    }
}

const PROBE_PYTHON: &str = r#"
import importlib, json, platform, sys
versions = {'python3': platform.python_version()}
for name in sys.argv[1:]:
    try:
        versions[name] = importlib.import_module(name).__version__
    except ModuleNotFoundError as e:
        versions[name] = None if e.name == name else ''
    except Exception:
        versions[name] = ''
print(json.dumps(versions))
"#;

fn capability(
    name: &str,
    path: Option<&Path>,
    status: InstallationStatus,
    version: Option<String>,
) -> CapabilityRef {
    CapabilityRef {
        name: name.into(),
        available: status == InstallationStatus::Available,
        status,
        version,
        binary_path: path.map(Path::to_owned),
        isolation_status: isolation_status(std::env::consts::OS),
    }
}

async fn probe(
    context: &Context<'_>,
    work: &Path,
    requested: &[&str],
    optional: bool,
) -> Result<Vec<CapabilityRef>, EngineError> {
    use InstallationStatus::*;
    let mut out = Vec::new();
    let python = Path::new("/usr/bin/python3");
    let packages: Vec<_> = PACKAGES
        .iter()
        .copied()
        .filter(|p| requested.contains(p))
        .collect();
    let mut args = vec!["-I", "-c", PROBE_PYTHON];
    args.extend(&packages);
    let supported = isolation_status(std::env::consts::OS) != "unsupported";
    let versions: Option<BTreeMap<String, Option<String>>> = if supported && python.is_file() {
        let p = context.launch("probe.python3", python, &args, work).await?;
        p.receipt
            .exit_code
            .filter(|&code| code == 0)
            .and_then(|_| serde_json::from_slice(&p.stdout).ok())
    } else {
        None
    };
    for name in std::iter::once("python3").chain(packages) {
        let (status, version) = if !supported {
            (Unsupported, None)
        } else if !python.is_file() {
            (NotInstalled, None)
        } else {
            match versions.as_ref().and_then(|v| v.get(name)) {
                Some(Some(v)) if !v.is_empty() => (Available, Some(v.clone())),
                Some(None) => (NotInstalled, None),
                _ => (ProbeFailed, None),
            }
        };
        out.push(capability(
            name,
            python.is_file().then_some(python),
            status,
            version,
        ));
    }
    let mut programs = Vec::new();
    if requested.contains(&"ngspice") {
        programs.push(("ngspice", crate::engineering::installed()));
    }
    if optional {
        for &(name, aliases) in OPTIONAL_CLI {
            let path = std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .filter(|dir| dir.is_absolute())
                    .flat_map(|dir| aliases.iter().map(move |alias| dir.join(alias)))
                    .find(|p| p.is_file())
            });
            programs.push((name, path));
        }
    }
    for (name, path) in programs {
        let Some(path) = path else {
            out.push(capability(
                name,
                None,
                if supported { NotInstalled } else { Unsupported },
                None,
            ));
            continue;
        };
        // Never execute a PATH-injected program from a project or home directory.
        let trusted = path
            .canonicalize()
            .is_ok_and(|p| p.starts_with("/usr/bin") || p.starts_with("/usr/local/bin"));
        if !supported || !trusted {
            out.push(capability(name, Some(&path), Unsupported, None));
            continue;
        }
        let p = context.launch(name, &path, &["--version"], work).await?;
        let version = String::from_utf8_lossy(&p.stdout)
            .lines()
            .chain(String::from_utf8_lossy(&p.stderr).lines())
            .find(|s| s.chars().any(|c| c.is_ascii_digit()))
            .map(|s| s.trim().to_owned());
        let status = if p.receipt.exit_code == Some(0) && version.is_some() {
            Available
        } else {
            ProbeFailed
        };
        out.push(capability(name, Some(&path), status, version));
    }
    Ok(out)
}

/// Read-only inventory. Workflows repeat their own probes inside the admitted project job.
pub async fn discover_engineering_capabilities() -> Vec<CapabilityRef> {
    let mut names = vec!["python3", "ngspice"];
    names.extend(PACKAGES);
    let cancel = CancellationToken::new();
    let context = Context {
        deadline: Instant::now() + LIMIT,
        cancel: &cancel,
    };
    if let Ok(dir) = tempfile::tempdir() {
        if let Ok(rows) = probe(&context, dir.path(), &names, true).await {
            return rows;
        }
    }
    names.extend(OPTIONAL_CLI.iter().map(|(name, _)| *name));
    names
        .into_iter()
        .map(|n| capability(n, None, InstallationStatus::ProbeFailed, None))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum VerificationStatus {
    Verified,
    Failed,
    Partial,
    Unavailable,
}

#[derive(Debug, Serialize)]
pub struct VerificationReport {
    pub status: VerificationStatus,
    pub detail: String,
    pub metrics: Value,
}

#[derive(Debug, Serialize)]
pub struct WorkflowResult {
    pub receipt: ExecutionReceipt,
    pub artifacts: Vec<ArtifactRef>,
    pub capabilities: Vec<CapabilityRef>,
    pub verification: VerificationReport,
}

impl Workflow {
    pub fn permission_capability(&self) -> GrantCapability {
        GrantCapability {
            capability_id: self.id().into(),
            scope: "project".into(),
            version: "2".into(),
            read_only: false,
        }
    }
    pub fn scope_digest(&self, project_id: &str) -> Result<String, EngineError> {
        self.validate()?;
        Ok(crate::digest(
            &serde_json::to_vec(&(project_id, self))
                .map_err(|_| invalid("Cannot encode workflow."))?,
        ))
    }
}

fn now_us() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
}

// The v040 SDK emits decimal Unix microseconds. Also accept UTC ISO dates used by its wire fixtures.
fn timestamp(s: &str) -> Option<u128> {
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse().ok();
    }
    if !s.is_ascii()
        || s.len() < 20
        || !s.ends_with('Z')
        || &s[4..5] != "-"
        || &s[7..8] != "-"
        || &s[10..11] != "T"
        || &s[13..14] != ":"
        || &s[16..17] != ":"
    {
        return None;
    }
    let number = |v: &str| {
        v.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| v.parse::<u64>().ok())
            .flatten()
    };
    let year = number(&s[..4])?;
    let month = number(&s[5..7])?;
    let day = number(&s[8..10])?;
    let h = number(&s[11..13])?;
    let m = number(&s[14..16])?;
    let sec = number(&s[17..19])?;
    let micros = match &s[19..s.len() - 1] {
        "" => 0,
        fraction => {
            let f = fraction.strip_prefix('.')?;
            if !(1..=6).contains(&f.len()) {
                return None;
            }
            number(f)? * 10u64.pow(6 - f.len() as u32)
        }
    };
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let months = [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if year < 1970
        || !(1..=12).contains(&month)
        || !(1..=months[month as usize - 1]).contains(&day)
        || h >= 24
        || m >= 60
        || sec >= 60
    {
        return None;
    }
    let leaps_before = |y: u64| (y - 1) / 4 - (y - 1) / 100 + (y - 1) / 400;
    let days = (year - 1970) * 365 + leaps_before(year) - leaps_before(1970)
        + months[..month as usize - 1].iter().sum::<u64>()
        + day
        - 1;
    Some(u128::from(
        (((days * 24 + h) * 60 + m) * 60 + sec) * 1_000_000 + micros,
    ))
}

pub struct EngineeringV2Runner {
    project_id: String,
    root: PathBuf,
    grants: Vec<PermissionGrant>,
    timeout: Duration,
}

impl EngineeringV2Runner {
    /// The host supplies its trusted project mapping and authenticated approval records.
    pub fn new(
        project_id: &str,
        project_root: &Path,
        authenticated_grants: &[PermissionGrant],
    ) -> Result<Self, EngineError> {
        let root = project_root.canonicalize().map_err(crate::io_error)?;
        if project_id.trim().is_empty()
            || !root.is_dir()
            || root.parent().is_none()
            || root != project_root
        {
            return Err(invalid(
                "Expected a canonical absolute project directory and a project ID.",
            ));
        }
        Ok(Self {
            project_id: project_id.into(),
            root,
            grants: authenticated_grants.to_vec(),
            timeout: LIMIT,
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, EngineError> {
        if timeout.is_zero() || timeout > LIMIT {
            return Err(invalid(
                "Workflow timeout must be positive and at most 60 seconds.",
            ));
        }
        self.timeout = timeout;
        Ok(self)
    }

    fn admit(
        &self,
        flow: Workflow,
        grant: Option<&PermissionGrant>,
    ) -> Result<Duration, EngineError> {
        flow.validate()?;
        let grant = grant.ok_or_else(denied)?;
        grant.validate().map_err(|_| denied())?;
        let now = now_us();
        if grant.project_id != self.project_id
            || grant.capability != flow.permission_capability()
            || !self.grants.contains(grant)
            || timestamp(&grant.issued_at).ok_or_else(denied)? > now
            || grant
                .scope_digest
                .as_ref()
                .is_some_and(|d| flow.scope_digest(&self.project_id).ok().as_ref() != Some(d))
        {
            return Err(denied());
        }
        let mut timeout = self.timeout;
        if let Some(expiry) = &grant.expires_at {
            let remaining = timestamp(expiry)
                .and_then(|e| e.checked_sub(now))
                .filter(|d| *d > 0)
                .ok_or_else(denied)?;
            timeout = timeout.min(Duration::from_micros(
                u64::try_from(remaining).unwrap_or(u64::MAX),
            ));
        }
        if self.root.canonicalize().map_err(crate::io_error)? != self.root {
            return Err(invalid("Project root moved."));
        }
        if grant.single_use {
            let marker = format!(
                ".engineering-grant-{}",
                crate::digest(grant.grant_id.as_bytes())
            );
            fs::File::create_new(self.root.join(marker)).map_err(|_| denied())?;
        }
        Ok(timeout)
    }

    pub async fn run(
        &self,
        flow: Workflow,
        grant: Option<&PermissionGrant>,
        cancel: &CancellationToken,
    ) -> Result<WorkflowResult, EngineError> {
        self.run_with_inventory_check(flow, grant, cancel, |_| true)
            .await
    }

    /// Run a workflow whose native approval includes a specific solver inventory.
    pub async fn run_with_inventory_check(
        &self,
        flow: Workflow,
        grant: Option<&PermissionGrant>,
        cancel: &CancellationToken,
        matches_approval: impl FnOnce(&[CapabilityRef]) -> bool,
    ) -> Result<WorkflowResult, EngineError> {
        let timeout = self.admit(flow, grant)?;
        let started = now_us().to_string();
        let context = Context {
            deadline: Instant::now() + timeout,
            cancel,
        };
        let work = tempfile::Builder::new()
            .prefix(".engineering-work-")
            .tempdir_in(&self.root)
            .map_err(crate::io_error)?;
        let invocation = work
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut job = Job {
            context,
            capabilities: vec![],
            last_exit: None,
        };
        let outcome = async {
            job.context.remaining()?;
            job.capabilities = probe(
                &job.context,
                work.path(),
                flow.required_tools(),
                matches!(flow, Workflow::Cad(_)),
            )
            .await?;
            if !matches_approval(&job.capabilities) {
                return Err(EngineError::new(
                    "engineering_environment_changed",
                    "The solver inventory changed. Preview and approve a new plan.",
                ));
            }
            for name in flow.required_tools() {
                job.program(name)?;
            }
            let evidence = solve(&mut job, work.path(), flow).await?;
            job.context.remaining()?;
            let metrics = verify(flow, &evidence)?;
            let artifacts = self.publish(&evidence, &job.context)?;
            Ok::<_, EngineError>((metrics, artifacts))
        }
        .await;
        let (status, verification, artifacts) = match outcome {
            Ok((metrics, artifacts)) => (
                ExecutionStatus::Completed,
                VerificationReport {
                    status: VerificationStatus::Verified,
                    detail: "Independent checks passed.".into(),
                    metrics,
                },
                artifacts,
            ),
            Err(e) => {
                let status = match e.code {
                    "cancelled" => ExecutionStatus::Cancelled,
                    "tool_timeout" => ExecutionStatus::TimedOut,
                    _ => ExecutionStatus::Failed,
                };
                let verification_status = match e.code {
                    "engineering_verification" => VerificationStatus::Failed,
                    _ => VerificationStatus::Unavailable,
                };
                (
                    status,
                    VerificationReport {
                        status: verification_status,
                        detail: e.to_string(),
                        metrics: Value::Null,
                    },
                    vec![],
                )
            }
        };
        let output_digests: Vec<_> = artifacts.iter().map(|a| a.sha256.clone()).collect();
        let digest = crate::digest(
            &serde_json::to_vec(&(
                flow.scope_digest(&self.project_id)?,
                &job.capabilities,
                &output_digests,
                status,
            ))
            .map_err(|_| invalid("Cannot encode receipt evidence."))?,
        );
        let finished = now_us().to_string();
        let receipt = ExecutionReceipt {
            receipt_id: format!("receipt-{invocation}"),
            invocation_id: invocation,
            project_id: self.project_id.clone(),
            status,
            started_at: started,
            finished_at: finished.clone(),
            output_digests,
            exit_code: job.last_exit,
            summary: verification.detail.clone(),
            provenance: ProvenanceRef {
                source_kind: "engineering_v2".into(),
                source_id: flow.id().into(),
                project_id: self.project_id.clone(),
                digest: Some(digest),
                tool_version: Some("2".into()),
                seed: match flow {
                    Workflow::MachineLearning(i) => Some(i.seed.into()),
                    _ => None,
                },
                recorded_at: Some(finished),
            },
        };
        receipt.validate()?;
        Ok(WorkflowResult {
            receipt,
            artifacts,
            capabilities: job.capabilities,
            verification,
        })
    }

    fn publish(
        &self,
        evidence: &Evidence,
        context: &Context<'_>,
    ) -> Result<Vec<ArtifactRef>, EngineError> {
        // Publish only the exact snapshots consumed by the verifier, excluding worker caches and logs.
        let dest = tempfile::Builder::new()
            .prefix("engineering-artifacts-")
            .tempdir_in(&self.root)
            .map_err(crate::io_error)?;
        let mut refs = Vec::new();
        for (&name, bytes) in &evidence.0 {
            let media_type = match name.rsplit('.').next() {
                Some("json") => "application/json",
                Some("png") => "image/png",
                Some("csv") => "text/csv",
                Some("stl") => "model/stl",
                _ => "text/plain",
            };
            fs::write(dest.path().join(name), bytes).map_err(crate::io_error)?;
            let a = ArtifactRef {
                project_id: self.project_id.clone(),
                artifact_id: format!(
                    "{}/{name}",
                    dest.path()
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                ),
                version: 1,
                sha256: crate::digest(bytes),
                size_bytes: bytes.len() as u64,
                media_type: media_type.into(),
                verification_level: if media_type == "image/png" || name == "circuit.cir" {
                    VerificationLevel::IntegrityVerified
                } else {
                    VerificationLevel::IndependentlyVerified
                },
            };
            a.validate()?;
            refs.push(a);
        }
        context.remaining()?;
        let _ = dest.keep();
        Ok(refs)
    }
}

pub(super) struct Job<'a> {
    context: Context<'a>,
    capabilities: Vec<CapabilityRef>,
    last_exit: Option<i32>,
}
impl Job<'_> {
    fn program(&self, name: &str) -> Result<PathBuf, EngineError> {
        self.capabilities
            .iter()
            .find(|c| c.name == name && c.available)
            .and_then(|c| c.binary_path.clone())
            .ok_or_else(unavailable)
    }
    pub(super) async fn execute(
        &mut self,
        name: &str,
        args: &[&str],
        work: &Path,
    ) -> Result<(), EngineError> {
        self.last_exit = None;
        let out = self
            .context
            .launch(name, &self.program(name)?, args, work)
            .await?;
        self.last_exit = out.receipt.exit_code;
        if self.last_exit != Some(0) {
            return Err(EngineError::new(
                "engineering_process",
                format!("{name} exited with {:?}.", self.last_exit),
            ));
        }
        Ok(())
    }
}

#[derive(PartialEq)]
pub(super) struct Evidence(BTreeMap<&'static str, Vec<u8>>);
impl Evidence {
    pub(super) fn read(dir: &Path, names: &[&'static str]) -> Result<Self, EngineError> {
        let mut files = BTreeMap::new();
        for &name in names {
            let path = dir.join(name);
            let bad = || rejected("Missing, linked, nonregular or oversized evidence file.");
            if !path.symlink_metadata().map_err(|_| bad())?.is_file() {
                return Err(bad());
            }
            #[cfg(unix)]
            let f = {
                use rustix::fs::{open, Mode, OFlags};
                fs::File::from(
                    open(
                        &path,
                        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )
                    .map_err(|_| bad())?,
                )
            };
            #[cfg(not(unix))]
            let f = fs::File::open(path).map_err(|_| bad())?;
            let meta = f.metadata().map_err(crate::io_error)?;
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                return Err(bad());
            }
            const MAX: u64 = 8 << 20;
            if !meta.is_file() || !(1..=MAX).contains(&meta.len()) {
                return Err(bad());
            }
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            f.take(MAX + 1)
                .read_to_end(&mut bytes)
                .map_err(crate::io_error)?;
            if bytes.len() as u64 != meta.len() {
                return Err(bad());
            }
            files.insert(name, bytes);
        }
        Ok(Self(files))
    }
    fn bytes(&self, name: &str) -> Result<&[u8], EngineError> {
        self.0
            .get(name)
            .map(Vec::as_slice)
            .ok_or_else(|| rejected("Required evidence missing."))
    }
    fn json<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<T, EngineError> {
        serde_json::from_slice(self.bytes(name)?).map_err(|_| rejected("Malformed JSON evidence."))
    }
}

fn check(test: bool, message: &'static str) -> Result<(), EngineError> {
    if !test {
        return Err(rejected(message));
    }
    Ok(())
}

fn verify(flow: Workflow, e: &Evidence) -> Result<Value, EngineError> {
    match flow {
        Workflow::Circuit(i) => {
            verify_png(e.bytes("bode.png")?)?;
            verify_circuit(i, e)
        }
        Workflow::Biomedical(i) => {
            verify_png(e.bytes("signal.png")?)?;
            verify_signal(i, e)
        }
        Workflow::Cad(i) => verify_box(i, e.bytes("box.stl")?),
        Workflow::MachineLearning(i) => verify_ml(i, e),
    }
}

fn verify_png(bytes: &[u8]) -> Result<(), EngineError> {
    check(
        bytes.len() >= 45
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
            && bytes[16..20] != [0; 4]
            && bytes[20..24] != [0; 4]
            && bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82"),
        "Invalid PNG signature, dimensions or end chunk.",
    )
}

fn numbers<const N: usize>(s: &str) -> Result<[f64; N], EngineError> {
    let mut row = [0.; N];
    let mut cols = s
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    for col in &mut row {
        *col = cols
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|x| x.is_finite())
            .ok_or_else(|| rejected("Expected finite numeric evidence columns."))?;
    }
    check(cols.next().is_none(), "Unexpected evidence column.")?;
    Ok(row)
}

fn lines(bytes: &[u8]) -> Result<std::str::Lines<'_>, EngineError> {
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| rejected("Invalid numerical evidence encoding."))?
        .lines())
}

fn step_voltage(p: &Circuit, time: f64) -> f64 {
    if p.l == 0. {
        return -(-time / (p.r * p.c)).exp_m1();
    }
    let alpha = p.r / (2. * p.l);
    let w0 = 1. / (p.l * p.c).sqrt();
    let d = (alpha - w0) * (alpha + w0);
    if d.abs() <= w0 * w0 * 1e-12 {
        return 1. - (-alpha * time).exp() * (1. + alpha * time);
    }
    if d < 0. {
        let w = (-d).sqrt();
        1. - (-alpha * time).exp() * ((w * time).cos() + alpha / w * (w * time).sin())
    } else {
        let fast = alpha + d.sqrt();
        let slow = w0 * w0 / fast;
        1. - (fast * (-slow * time).exp() - slow * (-fast * time).exp()) / (fast - slow)
    }
}

fn verify_circuit(input: CircuitInput, e: &Evidence) -> Result<Value, EngineError> {
    use std::f64::consts::{FRAC_1_SQRT_2, TAU};
    let p = input.parameters()?;
    let mut max_db: f64 = 0.;
    let mut max_phase: f64 = 0.;
    let mut prev: Option<(f64, f64)> = None;
    let mut cutoff = None;
    let mut count = 0usize;
    for line in lines(e.bytes("ac.dat")?)? {
        let [hz, gain, phase] = numbers(line)?;
        check(hz > 0. && gain > 0., "Frequency and gain must be positive.")?;
        let w = TAU * hz;
        let real = 1. - w * w * p.l * p.c;
        let imag = w * p.r * p.c;
        let expected = 1. / real.hypot(imag);
        max_db = max_db.max((20. * (gain / expected).log10()).abs());
        max_phase = max_phase.max((phase + imag.atan2(real)).abs());
        if let Some((last_hz, last_gain)) = prev {
            let ratio: f64 = hz / last_hz;
            check(
                ratio > 1. && ratio < 1.04,
                "AC sweep has missing or unordered samples.",
            )?;
            if last_gain >= FRAC_1_SQRT_2 && gain <= FRAC_1_SQRT_2 {
                let fraction = (FRAC_1_SQRT_2 / last_gain).ln() / (gain / last_gain).ln();
                cutoff = Some(last_hz * ratio.powf(fraction));
            }
        } else {
            check((hz / p.start - 1.).abs() < 1e-8, "AC sweep start differs.")?;
        }
        prev = Some((hz, gain));
        count += 1;
    }
    check(
        count >= 8
            && prev.is_some_and(|(hz, _)| (0.96..=1.000001).contains(&(hz / p.stop)))
            && max_db < 0.2
            && max_phase < 0.001,
        "AC coverage, gain or phase outside tolerance.",
    )?;
    let rc_pole = 1. / (TAU * p.r * p.c);
    if p.l == 0. && p.start < rc_pole * 0.96 && p.stop > rc_pole * 1.04 {
        check(
            cutoff.is_some_and(|f| (f / rc_pole - 1.).abs() < 0.01),
            "Measured RC cutoff outside 1% tolerance.",
        )?;
    }
    let mut last = 0.;
    let mut final_voltage = 0.;
    let mut max_step: f64 = 0.;
    let mut n = 0usize;
    for line in lines(e.bytes("transient.dat")?)? {
        let [t, v] = numbers(line)?;
        check(
            (n != 0 || t == 0.) && (n == 0 || t > last) && t - last <= p.step * 1.001,
            "Transient has missing or unordered samples.",
        )?;
        max_step = max_step.max((v - step_voltage(&p, t)).abs());
        last = t;
        final_voltage = v;
        n += 1;
    }
    check(
        n >= 100 && (last / p.end_time - 1.).abs() < 1e-7 && max_step < 0.01,
        "Transient coverage or step response outside tolerance.",
    )?;
    Ok(
        json!({"rc_pole_hz":rc_pole,"measured_cutoff_hz":cutoff,"ac_samples":count,"max_gain_error_db":max_db,"max_phase_error_rad":max_phase,"transient_samples":n,"end_time_s":last,"end_voltage_v":final_voltage,"max_step_error_v":max_step}),
    )
}

#[derive(Deserialize)]
struct Features {
    rms_v: f64,
    snr_before_db: f64,
    snr_after_db: f64,
    dominant_hz: f64,
    peak_count: usize,
}

fn verify_signal(input: SignalInput, e: &Evidence) -> Result<Value, EngineError> {
    use std::f64::consts::TAU;
    let (fs, n, amp) = input.parameters()?;
    let mut rows = lines(e.bytes("signal.csv")?)?;
    check(
        rows.next() == Some("time_s,raw_v,filtered_v"),
        "Signal column schema differs.",
    )?;
    let mut power = 0.;
    let mut raw_error = 0.;
    let mut filtered_error = 0.;
    let mut filtered_power = 0.;
    let mut previous = [0.; 2];
    let mut peaks = 0;
    let mut count = 0;
    for (i, line) in rows.enumerate() {
        let [t, raw, y] = numbers(line)?;
        let expected_t = i as f64 / fs;
        let angle = TAU * expected_t;
        let clean = amp
            * ((1. + 0.25 * (2. * angle).sin()) * (40. * angle).sin() + 0.3 * (60. * angle).sin());
        let expected = clean + amp * (1.2 * (180. * angle).sin() + 0.6 * (220. * angle).sin());
        check(
            (t - expected_t).abs() < 1e-12 && (expected - raw).abs() < 1e-9 * amp,
            "Signal timebase or reference waveform differs.",
        )?;
        power += clean * clean;
        raw_error += (raw - clean).powi(2);
        filtered_error += (y - clean).powi(2);
        filtered_power += y * y;
        if i >= 2 && previous[1] > previous[0] && previous[1] > y && previous[1] >= amp * 0.4 {
            peaks += 1;
        }
        previous = [previous[1], y];
        count += 1;
    }
    let rms = (filtered_power / n as f64).sqrt();
    let before = 10. * (power / raw_error).log10();
    let after = 10. * (power / filtered_error).log10();
    let f: Features = e.json("features.json")?;
    check(
        count == n
            && (f.rms_v - rms).abs() < amp * 1e-9
            && (f.snr_before_db - before).abs() < 1e-8
            && (f.snr_after_db - after).abs() < 1e-8
            && after - before > 10.
            && f.peak_count == peaks
            && peaks > 0
            && (f.dominant_hz - 40.).abs() <= 1.,
        "Signal features or 10 dB SNR improvement outside tolerance.",
    )?;
    Ok(
        json!({"samples":count,"rms_v":rms,"snr_before_db":before,"snr_after_db":after,"snr_gain_db":after-before,"dominant_hz":f.dominant_hz,"peak_count":peaks}),
    )
}

pub fn verify_box(input: CadInput, bytes: &[u8]) -> Result<Value, EngineError> {
    let dims = input.millimeters()?;
    let m = super::stl_verify::verify(bytes, 12).map_err(rejected)?;
    check(
        m.triangle_count == 12
            && m.unique_vertex_count == 8
            && m.edge_count == 18
            && m.bbox_min == [0.; 3]
            && m.extents
                .iter()
                .zip(dims)
                .all(|(actual, expected)| (actual / expected - 1.).abs() < 1e-6)
            && (m.signed_volume / dims.iter().product::<f64>() - 1.).abs() < 1e-6,
        "STL topology, bounding box or volume outside tolerance.",
    )?;
    Ok(
        json!({"sha256":crate::digest(bytes),"triangles":m.triangle_count,"vertices":m.unique_vertex_count,"edges":m.edge_count,"watertight":true,"boundary_edges":0,"non_manifold_edges":0,"bbox_min_mm":m.bbox_min,"bbox_max_mm":m.bbox_max,"dx_mm":m.extents[0],"dy_mm":m.extents[1],"dz_mm":m.extents[2],"area_mm2":m.surface_area,"volume_mm3":m.signed_volume}),
    )
}

#[derive(Deserialize)]
struct Iris {
    x: Vec<[f64; 4]>,
    y: Vec<usize>,
    train: Vec<usize>,
    validation: Vec<usize>,
    test: Vec<usize>,
    mean: [f64; 4],
    variance: [f64; 4],
    fitted_samples: usize,
    predictions: Vec<usize>,
    dataset_sha256: String,
    coefficients: [[f64; 4]; 3],
    intercept: [f64; 3],
}
#[derive(Deserialize)]
struct MlMetrics {
    seed: u32,
    accuracy: f64,
    macro_f1: f64,
    validation_accuracy: f64,
}

fn verify_ml(input: MlInput, e: &Evidence) -> Result<Value, EngineError> {
    let d: Iris = e.json("evidence.json")?;
    let m: MlMetrics = e.json("metrics.json")?;
    let reported: [[usize; 3]; 3] = e.json("confusion.json")?;
    const IRIS_SHA: &str = "aa06b8008ceba42efc654be0f83fdafc786239c9e8f13146044d078f5aab8f23";
    check(
        d.x.len() == 150
            && d.y.len() == 150
            && d.train.len() == 90
            && d.validation.len() == 30
            && d.test.len() == 30
            && d.predictions.len() == 30
            && d.fitted_samples == 90
            && m.seed == input.seed,
        "ML dataset, fit or split sizes differ.",
    )?;
    let mut data = Vec::new();
    for row in &d.x {
        for x in row {
            data.extend(x.to_le_bytes());
        }
    }
    for &label in &d.y {
        data.extend((label as u64).to_le_bytes());
    }
    check(
        crate::digest(&data) == IRIS_SHA && d.dataset_sha256 == IRIS_SHA,
        "Iris dataset bytes differ from the reference.",
    )?;
    let mut seen = [false; 150];
    for split in [&d.train, &d.validation, &d.test] {
        let mut counts = [0; 3];
        for &i in split {
            check(
                i < 150 && !seen[i],
                "Duplicate or out-of-range split index.",
            )?;
            seen[i] = true;
            counts[d.y[i]] += 1;
        }
        check(counts == [split.len() / 3; 3], "Split lost stratification.")?;
    }
    for j in 0..4 {
        let mean = d.train.iter().map(|&i| d.x[i][j]).sum::<f64>() / 90.;
        let variance = d
            .train
            .iter()
            .map(|&i| (d.x[i][j] - mean).powi(2))
            .sum::<f64>()
            / 90.;
        check(
            (mean - d.mean[j]).abs() < 1e-10 && (variance - d.variance[j]).abs() < 1e-10,
            "Scaler moments differ from training-only moments.",
        )?;
    }
    let predict = |i: usize| {
        let scores: [f64; 3] = std::array::from_fn(|k| {
            d.intercept[k]
                + (0..4)
                    .map(|j| d.coefficients[k][j] * (d.x[i][j] - d.mean[j]) / d.variance[j].sqrt())
                    .sum::<f64>()
        });
        (0..3)
            .max_by(|&a, &b| scores[a].total_cmp(&scores[b]))
            .unwrap_or_default()
    };
    let mut cm = [[0usize; 3]; 3];
    for (&i, &yhat) in d.test.iter().zip(&d.predictions) {
        check(
            yhat == predict(i),
            "Test prediction differs from fitted parameters.",
        )?;
        cm[d.y[i]][yhat] += 1;
    }
    let correct: usize = (0..3).map(|k| cm[k][k]).sum();
    let accuracy = correct as f64 / 30.;
    let f1 = (0..3)
        .map(|k| {
            let total: usize =
                cm[k].iter().sum::<usize>() + cm.iter().map(|row| row[k]).sum::<usize>();
            2. * cm[k][k] as f64 / total as f64
        })
        .sum::<f64>()
        / 3.;
    let validation = d
        .validation
        .iter()
        .filter(|&&i| predict(i) == d.y[i])
        .count() as f64
        / 30.;
    check(
        cm == reported
            && accuracy >= 0.85
            && (m.accuracy - accuracy).abs() < 1e-12
            && (m.macro_f1 - f1).abs() < 1e-12
            && (m.validation_accuracy - validation).abs() < 1e-12,
        "Independent confusion matrix, accuracy or macro F1 differs.",
    )?;
    Ok(
        json!({"seed":m.seed,"train":90,"validation":30,"test":30,"overlap":0,"accuracy":accuracy,"macro_f1":f1,"validation_accuracy":validation,"confusion_matrix":cm,"identical_runs":2}),
    )
}
