//! Each native provider call gets one assignment, no tools and fresh run state.
//! Callers may register a shared `budget::WorkflowLimits::bind` provider when
//! the deployment also needs a reported-token cap.
use super::{invalid, rc, Evaluation, EvaluationMetric, RcBounds, RcParameters, Result};
use athena_core::{
    EngineError, Message, ModelDelta, ModelRequest, Provider, ProviderRunState, Role,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ResearchRole {
    Chief,
    Worker,
    Moonshot,
    Verifier,
}

impl ResearchRole {
    pub(super) const ALL: [Self; 4] = [Self::Chief, Self::Worker, Self::Moonshot, Self::Verifier];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub provider: String,
    pub model: String,
}

impl Endpoint {
    pub fn local_rc() -> Self {
        Self {
            provider: "athena-local".into(),
            model: "rc-v1".into(),
        }
    }
    pub(super) fn valid(&self) -> bool {
        !self.provider.trim().is_empty() && !self.model.trim().is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoleBinding {
    pub primary: Endpoint,
    pub fallback: Option<Endpoint>,
}

#[derive(Debug, Serialize)]
pub(super) enum Assignment<'a> {
    Chief {
        objective: &'a str,
        iteration: u32,
        metric: EvaluationMetric,
        bounds: RcBounds,
        incumbent: Option<(RcParameters, Evaluation)>,
    },
    Propose {
        role: ResearchRole,
        objective: &'a str,
        hypothesis: &'a str,
        iteration: u32,
        bounds: RcBounds,
        metric: EvaluationMetric,
        incumbent: Option<(RcParameters, Evaluation)>,
    },
    Verify {
        parameters: RcParameters,
        metric: EvaluationMetric,
        measurement: Evaluation,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Reply {
    Hypothesis(String),
    Proposals {
        candidates: Vec<RcParameters>,
        self_assessment: String,
    },
    Verdict {
        accepted: bool,
        note: String,
    },
}

impl Assignment<'_> {
    pub(super) fn role(&self) -> ResearchRole {
        match self {
            Self::Chief { .. } => ResearchRole::Chief,
            Self::Propose { role, .. } => *role,
            Self::Verify { .. } => ResearchRole::Verifier,
        }
    }

    fn format(&self) -> &'static str {
        match self {
            Self::Chief { .. } => r#"Return {"Hypothesis":"your testable hypothesis"}."#,
            Self::Propose { .. } => {
                r#"Return {"Proposals":{"candidates":[{"resistance_ohm":1000,"capacitance_f":0.0000001}],"self_assessment":"your prediction"}}. Use the supplied bounds. Worker supplies two candidates and Moonshot one."#
            }
            Self::Verify { .. } => {
                r#"Check the supplied measurement. Return {"Verdict":{"accepted":true,"note":"reason"}}."#
            }
        }
    }

    fn check(&self, reply: Reply) -> Result<Reply> {
        let valid = match (self, &reply) {
            (Self::Chief { .. }, Reply::Hypothesis(s)) => !s.trim().is_empty(),
            (
                Self::Propose { bounds, role, .. },
                Reply::Proposals {
                    candidates,
                    self_assessment,
                },
            ) => {
                let expected = if *role == ResearchRole::Worker { 2 } else { 1 };
                candidates.len() == expected
                    && candidates.iter().all(|p| bounds.contains(*p))
                    && !self_assessment.trim().is_empty()
            }
            (Self::Verify { .. }, Reply::Verdict { note, .. }) => !note.trim().is_empty(),
            _ => false,
        };
        if valid {
            Ok(reply)
        } else {
            Err(invalid(
                "The role returned an invalid or out-of-bounds reply.",
            ))
        }
    }

    fn native(&self) -> Result<Reply> {
        Ok(match *self {
            Self::Chief { incumbent, .. } => Reply::Hypothesis(
                if incumbent.is_some() {
                    "Correcting the measured RC product should reduce the cutoff error."
                } else {
                    "Sampling two resistances and a separate RC pair should establish a baseline."
                }
                .into(),
            ),
            Self::Propose {
                role,
                iteration,
                bounds,
                metric,
                incumbent,
                ..
            } => Reply::Proposals {
                candidates: if role == ResearchRole::Moonshot {
                    vec![rc::moonshot(bounds, iteration)]
                } else {
                    rc::refine(bounds, metric, incumbent)
                },
                self_assessment:
                    "These settings may reduce the error; a cutoff measurement is required.".into(),
            },
            Self::Verify {
                parameters,
                metric,
                measurement,
            } => Reply::Verdict {
                accepted: metric.evaluate(parameters)? == measurement,
                note: "Recomputed the frozen cutoff metric from the candidate parameters.".into(),
            },
        })
    }
}

#[derive(Default)]
pub struct ProviderRouter<'a> {
    providers: BTreeMap<String, &'a dyn Provider>,
}

impl<'a> ProviderRouter<'a> {
    pub fn register(&mut self, provider: &'a dyn Provider) -> Result<()> {
        self.register_as(provider.id(), provider)
    }

    /// Pin a trusted desktop destination independently of the adapter family.
    pub fn register_as(&mut self, id: &str, provider: &'a dyn Provider) -> Result<()> {
        if id.trim().is_empty() || id == "athena-local" || self.providers.contains_key(id) {
            return Err(invalid("Expected a distinct external provider ID."));
        }
        self.providers.insert(id.to_owned(), provider);
        Ok(())
    }

    pub(super) async fn execute(
        &self,
        endpoint: &Endpoint,
        assignment: &Assignment<'_>,
    ) -> Result<Reply> {
        if *endpoint == Endpoint::local_rc() {
            return assignment.check(assignment.native()?);
        }
        let provider = self.providers.get(&endpoint.provider).ok_or_else(|| {
            EngineError::new(
                "provider_unavailable",
                "The configured provider is unavailable.",
            )
        })?;
        let request = ModelRequest {
            model: endpoint.model.clone(),
            messages: vec![
                Message::text(Role::System, assignment.format()),
                Message::text(
                    Role::User,
                    serde_json::to_string(assignment)
                        .map_err(|_| invalid("Invalid role assignment."))?,
                ),
            ],
            tools: vec![],
        };
        let mut output = String::new();
        let mut state = ProviderRunState::default();
        let turn = provider
            .stream_in_run(&request, &mut state, &mut |ModelDelta::Text(chunk)| {
                if chunk.len() > 64 * 1024 - output.len() {
                    return Err(invalid("Role output exceeded 64 KiB."));
                }
                output.push_str(&chunk);
                Ok(())
            })
            .await?;
        if !turn.tool_calls.is_empty() {
            return Err(EngineError::new(
                "tool_denied",
                "Role attempted an unassigned tool.",
            ));
        }
        assignment
            .check(serde_json::from_str(&output).map_err(|_| invalid("Malformed role reply."))?)
    }
}

pub(super) fn retryable(error: &EngineError) -> bool {
    matches!(
        error.code,
        "provider_unavailable" | "provider_connection" | "provider_timeout" | "provider_rate_limit"
    )
}
