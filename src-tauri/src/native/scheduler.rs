use super::{host, NativeHost, Result, WINDOW};
use athena_core::EngineError;
use athena_research::{scheduled_measurement, trial};
use athena_storage::measurement::{MeasurementSchedule, Occurrence};
use athena_storage::publication::Receipt;
use athena_storage::reminder::{self, Reminder, ReminderPage, Schedule};
use athena_storage::DesktopStore;
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter as _, EventTarget};
use tokio::time::{self, MissedTickBehavior};
use uuid::Uuid;

const EVENT: &str = "athena-native-reminder";
const SCHEDULE_PAGE: usize = 32;
const RECEIPT_PAGE: usize = 128;

impl NativeHost {
    pub fn start_scheduler(self: &Arc<Self>, app: AppHandle) {
        let host = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut interval = time::interval(Duration::from_secs(1));
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                for delay in [0, 75, 150] {
                    if delay > 0 {
                        time::sleep(Duration::from_millis(delay)).await;
                    }
                    match reminder::now().and_then(|now| host.tick_reminders(now)) {
                        Ok(None) => return,
                        Ok(Some(receipts)) => {
                            for receipt in &receipts {
                                let _ = app.emit_to(
                                    EventTarget::webview_window(WINDOW),
                                    EVENT,
                                    receipt,
                                );
                            }
                            break;
                        }
                        Err(error) if delay == 150 => {
                            eprintln!("Native reminder scheduler: {error}")
                        }
                        Err(_) => {}
                    }
                }
                match reminder::now().and_then(|now| host.tick_measurements(now)) {
                    Ok(None) => return,
                    Ok(Some(_)) => {}
                    Err(error) => eprintln!("Native measurement scheduler: {error}"),
                }
            }
        });
    }

    pub(super) fn tick_reminders(&self, now: i64) -> Result<Option<Vec<Reminder>>> {
        if self.activity()?.stopping {
            return Ok(None);
        }
        self.store.record_due_reminders(now).map(Some)
    }

    pub(super) fn tick_measurements(&self, now: i64) -> Result<Option<Vec<Occurrence>>> {
        if self.activity()?.stopping {
            return Ok(None);
        }
        scheduled_measurement::tick(&self.store, None, now).map(Some)
    }
}

#[tauri::command]
pub async fn native_list_reminders(
    app: AppHandle,
    project_id: String,
    after: Option<i64>,
) -> Result<ReminderPage> {
    host(&app)?.store.reminders(&project_id, after.unwrap_or(0))
}

#[tauri::command]
pub async fn native_reminder_schedules(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<Schedule>> {
    host(&app)?.store.reminder_schedules(&project_id)
}

#[tauri::command]
pub async fn native_reminder_create(
    app: AppHandle,
    project_id: String,
    message: String,
    interval_seconds: u32,
) -> Result<Schedule> {
    host(&app)?.store.create_reminder(
        &project_id,
        &Uuid::new_v4().to_string(),
        &message,
        interval_seconds,
        reminder::now()?,
    )
}

#[tauri::command]
pub async fn native_reminder_stop(
    app: AppHandle,
    project_id: String,
    schedule_id: String,
) -> Result<bool> {
    host(&app)?
        .store
        .disable_reminder(&project_id, &schedule_id)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MeasurementSnapshot {
    plan: Receipt,
    goal: String,
    units: String,
    values: Vec<f64>,
    synthetic: bool,
    schedules: Vec<MeasurementSchedule>,
    receipts: Vec<Occurrence>,
    next_schedule_after: Option<String>,
    next_receipt_after: Option<i64>,
}

fn selected_plan(
    store: &DesktopStore,
    project: &str,
    version: u64,
    sha256: &str,
) -> Result<(Receipt, trial::PlanInput)> {
    if store.selection()?.selected_project_id.as_deref() != Some(project) {
        return Err(EngineError::new(
            "measurement_project_changed",
            "Select the measurement plan’s project before continuing.",
        ));
    }
    let (receipt, plan) = trial::load_plan(store, project, version)?;
    if receipt.sha256 != sha256
        || receipt.media_type != "application/json"
        || receipt.size > 16 * 1024
    {
        return Err(EngineError::new(
            "measurement_source_mismatch",
            "Choose the exact saved edition of a bounded numeric plan.",
        ));
    }
    let input = plan.input;
    if !Uuid::parse_str(&plan.id).is_ok_and(|id| id.to_string() == plan.id)
        || !(1..=128).contains(&input.values.len())
        || input.values.iter().any(|value| !value.is_finite())
        || input.goal.trim().is_empty()
        || input.goal.len() > 1000
        || input.units.trim().is_empty()
        || input.units.len() > 72
    {
        return Err(EngineError::new(
            "invalid_measurement_plan",
            "The selected plan must contain finite observations and units.",
        ));
    }
    Ok((receipt, input))
}

fn measurement_snapshot(
    store: &DesktopStore,
    project: &str,
    version: u64,
    sha256: &str,
    schedule_after: Option<&str>,
    receipt_after: i64,
) -> Result<MeasurementSnapshot> {
    let (plan, input) = selected_plan(store, project, version, sha256)?;
    let mut schedules = store.measurement_schedules(project)?;
    schedules.retain(|schedule| {
        schedule.plan_version == version
            && schedule.plan_sha256 == sha256
            && schedule_after.is_none_or(|after| schedule.id.as_str() > after)
    });
    schedules.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let more_schedules = schedules.len() > SCHEDULE_PAGE;
    schedules.truncate(SCHEDULE_PAGE);
    let next_schedule_after = schedules
        .last()
        .filter(|_| more_schedules)
        .map(|schedule| schedule.id.clone());
    let page = store.measurement_occurrences(project, receipt_after)?;
    let next_receipt_after = (page.occurrences.len() == RECEIPT_PAGE).then_some(page.next_cursor);
    let receipts = page
        .occurrences
        .into_iter()
        .filter(|receipt| receipt.plan_version == version && receipt.plan_sha256 == sha256)
        .collect();
    Ok(MeasurementSnapshot {
        plan,
        goal: input.goal,
        units: input.units,
        values: input.values,
        synthetic: input.synthetic,
        schedules,
        receipts,
        next_schedule_after,
        next_receipt_after,
    })
}

fn stop_measurement(
    store: &DesktopStore,
    project: &str,
    version: u64,
    sha256: &str,
    schedule_id: &str,
) -> Result<bool> {
    selected_plan(store, project, version, sha256)?;
    if store
        .measurement_schedules(project)?
        .iter()
        .any(|schedule| {
            schedule.id == schedule_id
                && schedule.plan_version == version
                && schedule.plan_sha256 == sha256
        })
    {
        return store.disable_measurement_schedule(project, schedule_id);
    }
    Err(EngineError::new(
        "measurement_schedule_not_found",
        "The selected schedule does not belong to this plan edition.",
    ))
}

#[tauri::command]
pub(crate) async fn native_measurement_snapshot(
    app: AppHandle,
    project_id: String,
    version: u64,
    sha256: String,
    schedule_after: Option<String>,
    receipt_after: Option<i64>,
) -> Result<MeasurementSnapshot> {
    measurement_snapshot(
        &host(&app)?.store,
        &project_id,
        version,
        &sha256,
        schedule_after.as_deref(),
        receipt_after.unwrap_or(0),
    )
}

#[tauri::command]
pub(crate) async fn native_measurement_create(
    app: AppHandle,
    project_id: String,
    version: u64,
    sha256: String,
    interval_seconds: u32,
) -> Result<MeasurementSchedule> {
    let host = host(&app)?;
    selected_plan(&host.store, &project_id, version, &sha256)?;
    scheduled_measurement::create(
        &host.store,
        &project_id,
        version,
        &sha256,
        interval_seconds,
        reminder::now()?,
    )
}

#[tauri::command]
pub(crate) async fn native_measurement_stop(
    app: AppHandle,
    project_id: String,
    version: u64,
    sha256: String,
    schedule_id: String,
) -> Result<bool> {
    stop_measurement(
        &host(&app)?.store,
        &project_id,
        version,
        &sha256,
        &schedule_id,
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use athena_storage::measurement::Outcome;
    use athena_storage::{BotDraft, BotRole};

    #[test]
    fn desktop_scheduler_commits_due_measurements_and_stops_on_shutdown() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("private/measurements.sqlite");
        let host = NativeHost::open(&db, None, "http://127.0.0.1:11434").unwrap();
        host.store.create_project("p", "Project").unwrap();
        for (id, role) in [("worker", BotRole::Worker), ("reviewer", BotRole::Reviewer)] {
            host.store
                .create_bot(
                    "p",
                    id,
                    BotDraft {
                        name: id,
                        role,
                        instructions: "",
                        enabled: true,
                    },
                )
                .unwrap();
        }
        let plan = trial::plan(
            &host.store,
            "p",
            trial::PlanInput {
                goal: "Summarize fixture samples".into(),
                units: "mV".into(),
                synthetic: true,
                values: vec![1.0, 3.0],
                expected_mean: 2.0,
                tolerance: 0.0,
                worker: "worker".into(),
                reviewer: "reviewer".into(),
                model: "unused-fixture".into(),
            },
        )
        .unwrap();
        assert_eq!(
            selected_plan(&host.store, "p", plan.version, &"0".repeat(64))
                .unwrap_err()
                .code,
            "measurement_source_mismatch"
        );
        host.store.create_project("other", "Other project").unwrap();
        assert_eq!(
            selected_plan(&host.store, "p", plan.version, &plan.sha256)
                .unwrap_err()
                .code,
            "measurement_project_changed"
        );
        host.store.select_project("p").unwrap();
        let schedule =
            scheduled_measurement::create(&host.store, "p", plan.version, &plan.sha256, 10, 0)
                .unwrap();
        let initial =
            measurement_snapshot(&host.store, "p", plan.version, &plan.sha256, None, 0).unwrap();
        assert_eq!(initial.plan, plan);
        assert_eq!(initial.values, vec![1.0, 3.0]);
        assert_eq!(initial.units, "mV");
        assert_eq!(initial.schedules.len(), 1);
        assert!(initial.receipts.is_empty());
        assert!(host.tick_measurements(9).unwrap().unwrap().is_empty());
        assert_eq!(host.tick_measurements(10).unwrap().unwrap()[0].due_at, 10);
        host.stop();
        assert!(host.tick_measurements(45).unwrap().is_none());
        drop(host);
        let reopened = NativeHost::open(&db, None, "http://127.0.0.1:11434").unwrap();
        let coalesced = reopened.tick_measurements(45).unwrap().unwrap();
        assert_eq!(coalesced.len(), 1);
        assert_eq!(coalesced[0].due_at, 20);
        assert_eq!(coalesced[0].recorded_at, 45);
        assert_eq!(coalesced[0].plan_sha256, plan.sha256);
        assert!(reopened.tick_measurements(45).unwrap().unwrap().is_empty());
        assert!(stop_measurement(
            &reopened.store,
            "p",
            plan.version,
            &plan.sha256,
            &schedule.id
        )
        .unwrap());
        assert!(!stop_measurement(
            &reopened.store,
            "p",
            plan.version,
            &plan.sha256,
            &schedule.id
        )
        .unwrap());
        assert!(reopened.tick_measurements(180).unwrap().unwrap().is_empty());
        let stored =
            measurement_snapshot(&reopened.store, "p", plan.version, &plan.sha256, None, 0)
                .unwrap();
        assert!(!stored.schedules[0].enabled);
        assert_eq!(stored.receipts.len(), 2);
        let Outcome::Published { publication } = &stored.receipts[1].outcome else {
            panic!("expected a persisted publication");
        };
        let (exact, bytes) = reopened
            .store
            .publication("p", &publication.name, publication.version)
            .unwrap();
        assert_eq!(&exact, publication);
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["statistics"]["mean"], 2.0);
        assert_eq!(body["independent_verification"], false);
    }
}
