use super::{host, NativeHost, Result, WINDOW};
use athena_research::scheduled_measurement;
use athena_storage::measurement::Occurrence;
use athena_storage::reminder::{self, Reminder, ReminderPage, Schedule};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter as _, EventTarget};
use tokio::time::{self, MissedTickBehavior};
use uuid::Uuid;

const EVENT: &str = "athena-native-reminder";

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use athena_research::trial;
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
        scheduled_measurement::create(&host.store, "p", plan.version, &plan.sha256, 10, 0).unwrap();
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
    }
}
