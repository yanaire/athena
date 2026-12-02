//! An opt-in RC worker. Bind the worker role to `endpoint()`, construct a fresh
//! worker from the engine at each round boundary, and register it on the router.
//! All candidate admission, measurement, verification and billing stay in the engine.
use super::{
    invalid, routing::Reply, Endpoint, EvaluationMetric, JournalEvent, Range, RcBounds,
    RcParameters, ResearchEngine, ResearchRole, Result,
};
use athena_core::{ModelDelta, ModelRequest, Provider, TurnEnd, Usage};
use serde::Deserialize;

const PROVIDER: &str = "athena-adaptive-rc";
const MODEL: &str = "log-secant-v1";
const GOLDEN: f64 = 0.618_033_988_749_894_9;

pub fn endpoint() -> Endpoint {
    Endpoint {
        provider: PROVIDER.into(),
        model: MODEL.into(),
    }
}

fn log_product(p: RcParameters) -> f64 {
    p.resistance_ohm.ln() + p.capacitance_f.ln()
}

// Follow the diagonal of the log box. It spans the entire feasible product
// interval, including boxes in which exactly one component is fixed.
fn components(bounds: RcBounds, fraction: f64) -> RcParameters {
    let interpolate = |r: Range| {
        if fraction <= 0.0 {
            r.min
        } else if fraction >= 1.0 {
            r.max
        } else {
            (r.min.ln() + fraction * (r.max.ln() - r.min.ln()))
                .exp()
                .clamp(r.min, r.max)
        }
    };
    RcParameters {
        resistance_ohm: interpolate(bounds.resistance_ohm),
        capacitance_f: interpolate(bounds.capacitance_f),
    }
}

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    residual: f64,
}

struct Surrogate {
    lo: f64,
    hi: f64,
    positive: Option<Point>,
    negative: Option<Point>,
    best: Option<Point>,
    second: Option<Point>,
}

impl Surrogate {
    fn observe(&mut self, p: Point) {
        if p.residual >= 0.0 && self.positive.is_none_or(|q| p.x > q.x) {
            self.positive = Some(p);
        }
        if p.residual <= 0.0 && self.negative.is_none_or(|q| p.x < q.x) {
            self.negative = Some(p);
        }
        if self
            .best
            .is_none_or(|q| p.residual.abs() < q.residual.abs())
        {
            if self.best.is_some_and(|q| q.x != p.x) {
                self.second = self.best;
            }
            self.best = Some(p);
        } else if self.best.is_some_and(|q| q.x != p.x)
            && self
                .second
                .is_none_or(|q| p.residual.abs() < q.residual.abs())
        {
            self.second = Some(p);
        }
    }

    fn proposals(&self, target_hz: f64, bounds: RcBounds) -> [RcParameters; 2] {
        let mut left = self.positive.map_or(self.lo, |p| p.x);
        let mut right = self.negative.map_or(self.hi, |p| p.x);
        if left > right {
            (left, right) = (self.lo, self.hi);
        }
        let golden = left + GOLDEN * (right - left);
        // Ideal log(f) = -log(2π) - log(RC). After a measurement, fit the
        // intercept, then the slope from two independent accepted observations.
        let estimate = match self.best {
            None => -std::f64::consts::TAU.ln() - target_hz.ln(),
            Some(p) if p.residual == 0.0 => p.x,
            Some(p) => {
                let pair = match (self.positive, self.negative) {
                    (Some(a), Some(b)) if a.x < b.x => Some((a, b)),
                    _ => self.second.map(|q| (p, q)),
                };
                if let Some((a, b)) = pair {
                    let slope = (b.residual - a.residual) / (b.x - a.x);
                    let root = a.x - a.residual / slope;
                    if slope < 0.0 && root > left && root < right {
                        root
                    } else {
                        golden
                    }
                } else {
                    p.x + p.residual
                }
            }
        };
        let project = |x: f64| {
            let fraction = if self.hi == self.lo {
                0.0
            } else {
                (x.clamp(left, right) - self.lo) / (self.hi - self.lo)
            };
            components(bounds, fraction)
        };
        // The second worker slot probes the longer unexplored side.
        let x = estimate.clamp(left, right);
        let far = if x - left > right - x { left } else { right };
        [project(x), project(x + GOLDEN * (far - x))]
    }
}

pub struct AdaptiveWorker {
    iteration: u32,
    bounds: RcBounds,
    metric: EvaluationMetric,
    candidates: [RcParameters; 2],
}

impl AdaptiveWorker {
    /// Snapshot only accepted measurements inside the active bounds. Rebuilding
    /// from the journal gives checkpoint restoration the same proposal history.
    pub fn for_round(engine: &ResearchEngine) -> Result<Self> {
        let bounds = engine.active_bounds();
        let metric = engine.spec().metric;
        let EvaluationMetric::RcCutoff { target_hz } = metric;
        let mut model = Surrogate {
            lo: log_product(components(bounds, 0.0)),
            hi: log_product(components(bounds, 1.0)),
            positive: None,
            negative: None,
            best: None,
            second: None,
        };
        let board = engine.blackboard();
        for entry in board.entries() {
            if let JournalEvent::VerifierVerdict {
                evaluation,
                accepted: true,
                ..
            } = entry.event
            {
                let (candidate, observation) = board.evaluated(evaluation)?;
                let p = board.parameters(candidate)?;
                if bounds.contains(p) {
                    model.observe(Point {
                        x: log_product(p),
                        residual: observation.cutoff_hz.ln() - target_hz.ln(),
                    });
                }
            }
        }
        Ok(Self {
            iteration: engine
                .iterations_completed()
                .checked_add(1)
                .ok_or_else(|| invalid("Iteration overflow."))?,
            bounds,
            metric,
            candidates: model.proposals(target_hz, bounds),
        })
    }
}

#[derive(Deserialize)]
enum Request {
    Propose {
        role: ResearchRole,
        iteration: u32,
        bounds: RcBounds,
        metric: EvaluationMetric,
    },
}

#[async_trait::async_trait]
impl Provider for AdaptiveWorker {
    fn id(&self) -> &str {
        PROVIDER
    }
    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<()> + Send),
    ) -> Result<TurnEnd> {
        let message = request
            .messages
            .get(1)
            .ok_or_else(|| invalid("Missing adaptive worker assignment."))?;
        let Request::Propose {
            role,
            iteration,
            bounds,
            metric,
        } = serde_json::from_str(&message.content)
            .map_err(|_| invalid("Expected a worker proposal assignment."))?;
        if request.model != MODEL
            || role != ResearchRole::Worker
            || iteration != self.iteration
            || bounds != self.bounds
            || metric != self.metric
        {
            return Err(invalid(
                "Adaptive worker snapshot does not match the assignment.",
            ));
        }
        let reply = Reply::Proposals {
            candidates: self.candidates.to_vec(),
            self_assessment: "Projected a cutoff root and a bracket probe in log-product space."
                .into(),
        };
        emit(ModelDelta::Text(
            serde_json::to_string(&reply)
                .map_err(|_| invalid("Cannot encode adaptive proposal."))?,
        ))?;
        Ok(TurnEnd {
            tool_calls: vec![],
            usage: Usage::default(),
        })
    }
}
