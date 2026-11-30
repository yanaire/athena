//! Durable decisions attached to a frozen project experiment, with ordered human promotion.
use crate::{sql_error, DesktopStore, Result};
use athena_core::EngineError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS research_book (
 project TEXT NOT NULL, name TEXT NOT NULL, version INTEGER NOT NULL, level INTEGER NOT NULL CHECK(level BETWEEN 1 AND 3),
 evidence TEXT NOT NULL, note TEXT NOT NULL, recorded INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(project,name,version,level),
 FOREIGN KEY(project,name,version) REFERENCES native_publications(project,name,version)
) STRICT";
#[derive(Serialize)]
pub struct BookEntry {
    pub level: &'static str,
    pub evidence: Value,
    pub note: String,
    pub recorded: i64,
}
#[derive(Clone, Copy, PartialEq)]
pub enum BookLevel {
    Observation,
    Verified,
    Convention,
}
impl BookLevel {
    fn index(self) -> i64 {
        match self {
            Self::Observation => 1,
            Self::Verified => 2,
            Self::Convention => 3,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Observation => "observation",
            Self::Verified => "verified",
            Self::Convention => "convention",
        }
    }
}
impl DesktopStore {
    pub fn book_history(&self, project: &str, plan_version: u64) -> Result<Vec<BookEntry>> {
        self.publication(project, "experiment-plan.json", plan_version)?;
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let mut stmt = state
            .db
            .prepare(
                "SELECT level, evidence, note, recorded FROM research_book
             WHERE project=? AND name='experiment-plan.json' AND version=? ORDER BY level",
            )
            .map_err(sql_error)?;
        let rows = stmt
            .query_map(params![project, plan_version as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get(2)?,
                    r.get(3)?,
                ))
            })
            .map_err(sql_error)?;
        rows.map(|r| {
            let (index, evidence, note, recorded) = r.map_err(sql_error)?;
            Ok(BookEntry {
                level: match index {
                    1 => "observation",
                    2 => "verified",
                    3 => "convention",
                    _ => {
                        return Err(EngineError::new(
                            "invalid_book",
                            "Unknown research book level.",
                        ))
                    }
                },
                evidence: serde_json::from_str(&evidence).map_err(super::decode_error)?,
                note,
                recorded,
            })
        })
        .collect()
    }

    /// The research workflow resolves typed evidence from the journal prior to this transition.
    pub fn record_book_decision(
        &self,
        project: &str,
        version: u64,
        level: BookLevel,
        evidence: &Value,
        note: &str,
    ) -> Result<()> {
        if note.len() > 2000 || (level == BookLevel::Convention && note.trim().is_empty()) {
            return Err(EngineError::new(
                "invalid_note",
                "A convention requires a recorded human rationale of at most 2000 bytes.",
            ));
        }
        self.publication(project, "experiment-plan.json", version)?;
        let version = i64::try_from(version).map_err(|_| {
            EngineError::new(
                "invalid_edition",
                "Plan edition exceeds the database range.",
            )
        })?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let body = evidence.to_string();
        let prior: Option<(String, String)> = tx
            .query_row(
                "SELECT evidence, note FROM research_book
             WHERE project=?1 AND name='experiment-plan.json' AND version=?2 AND level=?3",
                params![project, version, level.index()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sql_error)?;
        if let Some((stored, reason)) = prior {
            if stored == body && reason == note {
                return Ok(());
            }
            return Err(EngineError::new(
                "decision_conflict",
                "This edition already has a different recorded decision.",
            ));
        }
        let previous: i64 = tx
            .query_row(
                "SELECT coalesce(max(level),0) FROM research_book
             WHERE project=? AND name='experiment-plan.json' AND version=?",
                params![project, version],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        if level.index() != previous + 1 {
            return Err(EngineError::new(
                "promotion_order",
                "Record the preceding knowledge level before promotion.",
            ));
        }
        tx.execute(
            "INSERT INTO research_book(project,name,version,level,evidence,note)
             VALUES(?1,'experiment-plan.json',?2,?3,?4,?5)",
            params![project, version, level.index(), body, note],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)
    }
}
