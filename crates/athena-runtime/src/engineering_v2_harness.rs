//! Project-scoped planning, approval, execution and durable Workspace editions.
#![forbid(unsafe_code)]

use crate::CancellationToken;
use athena_core::{
    v040::{ArtifactRef, ExecutionReceipt, PermissionGrant},
    EngineError,
};
use athena_storage::{
    publication::{Publication, Receipt, MAX_PUBLICATION_BYTES},
    DesktopStore,
};
use athena_tooling::{engineering_v2::*, plugins::sha256};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, EngineError>;

fn denied() -> EngineError {
    EngineError::new(
        "engineering_permission",
        "Approve the exact plan in its original project.",
    )
}
fn storage() -> EngineError {
    EngineError::new(
        "engineering_storage",
        "Could not read or commit the project execution record.",
    )
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "workflow", content = "parameters", deny_unknown_fields)]
pub enum EngineeringTask {
    RcRlcCircuit(CircuitInput),
    BiomedicalSignal(SignalInput),
    ParametricCadStl(CadInput),
    ReproducibleMl(MlInput),
}

impl EngineeringTask {
    pub fn workflow(self) -> Workflow {
        match self {
            Self::RcRlcCircuit(i) => Workflow::Circuit(i),
            Self::BiomedicalSignal(i) => Workflow::Biomedical(i),
            Self::ParametricCadStl(i) => Workflow::Cad(i),
            Self::ReproducibleMl(i) => Workflow::MachineLearning(i),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResearchObjective {
    pub project_id: String,
    pub objective: String,
    pub task: EngineeringTask,
}

fn valid_project(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

impl ResearchObjective {
    fn validate(&self) -> Result<()> {
        if !valid_project(&self.project_id)
            || self.objective.trim().is_empty()
            || self.objective.len() > 4096
            || self
                .objective
                .chars()
                .any(|c| c.is_control() && !c.is_whitespace())
        {
            return Err(EngineError::new(
                "engineering_input",
                "Expected a project and a bounded research objective.",
            ));
        }
        // The solver schema checks dimensions, converted SI bounds and sample budgets.
        self.task.workflow().scope_digest(&self.project_id)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilitySummary {
    pub name: String,
    #[serde(with = "Installation")]
    pub status: InstallationStatus,
    pub version: Option<String>,
    pub binary_path: Option<PathBuf>,
    pub isolation_status: String,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "InstallationStatus")]
enum Installation {
    Available,
    NotInstalled,
    ProbeFailed,
    Unsupported,
}

impl From<CapabilityRef> for CapabilitySummary {
    fn from(row: CapabilityRef) -> Self {
        Self {
            name: row.name,
            status: row.status,
            version: row.version,
            binary_path: row.binary_path,
            isolation_status: row.isolation_status.to_owned(),
        }
    }
}

pub async fn capabilities() -> Vec<CapabilitySummary> {
    discover_engineering_capabilities()
        .await
        .into_iter()
        .map(Into::into)
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineeringPlan {
    pub objective: ResearchObjective,
    pub capabilities: Vec<CapabilitySummary>,
    pub plan_sha256: String,
}

impl EngineeringPlan {
    fn digest(&self) -> Result<String> {
        self.objective.validate()?;
        Ok(sha256(
            &serde_json::to_vec(&(
                "athena.engineering-plan.v2",
                &self.objective,
                &self.capabilities,
            ))
            .map_err(|_| denied())?,
        ))
    }

    pub fn check(&self, project: &str, digest: &str) -> Result<()> {
        if self.objective.project_id != project
            || self.plan_sha256 != digest
            || self.digest()? != digest
        {
            return Err(denied());
        }
        Ok(())
    }
}

pub async fn plan_objective(objective: &ResearchObjective) -> Result<EngineeringPlan> {
    objective.validate()?;
    let mut plan = EngineeringPlan {
        objective: objective.clone(),
        capabilities: workflow_inventory(objective.task.workflow(), capabilities().await),
        plan_sha256: String::new(),
    };
    plan.plan_sha256 = plan.digest()?;
    Ok(plan)
}

fn workflow_inventory(
    workflow: Workflow,
    mut inventory: Vec<CapabilitySummary>,
) -> Vec<CapabilitySummary> {
    inventory.retain(|row| {
        workflow.required_tools().contains(&row.name.as_str())
            || (matches!(workflow, Workflow::Cad(_)) && row.name == "freecadcmd")
    });
    inventory.sort_by(|a, b| a.name.cmp(&b.name));
    inventory
}

/// Authenticated in-process grant. There is deliberately no deserializer or public constructor.
pub struct ApprovedPlan {
    permission: PermissionGrant,
    approver: String,
}
impl ApprovedPlan {
    pub fn permission(&self) -> &PermissionGrant {
        &self.permission
    }
}

/// Called only by a trusted operator approval boundary.
pub fn approve_plan(
    plan: &EngineeringPlan,
    project_id: &str,
    approver: &str,
) -> Result<ApprovedPlan> {
    plan.check(project_id, &plan.plan_sha256)?;
    if approver.trim().is_empty() || approver.len() > 256 {
        return Err(denied());
    }
    let issued = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| denied())?
        .as_micros();
    let permission = PermissionGrant {
        grant_id: Uuid::new_v4().to_string(),
        project_id: project_id.to_owned(),
        capability: plan.objective.task.workflow().permission_capability(),
        single_use: true,
        issued_at: issued.to_string(),
        expires_at: Some((issued + 120_000_000).to_string()),
        scope_digest: Some(plan.plan_sha256.clone()),
    };
    Ok(ApprovedPlan {
        permission,
        approver: approver.to_owned(),
    })
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "VerificationStatus")]
enum Status {
    Verified,
    Failed,
    Partial,
    Unavailable,
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "VerificationReport")]
struct Report {
    #[serde(with = "Status")]
    status: VerificationStatus,
    detail: String,
    metrics: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarnessExecutionOutcome {
    pub plan: EngineeringPlan,
    pub permission: PermissionGrant,
    pub approver: String,
    pub receipt: ExecutionReceipt,
    #[serde(with = "Report")]
    pub verification: VerificationReport,
    pub capabilities: Vec<CapabilitySummary>,
    pub artifacts: Vec<ArtifactRef>,
    pub editions: Vec<Receipt>,
}

fn directory(store: &DesktopStore, project: &str) -> Result<PathBuf> {
    store.require_project(project)?;
    if !valid_project(project) {
        return Err(storage());
    }
    // Both store-owned siblings replace the same private database extension.
    // v040_project_dir validates existing directories, including their ACLs.
    let root = store.engineering_environment_root().with_extension("v040");
    let project_dir = root.join(project);
    for path in [&root, &project_dir, &project_dir.join("engineering_v2")] {
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(path)
        };
        #[cfg(not(unix))]
        let created = fs::create_dir(path);
        match created {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(storage()),
        }
        let meta = fs::symlink_metadata(path).map_err(|_| storage())?;
        if !meta.is_dir() {
            return Err(storage());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(storage());
            }
        }
    }
    store
        .v040_project_dir(project, "engineering_v2")?
        .canonicalize()
        .map_err(|_| storage())
}

pub async fn execute_approved_plan(
    store: &DesktopStore,
    plan: &EngineeringPlan,
    grant: &ApprovedPlan,
    cancel: &CancellationToken,
) -> Result<HarnessExecutionOutcome> {
    let permission = grant.permission();
    plan.check(
        &permission.project_id,
        permission.scope_digest.as_deref().ok_or_else(denied)?,
    )?;
    let root = directory(store, &permission.project_id)?;
    let workflow = plan.objective.task.workflow();
    // Narrow the authenticated full-plan permission to the runner's existing typed scope.
    // Its identity, single-use marker, project, capability and expiry survive translation.
    let mut runner_grant = permission.clone();
    runner_grant.scope_digest = Some(workflow.scope_digest(&permission.project_id)?);
    let runner = EngineeringV2Runner::new(
        &permission.project_id,
        &root,
        std::slice::from_ref(&runner_grant),
    )?;
    let run = runner
        .run_with_inventory_check(workflow, Some(&runner_grant), cancel, |observed| {
            let current = observed.iter().cloned().map(Into::into).collect();
            workflow_inventory(workflow, current) == plan.capabilities
        })
        .await?;
    let mut outcome = HarnessExecutionOutcome {
        plan: plan.clone(),
        permission: permission.clone(),
        approver: grant.approver.clone(),
        receipt: run.receipt,
        verification: run.verification,
        capabilities: run.capabilities.into_iter().map(Into::into).collect(),
        artifacts: run.artifacts,
        editions: vec![],
    };
    let _guard = COMMIT.lock().map_err(|_| storage())?;
    let pending = root.join(format!("pending-{}.json", permission.grant_id));
    // Write ahead of SQLite so a restart can finish an interrupted handoff.
    write_record(&root, &pending, &outcome)?;
    finish_publication(store, &root, &pending, &mut outcome)?;
    Ok(outcome)
}

// DesktopStore holds the process-wide database file lease. Serialize only the short
// publication/recovery section inside that process. Solvers run concurrently.
static COMMIT: Mutex<()> = Mutex::new(());

fn write_record(root: &Path, dest: &Path, outcome: &HarnessExecutionOutcome) -> Result<()> {
    let tmp = root.join(format!(".{}.tmp", Uuid::new_v4()));
    let written = (|| {
        let mut f = fs::File::create_new(&tmp)?;
        serde_json::to_writer(&mut f, outcome)?;
        f.flush()?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dest)?;
        #[cfg(unix)]
        fs::File::open(root)?.sync_all()?;
        Ok::<_, std::io::Error>(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written.map_err(|_| storage())
}

fn bounded_read(root: &Path, path: &Path, limit: usize) -> Result<Vec<u8>> {
    if !path.starts_with(root)
        || path.canonicalize().map_err(|_| storage())? != path
        || !path.symlink_metadata().map_err(|_| storage())?.is_file()
    {
        return Err(storage());
    }
    let file = fs::File::open(path).map_err(|_| storage())?;
    let mut bytes = vec![];
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage())?;
    if bytes.len() > limit {
        return Err(storage());
    }
    Ok(bytes)
}

fn finish_publication(
    store: &DesktopStore,
    root: &Path,
    pending: &Path,
    run: &mut HarnessExecutionOutcome,
) -> Result<()> {
    let project = &run.receipt.project_id;
    let mut files = vec![];
    let mut committed = vec![];
    for artifact in &run.artifacts {
        let path = root.join(&artifact.artifact_id);
        let leaf = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(storage)?;
        let name = format!("{}-{leaf}", run.permission.grant_id);
        // Unique run names make recovery after SQLite commit idempotent.
        match store.publication(project, &name, 1) {
            Ok((edition, _)) if edition.sha256 == artifact.sha256 => committed.push(edition),
            Err(e) if e.code == "publication_not_found" => {
                let bytes = bounded_read(root, &path, MAX_PUBLICATION_BYTES)?;
                if bytes.len() as u64 != artifact.size_bytes || sha256(&bytes) != artifact.sha256 {
                    return Err(storage());
                }
                files.push((name, &artifact.media_type, bytes));
            }
            _ => return Err(storage()),
        }
    }
    if !files.is_empty() {
        if !committed.is_empty() {
            return Err(storage());
        }
        let bundle: Vec<_> = files
            .iter()
            .map(|(name, media_type, bytes)| Publication {
                name,
                media_type,
                bytes,
            })
            .collect();
        committed = store.publish_bundle(project, None, &bundle)?;
    }
    run.editions = committed;
    let dest = root.join(format!("run-{}.json", run.permission.grant_id));
    write_record(root, &dest, run)?;
    fs::remove_file(pending).map_err(|_| storage())
}

pub fn load_receipts(store: &DesktopStore, project: &str) -> Result<Vec<HarnessExecutionOutcome>> {
    let root = directory(store, project)?;
    let _guard = COMMIT.lock().map_err(|_| storage())?;
    let mut receipts = std::collections::BTreeMap::new();
    for entry in fs::read_dir(&root).map_err(|_| storage())? {
        let entry = entry.map_err(|_| storage())?;
        let name = entry.file_name();
        let Some((kind, id)) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".json"))
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        if !matches!(kind, "run" | "pending") || Uuid::parse_str(id).is_err() {
            continue;
        }
        let path = entry.path();
        let mut run: HarnessExecutionOutcome =
            serde_json::from_slice(&bounded_read(&root, &path, 256 << 10)?)
                .map_err(|_| storage())?;
        run.plan.check(
            project,
            run.permission.scope_digest.as_deref().ok_or_else(storage)?,
        )?;
        run.receipt.validate()?;
        if run.permission.grant_id != id
            || run.permission.project_id != project
            || run.receipt.project_id != project
            || run.artifacts.iter().any(|a| a.project_id != project)
            || run.editions.iter().any(|r| r.project != project)
            || run
                .receipt
                .output_digests
                .iter()
                .ne(run.artifacts.iter().map(|a| &a.sha256))
        {
            return Err(storage());
        }
        if kind == "pending" {
            finish_publication(store, &root, &path, &mut run)?;
        }
        if run.artifacts.len() != run.editions.len()
            || run
                .artifacts
                .iter()
                .zip(&run.editions)
                .any(|(a, e)| a.sha256 != e.sha256)
        {
            return Err(storage());
        }
        receipts.insert((run.receipt.started_at.clone(), id.to_owned()), run);
    }
    Ok(receipts.into_values().rev().collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use athena_core::engineering::ExecutionStatus;

    #[tokio::test]
    async fn changed_inventory_cannot_publish_under_an_approved_plan() {
        let dir = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&dir.path().join("private/workspace.sqlite"), None).unwrap();
        let project = "engineering";
        store.create_project(project, "Engineering").unwrap();
        let objective = ResearchObjective {
            project_id: project.into(),
            objective: "Measure held-out Iris accuracy.".into(),
            task: EngineeringTask::ReproducibleMl(MlInput { seed: 42 }),
        };
        let mut plan = plan_objective(&objective).await.unwrap();
        // Simulate an inventory change between native confirmation and solver launch.
        plan.capabilities[0].version = Some("stale-version".into());
        plan.plan_sha256 = plan.digest().unwrap();
        let approval = approve_plan(&plan, project, "operator").unwrap();
        let result = execute_approved_plan(&store, &plan, &approval, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.receipt.status, ExecutionStatus::Failed);
        assert!(result
            .verification
            .detail
            .contains("engineering_environment_changed"));
        assert!(result.artifacts.is_empty() && result.editions.is_empty());
        assert!(
            execute_approved_plan(&store, &plan, &approval, &CancellationToken::new())
                .await
                .is_err()
        );
    }
}
