use super::*;
use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};
use tokio::{
    runtime::{Builder, Runtime},
    sync::oneshot,
};

const LIMIT: Duration = Duration::from_secs(2);

fn runtime() -> Runtime {
    Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap()
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<&'static str>>>);
impl Log {
    fn add(&self, value: &'static str) {
        self.0.lock().unwrap().push(value);
    }
    fn expect(&self, expected: &[&str]) {
        assert_eq!(*self.0.lock().unwrap(), expected);
    }
}

struct MockHost(Log);
impl MockHost {
    async fn stop(self) -> Result<bool> {
        self.0.add("restart check");
        self.0.add("stop");
        tokio::task::yield_now().await;
        self.0.add("workers drained");
        Ok(true)
    }
}
impl Drop for MockHost {
    fn drop(&mut self) {
        self.0.add("drop host");
    }
}

#[test]
fn os_quit_does_not_need_main_to_return() {
    let rt = runtime();
    let log = Log::default();
    let owner = Rc::new(Shutdown::new(MockHost(log.clone()).stop()));
    let app = owner.clone();
    log.add("remember");
    assert_eq!(app.request(rt.handle(), LIMIT), Some(Ack::Stopped));
    log.expect(&[
        "remember",
        "restart check",
        "stop",
        "workers drained",
        "drop host",
    ]);
    assert_eq!(app.request(rt.handle(), LIMIT), None);
    drop(app);
    drop(owner);
    log.expect(&[
        "remember",
        "restart check",
        "stop",
        "workers drained",
        "drop host",
    ]);
}

#[test]
fn ordinary_close_reuses_one_stop_and_passes_restart_only_to_main() {
    let rt = runtime();
    let log = Log::default();
    let owner = Shutdown::new(MockHost(log.clone()).stop());
    // A callback in an entered runtime must not try to block_on recursively.
    rt.block_on(async {
        assert_eq!(owner.request(rt.handle(), LIMIT), Some(Ack::Stopped));
        assert_eq!(owner.request(rt.handle(), LIMIT), None);
    });
    log.expect(&["restart check", "stop", "workers drained", "drop host"]);
    assert!(rt.block_on(owner.finish()).unwrap());
    assert!(rt.block_on(owner.finish()).is_err());
    drop(rt);
    log.add("main restarts");
    log.expect(&[
        "restart check",
        "stop",
        "workers drained",
        "drop host",
        "main restarts",
    ]);
}

#[test]
fn no_callback_keeps_original_fallback() {
    let rt = runtime();
    let log = Log::default();
    let owner = Rc::new(Shutdown::new(MockHost(log.clone()).stop()));
    drop(Rc::clone(&owner));
    log.expect(&[]);
    assert!(rt.block_on(owner.finish()).unwrap());
    assert_eq!(owner.request(rt.handle(), LIMIT), None);
    log.expect(&["restart check", "stop", "workers drained", "drop host"]);
}

#[test]
fn timeout_does_not_cancel_drain_or_become_success_on_late_completion() {
    let rt = runtime();
    let (go, gate) = oneshot::channel();
    let log = Log::default();
    let host = MockHost(log.clone());
    let owner = Shutdown::new(async move {
        gate.await.unwrap();
        host.stop().await
    });
    assert_eq!(
        owner.request(rt.handle(), Duration::from_millis(10)),
        Some(Ack::Timeout)
    );
    log.expect(&[]);
    go.send(()).unwrap();
    assert!(rt.block_on(owner.finish()).is_err());
    log.expect(&["restart check", "stop", "workers drained", "drop host"]);
    assert_eq!(owner.request(rt.handle(), LIMIT), None);
}

#[test]
fn stop_failure_propagates_without_retry_or_restart() {
    let rt = runtime();
    for call in [true, false] {
        let owner = Shutdown::new(async { anyhow::bail!("fake failure") });
        if call {
            assert_eq!(owner.request(rt.handle(), LIMIT), Some(Ack::Failed));
        }
        assert_eq!(
            rt.block_on(owner.finish()).unwrap_err().to_string(),
            "fake failure"
        );
        assert_eq!(owner.request(rt.handle(), LIMIT), None);
    }
}

#[test]
fn no_restart_on_normal_non_staged_exit() {
    let rt = runtime();
    let owner = Shutdown::new(async { Ok(false) });
    assert_eq!(owner.request(rt.handle(), LIMIT), Some(Ack::Stopped));
    assert!(!rt.block_on(owner.finish()).unwrap());
}
