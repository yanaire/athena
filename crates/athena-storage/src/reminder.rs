//! Local project reminder schedules and shared scheduler timing.

use crate::{sql_error, DesktopStore, Result};
use athena_core::EngineError;
use rusqlite::{params, Row, TransactionBehavior};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PER_TICK: i64 = 32;
const RECEIPT_PAGE: i64 = 128;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    pub project_id: String,
    pub message: String,
    pub interval_seconds: u32,
    pub next_due_at: i64,
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub seq: i64,
    pub project_id: String,
    pub schedule_id: String,
    pub message: String,
    pub due_at: i64,
    pub recorded_at: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderPage {
    pub reminders: Vec<Reminder>,
    pub next_cursor: i64,
}

pub fn now() -> Result<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .ok_or_else(invalid_time)
}

impl DesktopStore {
    pub fn create_reminder(
        &self,
        project: &str,
        id: &str,
        message: &str,
        interval: u32,
        now: i64,
    ) -> Result<Schedule> {
        self.require_project(project)?;
        let message = message.trim();
        if interval == 0 || message.is_empty() || message.len() > 4096 || message.contains('\0') {
            return Err(EngineError::new(
                "invalid_reminder",
                "Enter a message up to 4096 bytes and a positive interval in seconds.",
            ));
        }
        let next_due = now
            .checked_add(i64::from(interval))
            .filter(|_| now >= 0)
            .ok_or_else(invalid_time)?;
        self.journal()
            .state()?
            .db
            .query_row(
                "INSERT INTO native_reminder_schedules(id,project,message,interval_seconds,next_due_at)
                 VALUES (?1,?2,?3,?4,?5) RETURNING id,project,message,interval_seconds,next_due_at,enabled",
                params![id, project, message, interval, next_due],
                schedule,
            )
            .map_err(sql_error)
    }

    pub fn reminder_schedules(&self, project: &str) -> Result<Vec<Schedule>> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        let mut query = state
            .db
            .prepare(
                "SELECT id,project,message,interval_seconds,next_due_at,enabled
                 FROM native_reminder_schedules WHERE project=?1 ORDER BY next_due_at,id",
            )
            .map_err(sql_error)?;
        let rows = query.query_map([project], schedule).map_err(sql_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
    }

    pub fn disable_reminder(&self, project: &str, id: &str) -> Result<bool> {
        self.require_project(project)?;
        let changed = self.journal()
            .state()?
            .db
            .execute(
                "UPDATE native_reminder_schedules SET enabled=0 WHERE project=?1 AND id=?2 AND enabled=1",
                params![project, id],
            )
            .map_err(sql_error)?;
        Ok(changed != 0)
    }

    pub fn reminders(&self, project: &str, after: i64) -> Result<ReminderPage> {
        self.require_project(project)?;
        if after < 0 {
            return Err(EngineError::new(
                "invalid_cursor",
                "Expected a nonnegative cursor.",
            ));
        }
        let state = self.journal().state()?;
        let mut query = state
            .db
            .prepare(
                "SELECT o.seq,s.project,s.id,s.message,o.due_at,o.recorded_at
                 FROM native_reminder_schedules s JOIN native_reminder_occurrences o ON o.schedule=s.id
                 WHERE s.project=?1 AND o.seq>?2 ORDER BY o.seq LIMIT ?3",
            )
            .map_err(sql_error)?;
        let reminders = query
            .query_map(params![project, after, RECEIPT_PAGE], reminder)
            .map_err(sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sql_error)?;
        let next_cursor = reminders.last().map_or(after, |receipt| receipt.seq);
        Ok(ReminderPage {
            reminders,
            next_cursor,
        })
    }

    /// Commit local receipts and advance due dates together. Record one overdue
    /// occurrence per schedule and resume at the next future interval.
    pub fn record_due_reminders(&self, now: i64) -> Result<Vec<Reminder>> {
        if now < 0 {
            return Err(invalid_time());
        }
        let mut state = self.journal().state()?;
        let due: bool = state.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM native_reminder_schedules WHERE enabled=1 AND next_due_at<=?1)",
            [now],
            |row| row.get(0),
        ).map_err(sql_error)?;
        if !due {
            return Ok(Vec::new());
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let schedules = {
            let mut query = tx
                .prepare(
                    "SELECT id,project,message,interval_seconds,next_due_at,enabled FROM native_reminder_schedules
                     WHERE enabled=1 AND next_due_at<=?1 ORDER BY next_due_at,id LIMIT ?2",
                )
                .map_err(sql_error)?;
            let rows = query
                .query_map(params![now, MAX_PER_TICK], schedule)
                .map_err(sql_error)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(sql_error)?
        };
        let mut receipts = Vec::with_capacity(schedules.len());
        for job in schedules {
            let next = next_deadline(now, job.next_due_at, job.interval_seconds)?;
            let seq = tx
                .query_row(
                    "INSERT INTO native_reminder_occurrences(schedule,due_at,recorded_at)
                     VALUES (?1,?2,?3) RETURNING seq",
                    params![job.id, job.next_due_at, now],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            tx.execute(
                "UPDATE native_reminder_schedules SET next_due_at=?2 WHERE id=?1",
                params![job.id, next],
            )
            .map_err(sql_error)?;
            receipts.push(Reminder {
                seq,
                project_id: job.project_id,
                schedule_id: job.id,
                message: job.message,
                due_at: job.next_due_at,
                recorded_at: now,
            });
        }
        tx.commit().map_err(sql_error)?;
        Ok(receipts)
    }
}

pub(super) fn next_deadline(now: i64, due: i64, interval: u32) -> Result<i64> {
    if due < 0 || now < due || interval == 0 {
        return Err(invalid_time());
    }
    let interval = i64::from(interval);
    let until_next = interval - (now - due) % interval;
    now.checked_add(until_next).ok_or_else(invalid_time)
}

fn schedule(row: &Row<'_>) -> rusqlite::Result<Schedule> {
    Ok(Schedule {
        id: row.get(0)?,
        project_id: row.get(1)?,
        message: row.get(2)?,
        interval_seconds: row.get(3)?,
        next_due_at: row.get(4)?,
        enabled: row.get(5)?,
    })
}

fn reminder(row: &Row<'_>) -> rusqlite::Result<Reminder> {
    Ok(Reminder {
        seq: row.get(0)?,
        project_id: row.get(1)?,
        schedule_id: row.get(2)?,
        message: row.get(3)?,
        due_at: row.get(4)?,
        recorded_at: row.get(5)?,
    })
}

pub(super) fn invalid_time() -> EngineError {
    EngineError::new(
        "invalid_time",
        "The schedule time is outside the supported range.",
    )
}
