//! Charge active execution only. A pending receipt survives a crash and must
//! be resolved deliberately before another external operation can start.
use super::*;

const MAX_STEPS: usize = 24;

impl Checkpoint {
    pub(super) fn stopped(&mut self, abandon: bool, reading: bool, finished: bool) {
        if abandon || finished {
            self.pending = None;
        }
        if !reading && (abandon || self.status != "completed") {
            self.status = if abandon { "cancelled" } else { "paused" }.into();
            self.paused_at = Some(now());
        }
        if self.pending.is_some() {
            self.last_error = Some("interrupted".into());
        }
    }
    pub(super) fn remaining_steps(&self) -> usize {
        MAX_STEPS.saturating_sub(self.steps.len().saturating_sub(self.window_start))
    }

    pub(super) fn remaining_ms(&self) -> u64 {
        let limit = Limits::default().seconds * 1000;
        let elapsed = self.active_ms.unwrap_or_else(|| {
            self.paused_at
                .unwrap_or_else(now)
                .saturating_sub(self.started)
                .saturating_mul(1000)
        });
        limit.saturating_sub(elapsed)
    }

    pub(super) fn remaining(&self) -> u64 {
        self.remaining_ms().div_ceil(1000)
    }

    pub(super) fn expired(&self) -> bool {
        !self.status.is_empty()
            && (self.remaining_ms() == 0
                || self.steps.len().saturating_sub(self.window_start) >= MAX_STEPS)
    }

    pub(super) fn visible_status(&self) -> &str {
        if self.status == "running" && self.expired() {
            "expired"
        } else if self.status == "running" && self.revision.is_some() {
            "needs_revision"
        } else {
            &self.status
        }
    }

    pub(super) fn recovery(&self) -> Option<String> {
        let mut messages = Vec::new();
        if let Some(task) = &self.pending {
            messages.push(format!("이전 {task} 작업의 종료가 확인되지 않았습니다. 이미 실행됐을 수 있으니 기존 결과를 확인하세요. 자동으로 다시 실행하지 않습니다."));
        }
        if self.expired() {
            messages.push("연구 한도에 도달했습니다. 기존 근거와 검색·실험 횟수를 보존하고 실행 시간 15분과 24단계를 추가할까요?".into());
        } else if !messages.is_empty() {
            messages.push("연구를 재개할까요?".into());
        }
        (!messages.is_empty()).then(|| messages.join("\n"))
    }

    pub(super) fn snapshot(&self) -> Value {
        json!({"goal":self.goal,"status":self.visible_status(),"steps":self.steps,"pending":self.pending,
            "experiments":self.experiments,"searches":self.searches,"review":self.review,
            "outputs":self.current(),"measurements":self.measurements,"remainingSeconds":self.remaining(),
            "revision":self.revision,"lastError":self.last_error,"remainingSteps":self.remaining_steps()})
    }
}
