//! Recurring descriptive statistics on an exact numeric plan edition.
use crate::trial;
use athena_core::EngineError;
use athena_runtime::descriptive_stats;
use athena_storage::{
    measurement::{MeasurementSchedule, Occurrence, PLAN_NAME},
    publication::Receipt,
    DesktopStore,
};
use serde_json::json;
use uuid::Uuid;

type Result<T> = std::result::Result<T, EngineError>;

fn checked_plan(
    store: &DesktopStore,
    project: &str,
    version: u64,
    sha256: &str,
) -> Result<(Receipt, trial::Plan)> {
    let (receipt, plan) = trial::load_plan(store, project, version)?;
    if receipt.sha256 != sha256 || receipt.name != PLAN_NAME || receipt.size > 16 * 1024 {
        return Err(EngineError::new(
            "measurement_source_mismatch",
            "Choose the exact SHA-256 of a bounded numeric plan edition in this project.",
        ));
    }
    if !Uuid::parse_str(&plan.id).is_ok_and(|id| id.to_string() == plan.id)
        || !(1..=128).contains(&plan.input.values.len())
        || plan.input.values.iter().any(|value| !value.is_finite())
        || plan.input.units.trim().is_empty()
        || plan.input.units.len() > 72
    {
        return Err(EngineError::new(
            "invalid_measurement_plan",
            "Expected a registered plan with bounded, finite observations and units.",
        ));
    }
    Ok((receipt, plan))
}

pub fn create(
    store: &DesktopStore,
    project: &str,
    version: u64,
    sha256: &str,
    interval_seconds: u32,
    now: i64,
) -> Result<MeasurementSchedule> {
    let (receipt, _) = checked_plan(store, project, version, sha256)?;
    store.create_measurement_schedule(
        project,
        &Uuid::new_v4().to_string(),
        &receipt,
        interval_seconds,
        now,
    )
}

fn measure(store: &DesktopStore, job: &MeasurementSchedule, now: i64) -> Result<Vec<u8>> {
    let (receipt, plan) = checked_plan(store, &job.project_id, job.plan_version, &job.plan_sha256)?;
    let statistics = descriptive_stats(&plan.input.values)?;
    serde_json::to_vec(&json!({
        "schema_version": 1,
        "classification": "deterministic_analysis",
        "independent_verification": false,
        "method": "descriptive_stats",
        "schedule": job.id,
        "due_at": job.next_due_at,
        "recorded_at": now,
        "plan": receipt,
        "plan_id": plan.id,
        "units": plan.input.units,
        "synthetic": plan.input.synthetic,
        "statistics": statistics,
    }))
    .map_err(|_| EngineError::new("measurement_encoding", "Could not encode the measurement."))
}

/// The desktop ticks every admitted project. Explicit CLI ticks are project-scoped.
pub fn tick(store: &DesktopStore, project: Option<&str>, now: i64) -> Result<Vec<Occurrence>> {
    let mut occurrences = Vec::new();
    for job in store.due_measurements(project, now)? {
        let output = measure(store, &job, now);
        let result = match &output {
            Ok(bytes) => Ok(bytes.as_slice()),
            Err(error) if error.code == "storage_error" => return Err(error.clone()),
            Err(error) => Err(error.code),
        };
        if let Some(occurrence) = store.settle_measurement(&job, now, result)? {
            occurrences.push(occurrence);
        }
    }
    Ok(occurrences)
}
