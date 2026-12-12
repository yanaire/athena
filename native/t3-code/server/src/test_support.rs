//! Test harness synchronization for exclusively owned temporary profiles.
use crate::{Host, Workspace};
use anyhow::Result;
use std::{fs::TryLockError, sync::Weak, time::Duration};

pub(crate) async fn reopen_workspace(
    former: Weak<Host>,
    open: impl Fn() -> Result<Workspace>,
) -> Result<Workspace> {
    assert!(
        former.upgrade().is_none(),
        "fixture workspace was not dropped"
    );
    // Parallel fixtures may briefly fork and inherit the close-on-exec lock.
    // Retry just the temporary contention after dropping our known owner.
    // Production callers still rely on the one-shot exclusive lock.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        match open() {
            Ok(ui) => return Ok(ui),
            Err(error)
                if tokio::time::Instant::now() < deadline
                    && error.chain().any(|cause| {
                        matches!(
                            cause.downcast_ref::<TryLockError>(),
                            Some(TryLockError::WouldBlock)
                        )
                    }) =>
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(error) => return Err(error),
        }
    }
}
