//! Project policy, idempotent claims and atomic engineering publications.
use super::{decode_error, publication, sql_error, DesktopStore, Result};
use athena_core::{
    engineering::{
        ExecutionRequest, ExecutionResult, ExecutionStatus, PluginPin, Policy, Surface, SurfaceKind,
    },
    EngineError,
};
use publication::Publication;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::{
    fs::{File, OpenOptions},
    path::PathBuf,
};

const MAX_CONCURRENT: usize = 2;

pub enum Claim {
    Started,
    Recorded(Box<ExecutionResult>),
}

fn scope_error() -> EngineError {
    EngineError::new(
        "engineering_inactive_run",
        "The writer does not own this engineering run.",
    )
}

fn revision_error() -> EngineError {
    EngineError::new(
        "engineering_policy_changed",
        "The plugin policy changed. Inspect it and retry with its current revision.",
    )
}

fn conflict() -> EngineError {
    EngineError::new(
        "engineering_idempotency_conflict",
        "This project conversation already used the key for different execution inputs.",
    )
}

fn policy(db: &Connection, project: &str, plugin: &str) -> Result<Option<Policy>> {
    let record: Option<String> = db
        .query_row(
            "SELECT policy FROM native_engineering_policies WHERE project=?1 AND plugin=?2",
            params![project, plugin],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?;
    record
        .map(|value| serde_json::from_str(&value).map_err(decode_error))
        .transpose()
}

fn recovered(record: &str, run: &str) -> Result<ExecutionResult> {
    let mut receipt: ExecutionResult = serde_json::from_str(record).map_err(decode_error)?;
    if receipt.status == ExecutionStatus::Running && run != "running" {
        (receipt.status, receipt.error_code) = if run == "run.cancelled" {
            (ExecutionStatus::Cancelled, Some("cancelled".into()))
        } else {
            (
                ExecutionStatus::Interrupted,
                Some("engineering_interrupted".into()),
            )
        };
    }
    Ok(receipt)
}

fn saved(
    db: &Connection,
    project: &str,
    session: &str,
    key: &str,
    intent: &str,
) -> Result<Option<ExecutionResult>> {
    let record: Option<(String,String,String)> = db.query_row(
        "SELECT e.intent,e.result,r.state FROM native_engineering_executions e JOIN runs r ON r.run=e.run
         WHERE e.project=?1 AND e.session=?2 AND e.idempotency_key=?3",
        params![project,session,key], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
    ).optional().map_err(sql_error)?;
    record
        .map(|(hash, result, run)| {
            if hash != intent {
                return Err(conflict());
            }
            recovered(&result, &run)
        })
        .transpose()
}

impl DesktopStore {
    /// Workspace-owned environments are shared across projects. Activation is per project.
    pub fn engineering_environment_root(&self) -> PathBuf {
        self.journal().path.with_extension("engineering")
    }

    /// Cross-process resource lease in the same private workspace as the database.
    pub fn engineering_slot(&self) -> Result<File> {
        for slot in 0..MAX_CONCURRENT {
            let path = self
                .journal()
                .path
                .with_extension(format!("engineering-slot-{slot}"));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .map_err(|_| {
                    EngineError::new(
                        "engineering_lock",
                        "Could not open the workspace execution lease.",
                    )
                })?;
            if file.try_lock().is_ok() {
                return Ok(file);
            }
        }
        Err(EngineError::new(
            "engineering_busy",
            "The workspace has reached its concurrent engineering execution limit.",
        ))
    }

    pub fn engineering_policy(&self, project: &str, plugin: &str) -> Result<Option<Policy>> {
        self.require_project(project)?;
        policy(&self.journal().state()?.db, project, plugin)
    }

    pub fn configure_engineering(
        &self,
        project: &str,
        pin: &PluginPin,
        expected: u64,
        enabled: bool,
    ) -> Result<Policy> {
        self.require_project(project)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = policy(&tx, project, &pin.id)?;
        if current.as_ref().map_or(0, |p| p.revision) != expected {
            return Err(revision_error());
        }
        let revision = expected
            .checked_add(1)
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or_else(revision_error)?;
        let next = Policy {
            plugin: pin.clone(),
            revision,
            enabled,
        };
        let payload = serde_json::to_string(&next).map_err(decode_error)?;
        tx.execute(
            "INSERT INTO native_engineering_policies(project,plugin,revision,policy) VALUES (?1,?2,?3,?4)
             ON CONFLICT(project,plugin) DO UPDATE SET revision=excluded.revision, policy=excluded.policy",
            params![project,pin.id,revision as i64,payload],
        ).map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(next)
    }

    pub fn engineering_replay(
        &self,
        request: &ExecutionRequest,
        intent: &str,
    ) -> Result<Option<ExecutionResult>> {
        self.recover_session(&request.project_id, &request.session_id)?;
        saved(
            &self.journal().state()?.db,
            &request.project_id,
            &request.session_id,
            &request.invocation.idempotency_key,
            intent,
        )
    }

    pub fn engineering_executions(
        &self,
        project: &str,
        session: &str,
    ) -> Result<Vec<ExecutionResult>> {
        self.recover_session(project, session)?;
        let state = self.journal().state()?;
        let mut statement = state.db.prepare(
            "SELECT e.result,r.state FROM native_engineering_executions e JOIN runs r ON r.run=e.run
             WHERE e.project=?1 AND e.session=?2 ORDER BY e.rowid DESC LIMIT 32",
        ).map_err(sql_error)?;
        let rows = statement
            .query_map(params![project, session], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sql_error)?;
        rows.map(|row| {
            let (result, state) = row.map_err(sql_error)?;
            recovered(&result, &state)
        })
        .collect()
    }

    pub fn claim_engineering(
        &self,
        result: &ExecutionResult,
        intent: &str,
        expected_policy: &Policy,
    ) -> Result<Claim> {
        let request = &result.request;
        let mut state = self.journal().state()?;
        if result.status != ExecutionStatus::Running
            || !state
                .leases
                .get(&request.session_id)
                .is_some_and(|(run, _)| run == &request.run_id)
        {
            return Err(scope_error());
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let in_scope: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM desktop_sessions s JOIN runs r ON r.session=s.session
             LEFT JOIN run_actors a ON a.run=r.run
             WHERE s.project=?1 AND s.session=?2 AND r.run=?3 AND r.state='running'
             AND ((?4 IS NULL AND a.bot IS NULL) OR ?4=coalesce(a.bot,'chief')))",
                params![
                    request.project_id,
                    request.session_id,
                    request.run_id,
                    request.bot_id
                ],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        if !in_scope {
            return Err(scope_error());
        }
        if let Some(recorded) = saved(
            &tx,
            &request.project_id,
            &request.session_id,
            &request.invocation.idempotency_key,
            intent,
        )? {
            return Ok(Claim::Recorded(Box::new(recorded)));
        }
        let current = policy(&tx, &request.project_id, &request.invocation.plugin.id)?;
        if !current.as_ref().is_some_and(|p| {
            p == expected_policy && p.enabled && p.plugin == request.invocation.plugin
        }) {
            return Err(revision_error());
        }
        let bytes = serde_json::to_string(result).map_err(decode_error)?;
        tx.execute(
            "INSERT INTO native_engineering_executions(id,project,session,run,idempotency_key,intent,result)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![result.execution_id,request.project_id,request.session_id,request.run_id,
                request.invocation.idempotency_key,intent,bytes],
        ).map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(Claim::Started)
    }

    /// The claim and artifacts share one project, run and committed terminal update.
    pub fn finish_engineering(
        &self,
        result: &mut ExecutionResult,
        artifacts: &[(Publication<'_>, SurfaceKind)],
    ) -> Result<()> {
        let request = &result.request;
        let mut state = self.journal().state()?;
        if !state
            .leases
            .get(&request.session_id)
            .is_some_and(|(owner, _)| owner == &request.run_id)
            || !matches!(
                result.status,
                ExecutionStatus::Completed
                    | ExecutionStatus::Failed
                    | ExecutionStatus::Cancelled
                    | ExecutionStatus::TimedOut
            )
            || (result.status != ExecutionStatus::Completed && !artifacts.is_empty())
        {
            return Err(scope_error());
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(publication::SCHEMA).map_err(sql_error)?;
        let saved: Option<String> = tx.query_row(
            "SELECT result FROM native_engineering_executions WHERE id=?1 AND project=?2 AND session=?3 AND run=?4",
            params![result.execution_id,request.project_id,request.session_id,request.run_id],
            |row| row.get(0),
        ).optional().map_err(sql_error)?;
        let claimed = recovered(&saved.ok_or_else(scope_error)?, "running")?;
        if claimed.status != ExecutionStatus::Running
            || claimed.approval_sha256 != result.approval_sha256
        {
            return Err(scope_error());
        }
        let mut published = result.clone();
        if result.status == ExecutionStatus::Completed {
            let producer = (
                Some(request.session_id.as_str()),
                Some(request.run_id.as_str()),
            );
            for (edition, kind) in artifacts {
                publication::validate(edition)?;
                let receipt = publication::insert_publication(
                    &tx,
                    &request.project_id,
                    edition.name,
                    edition.media_type,
                    producer,
                    edition.bytes,
                )?;
                published.surfaces.push(Surface {
                    kind: *kind,
                    artifact: receipt.clone(),
                });
                published.files.push(receipt);
            }
            let name = format!("engineering-{}-result.json", result.execution_id);
            let report = serde_json::to_vec(&published).map_err(decode_error)?;
            let edition = Publication {
                name: &name,
                media_type: "application/json",
                bytes: &report,
            };
            publication::validate(&edition)?;
            let receipt = publication::insert_publication(
                &tx,
                &request.project_id,
                &name,
                edition.media_type,
                producer,
                &report,
            )?;
            published.surfaces.push(Surface {
                kind: SurfaceKind::Json,
                artifact: receipt.clone(),
            });
            published.files.push(receipt);
        }
        let payload = serde_json::to_string(&published).map_err(decode_error)?;
        tx.execute(
            "UPDATE native_engineering_executions SET result=?2 WHERE id=?1",
            params![result.execution_id, payload],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        *result = published;
        Ok(())
    }
}
