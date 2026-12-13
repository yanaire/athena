//! An idle Chromium tab need not send another screencast frame after a
//! resize. Repair only the controlling desktop's fill surface. Never push
//! a fallback screenshot to the shared screencast or another viewer.
use super::*;
use futures_util::future::BoxFuture;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    generation: u64,
    fill: (u64, u64),
}

impl Target {
    fn current(tab: &Tab, owner: &str) -> Option<Self> {
        let state = lock(&tab.data);
        (!state.inline
            && !tab.closed.is_cancelled()
            && state.owner.as_deref() == Some(owner)
            && state.dialog.is_null()
            && state.snapshot["viewport"]["_tag"] == "fill"
            && state.fill.0 > 0
            && state.fill.1 > 0)
            .then_some(Self {
                generation: state.generation,
                fill: state.fill,
            })
    }

    fn matches(self, aspect: f32) -> bool {
        // Match Surface::in_sync, including scaled and zoomed previews.
        (aspect - self.fill.0 as f32 / self.fill.1 as f32).abs() <= 0.012
    }
    fn aspect(data: &[u8]) -> Option<f32> {
        // The decoder reads its entire input. Bound it to a header prefix
        // on the normal frame path; unknown formats keep ordinary delivery.
        let head = &data[..data.len().min(8192)];
        let (w, h) =
            image::ImageReader::with_format(std::io::Cursor::new(head), image::ImageFormat::Jpeg)
                .into_dimensions()
                .ok()?;
        (w > 0 && h > 0).then_some(w as f32 / h as f32)
    }

    async fn recover(self, tab: Arc<Tab>, owner: String) -> Option<Bytes> {
        for delay in [175, 400, 800] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if Self::current(&tab, &owner) != Some(self) {
                break;
            }
            let Ok(Ok(encoded)) = tokio::time::timeout(
                Duration::from_millis(850),
                tab.page().ok()?.capture("jpeg", json!({"quality":86})),
            )
            .await
            else {
                continue;
            };
            let Ok(bytes) = STANDARD.decode(encoded) else {
                continue;
            };
            if bytes.len() <= 8 * 1024 * 1024
                && Self::aspect(&bytes).is_some_and(|a| self.matches(a))
                && Self::current(&tab, &owner) == Some(self)
            {
                return Some(Bytes::from(bytes));
            }
        }
        None
    }
}

#[derive(Default)]
pub(super) struct Repair {
    target: Option<Target>,
    work: Option<BoxFuture<'static, Option<Bytes>>>,
    last_aspect: Option<f32>,
}

impl Repair {
    pub(super) fn current(&self, tab: &Tab, owner: &str) -> bool {
        self.target.is_some() && self.target == Target::current(tab, owner)
    }

    pub(super) fn pending(&self) -> bool {
        self.work.is_some()
    }

    // A retry cycle is armed once per target, not once per bad frame.
    // Dropping the work cancels the outstanding capture. The viewer polls
    // it after control messages and the normal, acknowledged frame path.
    pub(super) fn changed(&mut self, tab: &Arc<Tab>, owner: &str) {
        let target = Target::current(tab, owner);
        if self.target != target {
            self.target = target;
            self.work = target
                .filter(|t| !self.last_aspect.is_some_and(|a| t.matches(a)))
                .map(|t| {
                    Box::pin(t.recover(tab.clone(), owner.to_owned()))
                        as BoxFuture<'static, Option<Bytes>>
                });
        }
    }

    pub(super) fn forward(&mut self, tab: &Arc<Tab>, owner: &str, frame: &[u8]) -> bool {
        self.changed(tab, owner);
        let aspect = Target::aspect(frame);
        if let (Some(target), Some(next)) = (self.target, aspect) {
            if target.matches(next) {
                self.work = None;
            } else if self.last_aspect.is_some_and(|last| target.matches(last)) {
                // Never replace a validated texture with the old aspect.
                return false;
            }
        }
        self.last_aspect = aspect;
        true
    }

    pub(super) async fn next(&mut self, tab: &Tab, owner: &str) -> Option<Bytes> {
        let data = self.work.as_mut()?.await;
        self.work = None;
        if self.current(tab, owner) {
            let bytes = data?;
            self.last_aspect = Target::aspect(&bytes);
            Some(bytes)
        } else {
            None
        }
    }
}
