//! Independent checks of pinned editions, held-out predictions and experiment replays.
use super::{
    cancelled,
    dataset::SubjectSplit,
    plan::{self, ExperimentKind, ExperimentRunRecord, RunOutcome},
    timeout as deadline_elapsed, Result,
};
use athena_core::EngineError;
use athena_runtime::CancellationToken;
use athena_storage::{publication::Receipt, DesktopStore};
use athena_tooling::engineering_rc::RcFilterSimulation;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use tokio::time::Instant;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigestCheck {
    pub expected_sha256: String,
    pub actual_sha256: String,
}

fn sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn verify_input_digest(bytes: &[u8], expected_sha256: &str) -> Result<DigestCheck> {
    if !sha256_hex(expected_sha256) {
        return Err(EngineError::new(
            "invalid_sha256",
            "Expected a 64-digit SHA-256 hex digest.",
        ));
    }
    let actual_sha256 = format!("{:x}", Sha256::digest(bytes));
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        return Err(EngineError::new(
            "input_digest_mismatch",
            "Input bytes differ from the pinned digest.",
        ));
    }
    Ok(DigestCheck {
        expected_sha256: expected_sha256.into(),
        actual_sha256,
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ArtifactEditionCheck {
    pub expected: Receipt,
    pub actual_sha256: Option<String>,
    pub verified: bool,
    pub error_code: Option<String>,
}

#[must_use]
#[derive(Debug, Serialize, Deserialize)]
pub struct ArtifactProvenanceReport {
    pub verified: bool,
    pub artifacts: Vec<ArtifactEditionCheck>,
}

/// Every receipt gets a result, including unreadable editions. Consult `verified` before use.
pub fn verify_artifact_editions(
    store: &DesktopStore,
    project: &str,
    receipts: &[Receipt],
) -> Result<ArtifactProvenanceReport> {
    if receipts.is_empty() {
        return Err(EngineError::new(
            "empty_artifact_evidence",
            "Expected at least one pinned edition.",
        ));
    }
    let artifacts = receipts
        .iter()
        .map(|expected| {
            let (actual_sha256, error_code) =
                match store.publication(project, &expected.name, expected.version) {
                    Ok((stored, bytes)) => {
                        let digest = format!("{:x}", Sha256::digest(&bytes));
                        let error = if digest != expected.sha256 {
                            Some("artifact_digest_mismatch")
                        } else if stored != *expected {
                            Some("artifact_receipt_mismatch")
                        } else {
                            None
                        };
                        (Some(digest), error)
                    }
                    Err(error) => (None, Some(error.code)),
                };
            ArtifactEditionCheck {
                expected: expected.clone(),
                actual_sha256,
                verified: error_code.is_none(),
                error_code: error_code.map(str::to_owned),
            }
        })
        .collect::<Vec<_>>();
    Ok(ArtifactProvenanceReport {
        verified: artifacts.iter().all(|item| item.verified),
        artifacts,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifiedRow {
    pub subject_id: String,
    pub actual: String,
    pub baseline_predicted: String,
    pub proposed_predicted: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SplitAuditReport {
    pub test_subjects: usize,
    pub observed_test_subjects: usize,
    pub prediction_rows: usize,
}

pub fn verify_subject_split_leakage(
    split: &SubjectSplit,
    prediction_rows: &[ClassifiedRow],
) -> Result<SplitAuditReport> {
    split.verify_disjoint()?;
    if prediction_rows.is_empty() {
        return Err(EngineError::new(
            "empty_predictions",
            "Expected held-out predictions.",
        ));
    }
    let test = split.test_subjects.iter().collect::<BTreeSet<_>>();
    let mut observed = BTreeSet::new();
    for row in prediction_rows {
        // Once disjointness holds, membership in test excludes both other partitions.
        if !test.contains(&row.subject_id) {
            return Err(EngineError::new(
                "subject_split_leakage",
                "A held-out prediction belongs to a subject outside the test partition.",
            ));
        }
        observed.insert(&row.subject_id);
    }
    Ok(SplitAuditReport {
        test_subjects: test.len(),
        observed_test_subjects: observed.len(),
        prediction_rows: prediction_rows.len(),
    })
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct ClassMetrics {
    pub support: usize,
    pub recall: f64,
    pub precision: f64,
    pub f1: f64,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct MulticlassMetrics {
    pub total_samples: usize,
    pub accuracy: f64,
    pub balanced_accuracy: f64,
    pub macro_f1: f64,
    pub per_class: BTreeMap<String, ClassMetrics>,
    /// Rows are actual labels and columns are predicted labels.
    pub confusion_matrix: BTreeMap<String, BTreeMap<String, usize>>,
}

fn invalid_predictions() -> EngineError {
    EngineError::new(
        "invalid_predictions",
        "Expected paired predictions with nonempty class labels.",
    )
}

/// Balanced accuracy uses classes present in the actual labels. Macro F1 uses
/// the union of actual and predicted labels, with zero for undefined ratios.
/// The dense matrix's key/count payload must fit in the classifier's 32 MiB evidence budget.
pub fn recount_multiclass_metrics(
    actual: &[String],
    predicted: &[String],
) -> Result<MulticlassMetrics> {
    if actual.len() != predicted.len() {
        return Err(invalid_predictions());
    }
    let classes = actual
        .iter()
        .chain(predicted)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    recount_with_classes(
        &classes,
        actual
            .iter()
            .zip(predicted)
            .map(|(a, p)| (a.as_str(), p.as_str())),
    )
}

fn recount_with_classes<'a>(
    classes: &[String],
    rows: impl Iterator<Item = (&'a str, &'a str)>,
) -> Result<MulticlassMetrics> {
    if classes.iter().any(|c| c.trim().is_empty()) {
        return Err(invalid_predictions());
    }
    let row_bytes = classes.iter().fold(0usize, |size, label| {
        size.saturating_add(size_of::<(String, usize)>())
            .saturating_add(label.len())
    });
    if row_bytes.saturating_mul(classes.len()) > 32 << 20 {
        return Err(EngineError::new(
            "confusion_matrix_too_large",
            "The dense confusion matrix exceeds the 32 MiB classification evidence budget.",
        ));
    }
    let mut predicted_counts: BTreeMap<_, _> =
        classes.iter().cloned().map(|c| (c, 0usize)).collect();
    let mut confusion_matrix: BTreeMap<_, _> = classes
        .iter()
        .cloned()
        .map(|c| (c, predicted_counts.clone()))
        .collect();
    let mut total_samples = 0;
    let mut correct = 0;
    for (actual, predicted) in rows {
        let cell = confusion_matrix
            .get_mut(actual)
            .and_then(|row| row.get_mut(predicted))
            .ok_or_else(invalid_predictions)?;
        *cell += 1;
        *predicted_counts
            .get_mut(predicted)
            .ok_or_else(invalid_predictions)? += 1;
        correct += usize::from(actual == predicted);
        total_samples += 1;
    }
    if total_samples == 0 {
        return Err(invalid_predictions());
    }
    let ratio = |n: usize, d: usize| n as f64 / d.max(1) as f64;
    let mut per_class = BTreeMap::new();
    let mut actual_classes = 0;
    let (mut recall_sum, mut f1_sum) = (0.0, 0.0);
    for (label, row) in &confusion_matrix {
        let support = row.values().sum();
        let guesses = predicted_counts[label];
        let hits = row[label];
        let recall = ratio(hits, support);
        let f1 = ratio(2 * hits, support + guesses);
        actual_classes += usize::from(support > 0);
        recall_sum += recall;
        f1_sum += f1;
        per_class.insert(
            label.clone(),
            ClassMetrics {
                support,
                recall,
                precision: ratio(hits, guesses),
                f1,
            },
        );
    }
    Ok(MulticlassMetrics {
        total_samples,
        accuracy: ratio(correct, total_samples),
        balanced_accuracy: recall_sum / actual_classes as f64,
        macro_f1: f1_sum / classes.len() as f64,
        per_class,
        confusion_matrix,
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct McNemarResult {
    /// Baseline correct, proposed incorrect.
    pub b: usize,
    /// Baseline incorrect, proposed correct.
    pub c: usize,
    pub chi_squared: f64,
    pub exact_p_value: f64,
}

// Relative binomial masses descend from a mode. Starting at 2^-n would
// underflow for large paired studies, including those with p close to one.
fn exact_binomial_two_sided(n: usize, tail: usize) -> f64 {
    let mode = n / 2;
    if tail == mode {
        return 1.0;
    }
    let mut weight = 1.0;
    let mut tail_mass = 0.0;
    let mut half_mass = if n.is_multiple_of(2) { 0.5 } else { 1.0 };
    for k in (1..=mode).rev() {
        weight *= k as f64 / (n - k + 1) as f64;
        if weight == 0.0 {
            break;
        }
        half_mass += weight;
        if k - 1 <= tail {
            tail_mass += weight;
        }
    }
    tail_mass / half_mass
}

pub fn mcnemar_paired_comparison(rows: &[ClassifiedRow]) -> Result<McNemarResult> {
    if rows.is_empty() {
        return Err(invalid_predictions());
    }
    let (mut b, mut c) = (0usize, 0usize);
    for row in rows {
        if [
            &row.actual,
            &row.baseline_predicted,
            &row.proposed_predicted,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
        {
            return Err(invalid_predictions());
        }
        match (
            row.actual == row.baseline_predicted,
            row.actual == row.proposed_predicted,
        ) {
            (true, false) => b += 1,
            (false, true) => c += 1,
            _ => {}
        }
    }
    let n = b + c;
    let chi_squared = if n == 0 {
        0.0
    } else {
        (b.abs_diff(c) as f64 - 1.0).powi(2) / n as f64
    };
    Ok(McNemarResult {
        b,
        c,
        chi_squared,
        exact_p_value: exact_binomial_two_sided(n, b.min(c)),
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeedSchedule {
    pub seeds: Vec<u64>,
    pub preregistered_metric: String,
    pub minimum_improvement: f64,
}

impl SeedSchedule {
    pub fn validate(&self) -> Result<()> {
        if self.seeds.is_empty()
            || self.seeds.iter().collect::<BTreeSet<_>>().len() != self.seeds.len()
            || self.preregistered_metric.trim().is_empty()
            || !self.minimum_improvement.is_finite()
            || self.minimum_improvement < 0.0
        {
            return Err(EngineError::new("invalid_seed_schedule", "Expected distinct preregistered seeds, a metric and a finite nonnegative improvement threshold."));
        }
        Ok(())
    }

    fn supports(&self, improvement: f64) -> bool {
        improvement >= self.minimum_improvement
            || (improvement > 0.0
                && self.minimum_improvement - improvement
                    <= f64::EPSILON * self.minimum_improvement)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum SeedStatus {
    Verified,
    Failed { code: String, message: String },
    ReplayMismatch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeedOutcome {
    pub seed: u64,
    pub status: SeedStatus,
    pub baseline_score: Option<f64>,
    pub proposed_score: Option<f64>,
    pub improvement: Option<f64>,
    pub reproduced: bool,
    pub supported: bool,
}

/// Scores summarize verified pairs, including every under-threshold pair.
/// Standard deviations use n-1 and are absent with fewer than two verified pairs.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct MultiSeedReport {
    pub schedule: SeedSchedule,
    pub total_seeds: usize,
    pub completed_seeds: usize,
    pub failed_seeds: usize,
    pub reproduced_seeds: usize,
    pub supported_seeds: usize,
    pub mean_baseline: Option<f64>,
    pub std_baseline: Option<f64>,
    pub mean_proposed: Option<f64>,
    pub std_proposed: Option<f64>,
    pub mean_improvement: Option<f64>,
    pub std_improvement: Option<f64>,
    pub min_improvement: Option<f64>,
    pub max_improvement: Option<f64>,
    pub outcomes: Vec<SeedOutcome>,
    /// Runner status for each attempted Python replay. An interrupted, unstarted seed
    /// has an outcome but no attempt. Direct aggregation leaves this map empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub replay_attempts: BTreeMap<u64, RunOutcome>,
}

fn check_seed_coverage(
    schedule: &SeedSchedule,
    mut seeds: impl Iterator<Item = u64>,
) -> Result<()> {
    let mut missing = schedule.seeds.iter().copied().collect::<BTreeSet<_>>();
    if !seeds.all(|s| missing.remove(&s)) || !missing.is_empty() {
        return Err(EngineError::new(
            "incomplete_seed_schedule",
            "Expected exactly one outcome for every scheduled seed and no additional seeds.",
        ));
    }
    Ok(())
}

fn mean_and_sample_std(scores: &[f64]) -> (Option<f64>, Option<f64>) {
    if scores.is_empty() {
        return (None, None);
    }
    let mean = scores.iter().sum::<f64>() / scores.len() as f64;
    let std = (scores.len() > 1).then(|| {
        (scores.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (scores.len() - 1) as f64).sqrt()
    });
    (Some(mean), std)
}

pub fn aggregate_seed_outcomes(
    schedule: &SeedSchedule,
    outcomes: Vec<SeedOutcome>,
) -> Result<MultiSeedReport> {
    schedule.validate()?;
    check_seed_coverage(schedule, outcomes.iter().map(|o| o.seed))?;
    let invalid_outcome = || {
        EngineError::new(
            "invalid_seed_outcome",
            "Seed scores, status and support must agree with the preregistration.",
        )
    };
    let mut baselines = Vec::new();
    let mut proposals = Vec::new();
    let mut improvements = Vec::new();
    for outcome in &outcomes {
        let scores = [
            outcome.baseline_score,
            outcome.proposed_score,
            outcome.improvement,
        ];
        if scores.iter().flatten().any(|v| !v.is_finite()) {
            return Err(invalid_outcome());
        }
        if outcome.status != SeedStatus::Verified {
            if outcome.reproduced || outcome.supported {
                return Err(invalid_outcome());
            }
            continue;
        }
        let [Some(baseline), Some(proposed), Some(improvement)] = scores else {
            return Err(invalid_outcome());
        };
        let delta = proposed - baseline;
        if !outcome.reproduced
            || (delta - improvement).abs() > f64::EPSILON
            || outcome.supported != schedule.supports(delta)
        {
            return Err(invalid_outcome());
        }
        baselines.push(baseline);
        proposals.push(proposed);
        improvements.push(delta);
    }
    let (mean_baseline, std_baseline) = mean_and_sample_std(&baselines);
    let (mean_proposed, std_proposed) = mean_and_sample_std(&proposals);
    let (mean_improvement, std_improvement) = mean_and_sample_std(&improvements);
    if [
        mean_baseline,
        std_baseline,
        mean_proposed,
        std_proposed,
        mean_improvement,
        std_improvement,
    ]
    .into_iter()
    .flatten()
    .any(|value| !value.is_finite())
    {
        return Err(invalid_outcome());
    }
    Ok(MultiSeedReport {
        schedule: schedule.clone(),
        total_seeds: outcomes.len(),
        completed_seeds: improvements.len(),
        failed_seeds: outcomes.len() - improvements.len(),
        reproduced_seeds: improvements.len(),
        supported_seeds: outcomes.iter().filter(|o| o.supported).count(),
        mean_baseline,
        std_baseline,
        mean_proposed,
        std_proposed,
        mean_improvement,
        std_improvement,
        min_improvement: improvements.iter().copied().reduce(f64::min),
        max_improvement: improvements.iter().copied().reduce(f64::max),
        outcomes,
        replay_attempts: BTreeMap::new(),
    })
}

#[must_use]
#[derive(Debug, Serialize, Deserialize)]
pub struct RcVerificationReport {
    pub verified: bool,
    pub theoretical_cutoff_hz: f64,
    pub theoretical_tau_s: f64,
    pub theoretical_rise_time_s: f64,
    pub cutoff_relative_error: f64,
    pub tau_relative_error: f64,
    pub rise_time_relative_error: f64,
    pub max_bode_gain_relative_error: f64,
    pub max_phase_relative_error: f64,
    pub max_transient_voltage_relative_error: f64,
    pub max_summary_relative_error: f64,
    pub program_sha256_valid: bool,
    pub netlist_sha256_valid: bool,
    pub netlist_digest_matches: bool,
}

/// Checks simulated magnitudes and every sample against the ideal first-order filter.
/// At t=0 the ideal output is zero, so the initial condition must match exactly.
pub fn verify_rc_simulation(
    sim: &RcFilterSimulation,
    max_relative_error: f64,
) -> Result<RcVerificationReport> {
    sim.input.validate()?;
    if !max_relative_error.is_finite() || max_relative_error < 0.0 {
        return Err(EngineError::new(
            "invalid_rc_tolerance",
            "Expected a finite nonnegative relative error tolerance.",
        ));
    }
    let invalid = || {
        EngineError::new("invalid_rc_evidence", "Expected complete, finite RC sweeps with increasing sample coordinates and the specified initial condition.")
    };
    let relative = |measured: f64, expected: f64| -> Result<f64> {
        let error = ((measured - expected) / expected).abs();
        if error.is_finite() {
            Ok(error)
        } else {
            Err(invalid())
        }
    };

    let tau = sim.input.resistance_ohms * sim.input.capacitance_farads;
    let cutoff = 1.0 / (std::f64::consts::TAU * tau);
    let rise = tau * 9.0_f64.ln();
    let ac = &sim.ac_samples;
    let transient = &sim.transient_samples;
    let count = 4 * sim.input.ac_points_per_decade as usize;
    if !(count..=count + 1).contains(&ac.len())
        || transient.len() != sim.input.transient_points as usize
        || relative(ac[0].frequency_hz, cutoff / 100.0)? > 1e-8
        || relative(ac[ac.len() - 1].frequency_hz, cutoff * 100.0)? > 1e-8
        || transient[0].time_s != 0.0
        || transient[0].v_out_v != 0.0
        || relative(transient[transient.len() - 1].time_s, 5.0 * tau)? > 1e-8
        || ac
            .windows(2)
            .any(|p| p[0].frequency_hz >= p[1].frequency_hz)
        || transient.windows(2).any(|p| p[0].time_s >= p[1].time_s)
    {
        return Err(invalid());
    }
    let mut max_gain: f64 = 0.0;
    let mut max_phase: f64 = 0.0;
    for sample in ac {
        let ratio = sample.frequency_hz / cutoff;
        let gain = 1.0 / ratio.hypot(1.0);
        let phase = -ratio.atan().to_degrees();
        max_gain = max_gain.max(relative(sample.gain_v_per_v, gain)?);
        max_phase = max_phase.max(relative(sample.phase_deg, phase)?);
    }
    let mut max_voltage: f64 = 0.0;
    for sample in &transient[1..] {
        let step = -sim.input.step_voltage_v * (-sample.time_s / tau).exp_m1();
        max_voltage = max_voltage.max(relative(sample.v_out_v, step)?);
    }
    let cutoff_error = relative(sim.measured_cutoff_hz, cutoff)?;
    let tau_error = relative(sim.measured_tau_s, tau)?;
    let rise_error = relative(sim.measured_rise_time_s, rise)?;
    let summary_error = relative(sim.theoretical_cutoff_hz, cutoff)?
        .max(relative(sim.theoretical_tau_s, tau)?)
        .max(relative(sim.theoretical_rise_time_s, rise)?)
        .max(relative(
            sim.gain_at_theoretical_cutoff_v_per_v,
            std::f64::consts::FRAC_1_SQRT_2,
        )?)
        .max(relative(sim.phase_at_theoretical_cutoff_deg, -45.0)?);
    let program_sha256_valid = sha256_hex(&sim.program_sha256);
    let netlist_sha256_valid = sha256_hex(&sim.netlist_sha256);
    let netlist_digest_matches =
        verify_input_digest(sim.netlist.as_bytes(), &sim.netlist_sha256).is_ok();
    let verified = program_sha256_valid
        && netlist_digest_matches
        && [
            cutoff_error,
            tau_error,
            rise_error,
            max_gain,
            max_phase,
            max_voltage,
            summary_error,
        ]
        .into_iter()
        .all(|e| e <= max_relative_error);
    Ok(RcVerificationReport {
        verified,
        theoretical_cutoff_hz: cutoff,
        theoretical_tau_s: tau,
        theoretical_rise_time_s: rise,
        cutoff_relative_error: cutoff_error,
        tau_relative_error: tau_error,
        rise_time_relative_error: rise_error,
        max_bode_gain_relative_error: max_gain,
        max_phase_relative_error: max_phase,
        max_transient_voltage_relative_error: max_voltage,
        max_summary_relative_error: summary_error,
        program_sha256_valid,
        netlist_sha256_valid,
        netlist_digest_matches,
    })
}

const CLASSIFICATION_MODELS: [&str; 4] = [
    "baseline",
    "standardized_knn",
    "ridge_linear",
    "multifeature_centroid",
];
const CLASSIFICATION_METRICS: [&str; 3] = ["accuracy", "balanced_accuracy", "macro_f1"];
const CLASSIFICATION_FOLDS: [&str; 2] = ["validation", "test"];
const CLASSIFICATION_METRIC_TOLERANCE: f64 = 1e-12;

/// Replays one classification seed per fresh kernel and verifies all saved prediction metrics.
/// A bare metric compares multifeature centroid to baseline. A model-qualified metric selects
/// that preregistered challenger, and the comparison always uses the held-out test fold.
/// A pre-cancelled request or zero deadline returns an error before starting. Once
/// started, an interruption retains earlier results and records the remaining failures.
/// A failed original run keeps its original diagnostic even if a later replay succeeds.
pub async fn verify_python_classification_replay(
    feature_csv: &str,
    schedule: &SeedSchedule,
    saved_runs: &[ExperimentRunRecord],
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<MultiSeedReport> {
    schedule.validate()?;
    check_seed_coverage(schedule, saved_runs.iter().map(|run| run.seed))?;
    let (model, metric) = schedule.preregistered_metric.split_once('.').unwrap_or((
        "multifeature_centroid",
        schedule.preregistered_metric.as_str(),
    ));
    if model == "baseline"
        || !CLASSIFICATION_MODELS.contains(&model)
        || !CLASSIFICATION_METRICS.contains(&metric)
    {
        return Err(EngineError::new(
            "invalid_classification_metric",
            "Preregister a supported classification metric and a non-baseline challenger.",
        ));
    }

    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(deadline_elapsed)?;
    let remaining = || {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        deadline
            .checked_duration_since(Instant::now())
            .filter(|t| !t.is_zero())
            .ok_or_else(deadline_elapsed)
    };
    remaining()?;
    let saved_by_seed: BTreeMap<_, _> = saved_runs.iter().map(|run| (run.seed, run)).collect();
    let mut outcomes = Vec::with_capacity(schedule.seeds.len());
    let mut input = None;
    let mut attempts = BTreeMap::new();
    for &seed in &schedule.seeds {
        let saved = saved_by_seed[&seed];
        let attempt = match remaining() {
            Ok(time) => {
                let run =
                    plan::run_python_tabular_classification(feature_csv, &[seed], cancel, time)
                        .await
                        .and_then(|runs| {
                            let [run] = runs.try_into().map_err(|_| {
                                EngineError::new(
                                    "invalid_replay_count",
                                    "Expected one run from the fresh kernel.",
                                )
                            })?;
                            Ok(run)
                        });
                let status = match &run {
                    Ok(run) => run.status.clone(),
                    Err(error) => RunOutcome::Failed {
                        code: error.code.into(),
                        message: error.message.clone(),
                    },
                };
                attempts.insert(seed, status);
                run
            }
            Err(error) => Err(error),
        };
        let mut outcome = SeedOutcome {
            seed,
            status: SeedStatus::ReplayMismatch,
            baseline_score: None,
            proposed_score: None,
            improvement: None,
            reproduced: false,
            supported: false,
        };
        match (&saved.status, &attempt) {
            (RunOutcome::Failed { code, message }, _)
            | (
                _,
                Ok(ExperimentRunRecord {
                    status: RunOutcome::Failed { code, message },
                    ..
                }),
            ) => {
                outcome.status = SeedStatus::Failed {
                    code: code.clone(),
                    message: message.clone(),
                };
            }
            (_, Err(error)) => {
                outcome.status = SeedStatus::Failed {
                    code: error.code.into(),
                    message: error.message.clone(),
                };
            }
            (_, Ok(fresh)) => {
                let input = input.get_or_insert_with(|| replay_input(feature_csv));
                let scores = input.as_ref().and_then(|input| {
                    classification_replay_scores(input, saved, fresh, model, metric)
                });
                if let Err(error) = remaining() {
                    outcome.status = SeedStatus::Failed {
                        code: error.code.into(),
                        message: error.message,
                    };
                } else if let Some((baseline, proposed)) = scores {
                    let improvement = proposed - baseline;
                    outcome.status = SeedStatus::Verified;
                    outcome.baseline_score = Some(baseline);
                    outcome.proposed_score = Some(proposed);
                    outcome.improvement = Some(improvement);
                    outcome.reproduced = true;
                    outcome.supported = schedule.supports(improvement);
                }
            }
        }
        outcomes.push(outcome);
    }
    let mut report = aggregate_seed_outcomes(schedule, outcomes)?;
    report.replay_attempts = attempts;
    Ok(report)
}

struct ClassificationReplayInput {
    sha256: String,
    classes: Vec<String>,
    held_out: BTreeMap<(String, String), (&'static str, String)>,
}

fn replay_input(feature_csv: &str) -> Option<ClassificationReplayInput> {
    let mut csv = ClassificationCsv(
        feature_csv
            .strip_prefix('\u{feff}')
            .unwrap_or(feature_csv)
            .chars()
            .peekable(),
    );
    let headers = csv
        .record()?
        .into_iter()
        .map(|header| replay_trim(&header).to_lowercase())
        .collect::<Vec<_>>();
    let column = |aliases: &[&str]| {
        headers
            .iter()
            .position(|name| aliases.contains(&name.as_str()))
    };
    let subject = column(&["subject_id", "subject", "participant_id", "participant"])?;
    let label = column(&["label", "class", "gesture", "target"])?;
    let fold = column(&["split", "fold"])?;
    let row_id = column(&["row_id", "sample_id", "window_id", "record_id"]);
    let mut classes = BTreeSet::new();
    let mut subjects = BTreeMap::new();
    let mut held_out = BTreeMap::new();
    let mut index = 0;
    while !csv.is_empty() {
        index += 1;
        if index > 20_000 {
            return None;
        }
        let row = csv.record()?;
        if row.len() != headers.len() {
            return None;
        }
        let partition = match replay_trim(&row[fold]).to_ascii_lowercase().as_str() {
            "train" => "train",
            "validation" | "val" => "validation",
            "test" => "test",
            _ => return None,
        };
        let subject = replay_trim(&row[subject]).to_owned();
        if *subjects.entry(subject.clone()).or_insert(partition) != partition {
            return None;
        }
        let actual = replay_trim(&row[label]).to_owned();
        if partition == "train" {
            classes.insert(actual);
        } else {
            let id =
                row_id.map_or_else(|| index.to_string(), |id| replay_trim(&row[id]).to_owned());
            if held_out
                .insert((subject, id), (partition, actual))
                .is_some()
            {
                return None;
            }
        }
    }
    Some(ClassificationReplayInput {
        sha256: format!("{:x}", Sha256::digest(feature_csv)),
        classes: classes.into_iter().collect(),
        held_out,
    })
}

fn replay_trim(field: &str) -> &str {
    field.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}'))
}

fn classification_replay_scores(
    input: &ClassificationReplayInput,
    saved: &ExperimentRunRecord,
    fresh: &ExperimentRunRecord,
    challenger: &str,
    metric: &str,
) -> Option<(f64, f64)> {
    let predictions = fresh.predictions_csv.as_deref()?;
    if saved.kind != ExperimentKind::Classification
        || fresh.kind != ExperimentKind::Classification
        || saved.seed != fresh.seed
        || saved.code_sha256 != fresh.code_sha256
        || fresh.metrics.get("input_sha256")?.as_str()? != input.sha256
        || saved.predictions_csv.as_deref()? != predictions
        || !classification_metadata_equal(&saved.metrics, &fresh.metrics)
    {
        return None;
    }
    let classes = &input.classes;
    if !fresh
        .metrics
        .get("classes")?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .eq(classes.iter().map(|name| Some(name.as_str())))
    {
        return None;
    }
    let mut csv = ClassificationCsv(predictions.chars().peekable());
    if csv.record()?
        != [
            "row_id",
            "subject_id",
            "split",
            "model",
            "actual",
            "predicted",
        ]
    {
        return None;
    }
    let mut rows = BTreeMap::<_, Vec<_>>::new();
    let mut seen = BTreeSet::new();
    while !csv.is_empty() {
        let [id, subject, fold, model, actual, predicted]: [String; 6] =
            csv.record()?.try_into().ok()?;
        let model = *CLASSIFICATION_MODELS.iter().find(|&&name| name == model)?;
        let (key, (expected_fold, expected_label)) =
            input.held_out.get_key_value(&(subject, id))?;
        if *expected_fold != fold || expected_label != &actual || !seen.insert((model, key)) {
            return None;
        }
        let predicted = &classes[classes.binary_search(&predicted).ok()?];
        rows.entry((*expected_fold, model))
            .or_default()
            .push((expected_label.as_str(), predicted.as_str()));
    }

    let mut scores = BTreeMap::new();
    for fold in CLASSIFICATION_FOLDS {
        let expected_rows = input
            .held_out
            .values()
            .filter(|(name, _)| *name == fold)
            .count();
        for model in CLASSIFICATION_MODELS {
            let entries = rows.remove(&(fold, model)).unwrap_or_default();
            let reported = fresh.metrics.get("models")?.get(model)?.get(fold)?;
            if entries.len() != expected_rows {
                return None;
            }
            if entries.is_empty() {
                if !reported.is_null() {
                    return None;
                }
                continue;
            }
            let recount = recount_with_classes(classes, entries.into_iter()).ok()?;
            for (name, value) in CLASSIFICATION_METRICS.into_iter().zip([
                recount.accuracy,
                recount.balanced_accuracy,
                recount.macro_f1,
            ]) {
                if (reported.get(name)?.as_f64()? - value).abs() > CLASSIFICATION_METRIC_TOLERANCE {
                    return None;
                }
                if fold == "test" && name == metric {
                    scores.insert(model, value);
                }
            }
            let support: Vec<_> = classes
                .iter()
                .map(|name| recount.per_class[name].support)
                .collect();
            let confusion: Vec<Vec<_>> = classes
                .iter()
                .map(|actual| {
                    classes
                        .iter()
                        .map(|predicted| recount.confusion_matrix[actual][predicted])
                        .collect()
                })
                .collect();
            if reported.get("support")? != &serde_json::json!(support)
                || reported.get("confusion_matrix")? != &serde_json::json!(confusion)
            {
                return None;
            }
        }
    }
    Some((*scores.get("baseline")?, *scores.get(challenger)?))
}

fn classification_metadata_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(a, b)| classification_metadata_equal(a, b))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, a)| {
                    right
                        .get(key)
                        .is_some_and(|b| classification_metadata_equal(a, b))
                })
        }
        (Value::Number(left), Value::Number(right)) if left.is_f64() && right.is_f64() => left
            .as_f64()
            .zip(right.as_f64())
            .is_some_and(|(a, b)| (a - b).abs() <= CLASSIFICATION_METRIC_TOLERANCE),
        (left, right) => left == right,
    }
}

// Both tables use Python's CSV dialect, including escaped quotes and quoted record separators.
struct ClassificationCsv<'a>(std::iter::Peekable<std::str::Chars<'a>>);

impl ClassificationCsv<'_> {
    fn is_empty(&mut self) -> bool {
        self.0.peek().is_none()
    }

    fn record(&mut self) -> Option<Vec<String>> {
        let mut row = Vec::new();
        loop {
            let mut field = String::new();
            if self.0.next_if_eq(&'"').is_some() {
                loop {
                    match self.0.next()? {
                        '"' if self.0.next_if_eq(&'"').is_some() => field.push('"'),
                        '"' => break,
                        ch => field.push(ch),
                    }
                }
            } else {
                while let Some(ch) = self.0.next_if(|ch| !matches!(ch, ',' | '\r' | '\n')) {
                    field.push(ch);
                }
            }
            row.push(field);
            match self.0.next() {
                Some(',') => {}
                Some('\r') => {
                    self.0.next_if_eq(&'\n');
                    return Some(row);
                }
                Some('\n') | None => return Some(row),
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod classification_replay_tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn recounts_every_model_and_fold_with_quoted_labels() {
        let input = replay_input(concat!(
            "\u{feff}participant_id,fold,gesture,rms\r\n",
            "train,train,active,0\r\n",
            "train,train,\"주먹,\"\"왼쪽\"\"\",1\r\n",
            "\"내,담자\",val,\"주먹,\"\"왼쪽\"\"\",1\r\n",
            "held,test,active,0\r\n",
            "held_again,test,active,0\r\n",
        ))
        .unwrap();
        let mut predictions = "row_id,subject_id,split,model,actual,predicted\n".to_owned();
        let mut models = serde_json::Map::new();
        for model in CLASSIFICATION_MODELS {
            writeln!(
                predictions,
                "3,\"내,담자\",validation,{model},\"주먹,\"\"왼쪽\"\"\",\"주먹,\"\"왼쪽\"\"\""
            )
            .unwrap();
            writeln!(predictions, "4,held,test,{model},active,active").unwrap();
            writeln!(predictions, "5,held_again,test,{model},active,active").unwrap();
            models.insert(
                model.into(),
                serde_json::json!({
                    "validation": {
                        "accuracy": 1.0, "balanced_accuracy": 1.0, "macro_f1": 0.5,
                        "support": [0, 1], "confusion_matrix": [[0, 0], [0, 1]],
                    },
                    "test": {
                        "accuracy": 1.0, "balanced_accuracy": 1.0, "macro_f1": 0.5,
                        "support": [2, 0], "confusion_matrix": [[2, 0], [0, 0]],
                    },
                }),
            );
        }
        let fresh = ExperimentRunRecord {
            run_id: "replayed".into(),
            plan_version: 1,
            step_id: "classification".into(),
            kind: ExperimentKind::Classification,
            seed: 1,
            status: RunOutcome::Succeeded,
            code_sha256: "test-code".into(),
            python_version: String::new(),
            dependencies: Vec::new(),
            metrics: serde_json::json!({
                "input_sha256": input.sha256,
                "classes": input.classes,
                "models": models,
            }),
            predictions_csv: Some(predictions),
            artifacts: Vec::new(),
        };
        let mut saved = fresh.clone();
        saved.metrics["models"]["baseline"]["test"]["balanced_accuracy"] =
            serde_json::json!(1.0 - 1e-14);
        assert_eq!(
            classification_replay_scores(&input, &saved, &fresh, "ridge_linear", "macro_f1"),
            Some((0.5, 0.5))
        );
        let mut duplicate = fresh.clone();
        duplicate.predictions_csv = fresh.predictions_csv.as_ref().map(|predictions| {
            predictions.replace(
                "5,held_again,test,ridge_linear,active,active",
                "4,held,test,ridge_linear,active,active",
            )
        });
        assert_eq!(
            classification_replay_scores(
                &input,
                &duplicate,
                &duplicate,
                "ridge_linear",
                "macro_f1",
            ),
            None,
        );
        saved.metrics["models"]["standardized_knn"]["validation"]["support"] =
            serde_json::json!([1, 0]);
        assert_eq!(
            classification_replay_scores(&input, &saved, &saved, "ridge_linear", "macro_f1"),
            None,
        );
    }
}
