//! Durable schedules and receipts for recurring numeric plan measurements.
use crate::{
    publication::{self, Receipt},
    reminder::{invalid_time, next_deadline},
    sql_error, DesktopStore, Result,
};
use athena_core::EngineError;
use rusqlite::{params, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};

const MAX_PER_TICK: i64 = 32;
const RECEIPT_PAGE: i64 = 128;
pub const PLAN_NAME: &str = "experiment-plan.json";
const MAX_RESULT_BYTES: usize = 4096;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasurementSchedule {
    pub id: String,
    pub project_id: String,
    pub plan_version: u64,
    pub plan_sha256: String,
    pub interval_seconds: u32,
    pub next_due_at: i64,
    pub enabled: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    Published { publication: Receipt },
    Failed { code: String },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub seq: i64,
    pub project_id: String,
    pub schedule_id: String,
    pub due_at: i64,
    pub recorded_at: i64,
    pub plan_version: u64,
    pub plan_sha256: String,
    pub outcome: Outcome,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrencePage {
    pub occurrences: Vec<Occurrence>,
    pub next_cursor: i64,
}

fn invalid() -> EngineError {
    EngineError::new("invalid_measurement", "Expected a named numeric schedule with an exact project plan edition and positive interval.")
}

impl DesktopStore {
    pub fn create_measurement_schedule(
        &self,
        project: &str,
        id: &str,
        plan: &Receipt,
        interval: u32,
        now: i64,
    ) -> Result<MeasurementSchedule> {
        self.require_project(project)?;
        if id.is_empty()
            || id.len() > 64
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || plan.project != project
            || plan.name != PLAN_NAME
            || plan.media_type != "application/json"
            || interval == 0
        {
            return Err(invalid());
        }
        let version = i64::try_from(plan.version).map_err(|_| invalid())?;
        let next_due = next_deadline(now, now, interval)?;
        let state = self.journal().state()?;
        state
            .db
            .execute_batch(publication::SCHEMA)
            .map_err(sql_error)?;
        state.db.query_row(
            "INSERT INTO native_measurement_schedules(id,project,plan_version,plan_sha256,interval_seconds,next_due_at)
             SELECT ?1,project,version,digest,?2,?3 FROM native_publications
             WHERE project=?4 AND name=?5 AND version=?6 AND digest=?7 AND media_type='application/json'
             RETURNING id,project,plan_version,plan_sha256,interval_seconds,next_due_at,enabled",
            params![id, interval, next_due, project, PLAN_NAME, version, plan.sha256],
            schedule,
        ).map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => invalid(),
            error => sql_error(error),
        })
    }

    pub fn measurement_schedules(&self, project: &str) -> Result<Vec<MeasurementSchedule>> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        let mut query = state
            .db
            .prepare(
                "SELECT id,project,plan_version,plan_sha256,interval_seconds,next_due_at,enabled
             FROM native_measurement_schedules WHERE project=?1 ORDER BY next_due_at,id",
            )
            .map_err(sql_error)?;
        let rows = query.query_map([project], schedule).map_err(sql_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
    }

    pub fn disable_measurement_schedule(&self, project: &str, id: &str) -> Result<bool> {
        self.require_project(project)?;
        self.journal().state()?.db.execute(
            "UPDATE native_measurement_schedules SET enabled=0 WHERE project=?1 AND id=?2 AND enabled=1",
            params![project,id],
        ).map(|rows| rows != 0).map_err(sql_error)
    }

    pub fn due_measurements(
        &self,
        project: Option<&str>,
        now: i64,
    ) -> Result<Vec<MeasurementSchedule>> {
        if now < 0 {
            return Err(invalid_time());
        }
        if let Some(project) = project {
            self.require_project(project)?;
        }
        let state = self.journal().state()?;
        let mut query = state
            .db
            .prepare(
                "SELECT id,project,plan_version,plan_sha256,interval_seconds,next_due_at,enabled
             FROM native_measurement_schedules
             WHERE enabled=1 AND next_due_at<=?1 AND (?2 IS NULL OR project=?2)
             ORDER BY next_due_at,id LIMIT ?3",
            )
            .map_err(sql_error)?;
        let rows = query
            .query_map(params![now, project, MAX_PER_TICK], schedule)
            .map_err(sql_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
    }

    /// A competing tick or disable invalidates a due snapshot before any output is written.
    pub fn settle_measurement(
        &self,
        job: &MeasurementSchedule,
        now: i64,
        output: std::result::Result<&[u8], &str>,
    ) -> Result<Option<Occurrence>> {
        match output {
            Ok(bytes) if bytes.len() <= MAX_RESULT_BYTES => {}
            Err(code) if !code.is_empty() && code.len() <= 64 => {}
            _ => return Err(invalid()),
        }
        let version = i64::try_from(job.plan_version).map_err(|_| invalid())?;
        let next_due = next_deadline(now, job.next_due_at, job.interval_seconds)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let changed = tx
            .execute(
                "UPDATE native_measurement_schedules SET next_due_at=?1
             WHERE project=?2 AND id=?3 AND enabled=1 AND next_due_at=?4 AND plan_version=?5
             AND plan_sha256=?6 AND interval_seconds=?7",
                params![
                    next_due,
                    job.project_id,
                    job.id,
                    job.next_due_at,
                    version,
                    job.plan_sha256,
                    job.interval_seconds
                ],
            )
            .map_err(sql_error)?;
        if changed == 0 {
            return Ok(None);
        }
        let outcome = match output {
            Ok(bytes) => Outcome::Published {
                publication: publication::insert_publication(
                    &tx,
                    &job.project_id,
                    &format!("scheduled-statistics-{}-{}.json", job.id, job.next_due_at),
                    "application/json",
                    (None, None),
                    bytes,
                )?,
            },
            Err(code) => Outcome::Failed { code: code.into() },
        };
        let encoded = serde_json::to_string(&outcome).map_err(|_| invalid())?;
        let seq = tx
            .query_row(
                "INSERT INTO native_measurement_occurrences(schedule,due_at,recorded_at,outcome)
             VALUES (?1,?2,?3,?4) RETURNING seq",
                params![job.id, job.next_due_at, now, encoded],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(Some(Occurrence {
            seq,
            project_id: job.project_id.clone(),
            schedule_id: job.id.clone(),
            due_at: job.next_due_at,
            recorded_at: now,
            plan_version: job.plan_version,
            plan_sha256: job.plan_sha256.clone(),
            outcome,
        }))
    }

    pub fn measurement_occurrences(&self, project: &str, after: i64) -> Result<OccurrencePage> {
        self.require_project(project)?;
        if after < 0 {
            return Err(EngineError::new(
                "invalid_cursor",
                "Expected a nonnegative cursor.",
            ));
        }
        let state = self.journal().state()?;
        let mut query = state.db.prepare(
            "SELECT o.seq,s.project,s.id,o.due_at,o.recorded_at,s.plan_version,s.plan_sha256,o.outcome
             FROM native_measurement_schedules s JOIN native_measurement_occurrences o ON o.schedule=s.id
             WHERE s.project=?1 AND o.seq>?2 ORDER BY o.seq LIMIT ?3",
        ).map_err(sql_error)?;
        let occurrences = query
            .query_map(params![project, after, RECEIPT_PAGE], occurrence)
            .map_err(sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sql_error)?;
        Ok(OccurrencePage {
            next_cursor: occurrences.last().map_or(after, |result| result.seq),
            occurrences,
        })
    }
}

fn schedule(row: &Row<'_>) -> rusqlite::Result<MeasurementSchedule> {
    Ok(MeasurementSchedule {
        id: row.get(0)?,
        project_id: row.get(1)?,
        plan_version: plan_version(row, 2)?,
        plan_sha256: row.get(3)?,
        interval_seconds: row.get(4)?,
        next_due_at: row.get(5)?,
        enabled: row.get(6)?,
    })
}

fn occurrence(row: &Row<'_>) -> rusqlite::Result<Occurrence> {
    let json: String = row.get(7)?;
    let outcome = serde_json::from_str(&json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(Occurrence {
        seq: row.get(0)?,
        project_id: row.get(1)?,
        schedule_id: row.get(2)?,
        due_at: row.get(3)?,
        recorded_at: row.get(4)?,
        plan_version: plan_version(row, 5)?,
        plan_sha256: row.get(6)?,
        outcome,
    })
}

fn plan_version(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let version = row.get::<_, i64>(column)?;
    u64::try_from(version).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, version))
}
