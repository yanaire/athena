use std::{sync::Arc, time::Duration};

use crate::Environment;

const SPLASH_WAIT: Duration = Duration::from_millis(1_500);

/// Drop the guard on layout or unmount. It belongs only to this launch.
#[must_use = "retain this guard until the queued Home rows finish layout"]
pub struct RowHold {
    _lease: Arc<()>,
}

pub(crate) struct Launch {
    rows: Option<Arc<()>>,
    pub(crate) hidden: bool,
}

impl Default for Launch {
    fn default() -> Self {
        Self {
            rows: Some(Arc::new(())),
            hidden: false,
        }
    }
}

impl Launch {
    pub(crate) fn hold(&self) -> Option<RowHold> {
        self.rows.as_ref().map(|lease| RowHold {
            _lease: lease.clone(),
        })
    }

    pub(crate) fn settle(&mut self) {
        self.rows = None;
    }

    pub(crate) fn try_hide(
        &mut self,
        elapsed: Duration,
        preferences_ready: bool,
        catalog: Option<&[Environment]>,
    ) -> bool {
        // None means discovery hasn't finished. An empty, loaded catalog is different.
        let cache_ready =
            catalog.is_some_and(|rows| rows.iter().all(|env| !env.enabled || env.cache_read));
        let pending = self
            .rows
            .as_ref()
            .is_some_and(|rows| Arc::strong_count(rows) > 1);
        if self.hidden || !preferences_ready || (elapsed < SPLASH_WAIT && (!cache_ready || pending))
        {
            return false;
        }
        self.settle();
        self.hidden = true;
        true
    }
}
