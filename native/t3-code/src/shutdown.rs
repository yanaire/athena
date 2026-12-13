//! AppKit Quit can call eframe's on_exit without returning from run_native.
//! Keep the owner on the GUI thread; only its shutdown future runs on Tokio.
//! https://github.com/emilk/egui/blob/0.33.3/crates/eframe/src/native/run.rs#L224-L230
use anyhow::{Result, ensure};
use std::{cell::Cell, future::Future, pin::Pin, sync::mpsc, time::Duration};
use tokio::{runtime::Handle, task::JoinHandle};

type Stop = Pin<Box<dyn Future<Output = Result<bool>> + Send>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ack {
    Stopped,
    Failed,
    Timeout,
    Disconnected,
}

pub(crate) struct Shutdown {
    armed: Cell<Option<Stop>>,
    started: Cell<Option<(JoinHandle<Result<bool>>, Ack)>>,
}

impl Shutdown {
    pub(crate) fn new(stop: impl Future<Output = Result<bool>> + Send + 'static) -> Self {
        Self {
            armed: Cell::new(Some(Box::pin(stop))),
            started: Cell::new(None),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn on_exit(&self, runtime: &Handle) {
        use std::io::Write;

        // Each optional listener already allows up to two seconds to drain.
        // Only bound the GUI wait: don't drop/abort the stop task on timeout.
        let Some(ack) = self.request(runtime, Duration::from_secs(5)) else {
            return;
        };
        if ack != Ack::Stopped || std::env::var("T3_NATIVE_SHUTDOWN_REPORT").as_deref() == Ok("1") {
            let verdict = match ack {
                Ack::Stopped => "ok",
                Ack::Timeout => "timeout",
                Ack::Failed => "failed",
                Ack::Disconnected => "disconnected",
            };
            let _ = writeln!(std::io::stderr(), "T3_NATIVE_SHUTDOWN={verdict}");
        }
    }

    fn request(&self, runtime: &Handle, budget: Duration) -> Option<Ack> {
        let stop = self.armed.take()?;
        // Never enter a nested runtime or reenter the AppKit event loop.
        let (tx, rx) = mpsc::sync_channel(1);
        let task = runtime.spawn(async move {
            let result = stop.await;
            let _ = tx.send(result.is_ok());
            result
        });
        let ack = match rx.recv_timeout(budget) {
            Ok(true) => Ack::Stopped,
            Ok(false) => Ack::Failed,
            Err(mpsc::RecvTimeoutError::Timeout) => Ack::Timeout,
            Err(mpsc::RecvTimeoutError::Disconnected) => Ack::Disconnected,
        };
        self.started.set(Some((task, ack)));
        Some(ack)
    }

    // Only main receives the restart decision, after the normal GUI return.
    pub(crate) async fn finish(&self) -> Result<bool> {
        if let Some(stop) = self.armed.take() {
            return stop.await; // App creation failed or on_exit was never called.
        }
        let Some((task, ack)) = self.started.take() else {
            anyhow::bail!("Desktop host stop was already consumed");
        };
        let restart = task.await??;
        ensure!(
            ack == Ack::Stopped,
            "Desktop host stop was not acknowledged in time"
        );
        Ok(restart)
    }
}

#[cfg(test)]
mod tests;
