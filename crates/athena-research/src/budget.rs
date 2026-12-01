//! One operator-selected budget shared by every model turn in a workflow action.
use async_trait::async_trait;
use athena_core::{EngineError, ModelDelta, ModelRequest, Provider, ProviderRunState, TurnEnd};
use std::time::Duration;
use tokio::{sync::Mutex, time::Instant};

type Result<T> = std::result::Result<T, EngineError>;

#[derive(Clone, Copy)]
pub struct WorkflowLimits {
    pub timeout: Duration,
    max_tokens: u64,
}

impl WorkflowLimits {
    pub fn new(timeout_seconds: u64, max_tokens: u64) -> Result<Self> {
        if !(1..=600).contains(&timeout_seconds) || !(256..=32_768).contains(&max_tokens) {
            return Err(EngineError::new(
                "invalid_limits",
                "Select a workflow limit of 1–600 seconds and 256–32768 tokens.",
            ));
        }
        Ok(Self {
            timeout: Duration::from_secs(timeout_seconds),
            max_tokens,
        })
    }

    pub fn bind(self, provider: &dyn Provider) -> BoundedProvider<'_> {
        BoundedProvider {
            provider,
            deadline: Instant::now() + self.timeout,
            remaining_tokens: Mutex::new(self.max_tokens),
        }
    }
}

pub struct BoundedProvider<'a> {
    provider: &'a dyn Provider,
    deadline: Instant,
    remaining_tokens: Mutex<u64>,
}

fn exhausted() -> EngineError {
    EngineError::new(
        "token_limit",
        "The shared workflow token budget is exhausted.",
    )
}

#[async_trait]
impl Provider for BoundedProvider<'_> {
    fn id(&self) -> &str {
        self.provider.id()
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<()> + Send),
    ) -> Result<TurnEnd> {
        self.stream_in_run(request, &mut ProviderRunState::default(), emit)
            .await
    }

    async fn stream_in_run(
        &self,
        request: &ModelRequest,
        state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<()> + Send),
    ) -> Result<TurnEnd> {
        let timeout = || EngineError::new("timeout", "The shared workflow deadline has elapsed.");
        tokio::time::timeout_at(self.deadline, async {
            // Hold the remaining allowance for this entire turn. If it is dropped,
            // failed or lacks usage, no later turn may spend an unknown balance.
            let mut balance = self.remaining_tokens.lock().await;
            if Instant::now() >= self.deadline {
                return Err(timeout());
            }
            let available = std::mem::take(&mut *balance);
            if available == 0 {
                return Err(exhausted());
            }
            let result = self.provider.stream_in_run(request, state, emit).await?;
            let usage = result.usage;
            let (Some(input), Some(output)) = (usage.input_tokens, usage.output_tokens) else {
                return Err(EngineError::new(
                    "usage_unavailable",
                    "The model did not report workflow token usage.",
                ));
            };
            *balance = available
                .checked_sub(input)
                .and_then(|n| n.checked_sub(output))
                .ok_or_else(exhausted)?;
            Ok(result)
        })
        .await
        .map_err(|_| timeout())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use athena_core::Usage;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture {
        calls: AtomicUsize,
        usage: Usage,
        block: bool,
    }

    #[async_trait]
    impl Provider for Fixture {
        fn id(&self) -> &str {
            "ollama"
        }
        async fn stream(
            &self,
            _: &ModelRequest,
            _: &mut (dyn FnMut(ModelDelta) -> Result<()> + Send),
        ) -> Result<TurnEnd> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if self.block {
                std::future::pending::<()>().await;
            }
            Ok(TurnEnd {
                tool_calls: vec![],
                usage: self.usage,
            })
        }
    }

    fn request() -> ModelRequest {
        ModelRequest {
            model: "fixture".into(),
            messages: vec![],
            tools: vec![],
        }
    }

    #[tokio::test]
    async fn every_stage_consumes_the_same_allowance_and_missing_usage_stops_later_stages() {
        for (usage, expected_successes, code) in [
            (
                Usage {
                    input_tokens: Some(80),
                    output_tokens: Some(48),
                },
                2,
                "token_limit",
            ),
            (
                Usage {
                    input_tokens: Some(80),
                    output_tokens: Some(49),
                },
                1,
                "token_limit",
            ),
            (
                Usage {
                    input_tokens: None,
                    output_tokens: Some(48),
                },
                0,
                "usage_unavailable",
            ),
        ] {
            let fixture = Fixture {
                calls: AtomicUsize::new(0),
                usage,
                block: false,
            };
            let provider = WorkflowLimits::new(1, 256).unwrap().bind(&fixture);
            for _ in 0..expected_successes {
                provider.stream(&request(), &mut |_| Ok(())).await.unwrap();
            }
            assert_eq!(
                provider
                    .stream(&request(), &mut |_| Ok(()))
                    .await
                    .unwrap_err()
                    .code,
                code
            );
            let count = fixture.calls.load(Ordering::Relaxed);
            assert_eq!(
                provider
                    .stream(&request(), &mut |_| Ok(()))
                    .await
                    .unwrap_err()
                    .code,
                "token_limit"
            );
            assert_eq!(fixture.calls.load(Ordering::Relaxed), count);
        }
    }

    #[tokio::test]
    async fn deadline_drops_active_inference_and_prevents_other_stages() {
        let fixture = Fixture {
            calls: AtomicUsize::new(0),
            usage: Usage::default(),
            block: true,
        };
        let mut provider = WorkflowLimits::new(1, 256).unwrap().bind(&fixture);
        provider.deadline = Instant::now() + Duration::from_millis(30);
        for _ in 0..2 {
            assert_eq!(
                provider
                    .stream(&request(), &mut |_| Ok(()))
                    .await
                    .unwrap_err()
                    .code,
                "timeout"
            );
        }
        assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
    }
}
