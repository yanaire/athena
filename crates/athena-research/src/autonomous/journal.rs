//! Entry IDs are zero-based journal offsets. Each digest covers the previous
//! digest, iteration and typed event. The first digest is rooted in the spec.
use super::{
    digest, invalid, Endpoint, Evaluation, RcBounds, RcParameters, ResearchRole, Result,
    SteeringDirective,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum JournalEvent {
    ExecutionStarted {
        role: ResearchRole,
        endpoint: Endpoint,
        assignment_sha256: String,
    },
    ExecutionFailed {
        execution: usize,
        error_code: String,
    },
    Hypothesis {
        execution: usize,
        text: String,
    },
    Candidate {
        execution: usize,
        hypothesis: usize,
        parameters: RcParameters,
    },
    UnverifiedSelfAssessment {
        execution: usize,
        candidates: Vec<usize>,
        text: String,
    },
    DeterministicEvaluation {
        candidate: usize,
        measurement: Evaluation,
    },
    VerifierVerdict {
        execution: usize,
        evaluation: usize,
        accepted: bool,
        note: String,
    },
    Steering(SteeringDirective),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JournalEntry {
    pub iteration: u32,
    pub event: JournalEvent,
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ResearchBlackboard {
    spec_sha256: String,
    entries: Vec<JournalEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Winner {
    pub candidate: usize,
    pub evaluation: usize,
    pub verdict: usize,
    pub parameters: RcParameters,
    pub measurement: Evaluation,
}

impl ResearchBlackboard {
    pub(super) fn new(spec_sha256: String) -> Self {
        Self {
            spec_sha256,
            entries: vec![],
        }
    }
    pub fn entries(&self) -> &[JournalEntry] {
        &self.entries
    }
    pub fn spec_sha256(&self) -> &str {
        &self.spec_sha256
    }
    pub fn head(&self) -> &str {
        self.entries
            .last()
            .map_or(&self.spec_sha256, |entry| &entry.sha256)
    }

    pub(super) fn append(&mut self, iteration: u32, event: JournalEvent) -> Result<usize> {
        let sha256 = digest(&(self.head(), iteration, &event))?;
        let id = self.entries.len();
        self.entries.push(JournalEntry {
            iteration,
            event,
            sha256,
        });
        Ok(id)
    }

    pub(super) fn verify(&self, spec_sha256: &str) -> Result<()> {
        if spec_sha256 != self.spec_sha256 {
            return Err(invalid("Checkpoint mission digest mismatch."));
        }
        let mut previous = spec_sha256;
        for entry in &self.entries {
            if entry.sha256 != digest(&(previous, entry.iteration, &entry.event))? {
                return Err(invalid("Checkpoint journal digest mismatch."));
            }
            previous = &entry.sha256;
        }
        Ok(())
    }

    pub(super) fn parameters(&self, id: usize) -> Result<RcParameters> {
        match self.entries.get(id).map(|entry| &entry.event) {
            Some(JournalEvent::Candidate { parameters, .. }) => Ok(*parameters),
            _ => Err(invalid("Missing journal candidate.")),
        }
    }

    pub(super) fn evaluated(&self, id: usize) -> Result<(usize, Evaluation)> {
        match self.entries.get(id).map(|entry| &entry.event) {
            Some(JournalEvent::DeterministicEvaluation {
                candidate,
                measurement,
            }) => Ok((*candidate, *measurement)),
            _ => Err(invalid("Missing independent evaluation.")),
        }
    }

    pub(super) fn winner(&self, bounds: RcBounds) -> Result<Option<Winner>> {
        let mut best: Option<Winner> = None;
        for (verdict, entry) in self.entries.iter().enumerate() {
            if let JournalEvent::VerifierVerdict {
                evaluation,
                accepted: true,
                ..
            } = entry.event
            {
                let (candidate, measurement) = self.evaluated(evaluation)?;
                let parameters = self.parameters(candidate)?;
                if bounds.contains(parameters)
                    && best.as_ref().is_none_or(|b| {
                        measurement.absolute_error_hz < b.measurement.absolute_error_hz
                    })
                {
                    best = Some(Winner {
                        candidate,
                        evaluation,
                        verdict,
                        parameters,
                        measurement,
                    });
                }
            }
        }
        Ok(best)
    }
}
