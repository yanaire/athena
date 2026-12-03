//! SI units throughout. Only the host evaluator produces authoritative scores.
use super::{invalid, Result};
use athena_runtime::CancellationToken;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

impl Range {
    fn valid(self) -> bool {
        self.min > 0.0 && self.min <= self.max && self.max.is_finite()
    }
    fn contains(self, value: f64) -> bool {
        value >= self.min && value <= self.max
    }
    fn sample(self, fraction: f64) -> f64 {
        (self.min + (self.max - self.min) * fraction).clamp(self.min, self.max)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RcParameters {
    pub resistance_ohm: f64,
    pub capacitance_f: f64,
}

/// Host-selected measurement tool. The journal digest identifies the exact
/// proposal (including its mission and history) for artifact provenance.
#[async_trait::async_trait]
pub trait RcCutoffTool: Sync {
    async fn measure_hz(
        &self,
        parameters: RcParameters,
        candidate_sha256: &str,
        cancel: &CancellationToken,
    ) -> Result<f64>;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RcBounds {
    pub resistance_ohm: Range,
    pub capacitance_f: Range,
}

impl RcBounds {
    pub(super) fn validate(self, metric: EvaluationMetric) -> Result<()> {
        if !self.resistance_ohm.valid() || !self.capacitance_f.valid() {
            return Err(invalid("RC bounds must be finite, positive and ordered."));
        }
        // Both extrema must be representable throughout the frozen search region.
        metric.evaluate(self.sample(0.0, 0.0))?;
        metric.evaluate(self.sample(1.0, 1.0))?;
        Ok(())
    }

    pub fn contains(self, p: RcParameters) -> bool {
        self.resistance_ohm.contains(p.resistance_ohm)
            && self.capacitance_f.contains(p.capacitance_f)
    }

    pub(super) fn encloses(self, other: Self) -> bool {
        self.resistance_ohm.contains(other.resistance_ohm.min)
            && self.resistance_ohm.contains(other.resistance_ohm.max)
            && self.capacitance_f.contains(other.capacitance_f.min)
            && self.capacitance_f.contains(other.capacitance_f.max)
    }

    fn sample(self, r: f64, c: f64) -> RcParameters {
        RcParameters {
            resistance_ohm: self.resistance_ohm.sample(r),
            capacitance_f: self.capacitance_f.sample(c),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum EvaluationMetric {
    RcCutoff { target_hz: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    pub cutoff_hz: f64,
    pub absolute_error_hz: f64,
}

impl EvaluationMetric {
    pub fn evaluate(self, candidate: RcParameters) -> Result<Evaluation> {
        let RcParameters {
            resistance_ohm,
            capacitance_f,
        } = candidate;
        if !(resistance_ohm > 0.0 && capacitance_f > 0.0) {
            return Err(invalid("RC parameters must be positive."));
        }
        let cutoff_hz = (std::f64::consts::TAU * (resistance_ohm * capacitance_f)).recip();
        self.score_cutoff(cutoff_hz)
    }

    pub(super) fn score_cutoff(self, cutoff_hz: f64) -> Result<Evaluation> {
        let Self::RcCutoff { target_hz } = self;
        if !(target_hz.is_finite() && target_hz > 0.0 && cutoff_hz.is_finite() && cutoff_hz > 0.0) {
            return Err(invalid(
                "RC parameters must yield a finite positive cutoff and target.",
            ));
        }
        Ok(Evaluation {
            cutoff_hz,
            absolute_error_hz: (cutoff_hz - target_hz).abs(),
        })
    }
}

/// Correct the last measured RC product in log space. Allocate any correction
/// that hits the resistance bound to capacitance. The second proposal takes a
/// damped step to explore a different part of the feasible region.
pub(super) fn refine(
    bounds: RcBounds,
    metric: EvaluationMetric,
    prior: Option<(RcParameters, Evaluation)>,
) -> Vec<RcParameters> {
    let Some((p, observation)) = prior else {
        return vec![bounds.sample(0.25, 0.5), bounds.sample(0.75, 0.5)];
    };
    let EvaluationMetric::RcCutoff { target_hz } = metric;
    let correction = observation.cutoff_hz.ln() - target_hz.ln();
    [1.0, 0.5]
        .into_iter()
        .map(|weight| {
            let delta = weight * correction;
            let resistance_ohm = (p.resistance_ohm.ln() + delta)
                .exp()
                .clamp(bounds.resistance_ohm.min, bounds.resistance_ohm.max);
            let capacitance_f = (p.capacitance_f.ln() + delta
                - (resistance_ohm.ln() - p.resistance_ohm.ln()))
            .exp()
            .clamp(bounds.capacitance_f.min, bounds.capacitance_f.max);
            RcParameters {
                resistance_ohm,
                capacitance_f,
            }
        })
        .collect()
}

/// A deterministic low-discrepancy sample independent of the incumbent.
pub(super) fn moonshot(bounds: RcBounds, iteration: u32) -> RcParameters {
    fn radical_inverse(mut n: u32, base: u32) -> f64 {
        let mut result = 0.0;
        let mut place = 1.0;
        while n > 0 {
            place /= f64::from(base);
            result += place * f64::from(n % base);
            n /= base;
        }
        result
    }
    bounds.sample(radical_inverse(iteration, 2), radical_inverse(iteration, 3))
}
