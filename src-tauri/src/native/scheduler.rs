use super::{host, NativeHost, Result, WINDOW};
use athena_storage::reminder::{self, Reminder, ReminderPage};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter as _, EventTarget};
use tokio::time::{self, MissedTickBehavior};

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
            }
        });
    }

    pub(super) fn tick_reminders(&self, now: i64) -> Result<Option<Vec<Reminder>>> {
        if self.activity()?.stopping {
            return Ok(None);
        }
        self.store.record_due_reminders(now).map(Some)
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
