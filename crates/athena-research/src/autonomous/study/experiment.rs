use athena_core::EngineError;
use athena_runtime::CancellationToken;
use athena_tooling::notebook::{
    discover_python_kernels_with_cancel, CellOutput, PythonKernelSession, Stream,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fmt::Write, time::Duration};
use tokio::time::Instant;

type Result<T> = std::result::Result<T, EngineError>;

const PYTHON: &str = include_str!("experiment.py");
const VERSION: &str = "grouped-classification-v1";
pub const PROTOCOL_INSTRUCTIONS: &str = r#"Return exactly one JSON object with fields hypothesis, dataset, seed, groups, samples_per_group, minimum_improvement. Use a one-line hypothesis (1–500 characters) that predicts the proposed method will improve held-out balanced accuracy by at least the specified absolute fraction over the baseline. Supported datasets are synthetic signal and tabular. For signal, nearest centroid compares the first reading with the mean of 24 readings. For tabular, nearest centroid compares the first feature with all four features. Your hypothesis must describe exactly that supported comparison and name the synthetic dataset. Never propose measuring a real population, a multimodal model, or a named external dataset with this adapter. Set dataset to "signal" or "tabular", seed to an integer from 0 through 4294967295, groups and samples_per_group to integers from 8 through 32, and minimum_improvement to a number from 0.01 through 0.50. The adapter reserves whole groups for testing. Supply no extra fields, external inputs, or code."#;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dataset {
    Signal,
    Tabular,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Protocol {
    pub hypothesis: String,
    pub dataset: Dataset,
    pub seed: u32,
    pub groups: u8,
    pub samples_per_group: u8,
    pub minimum_improvement: f64,
}

impl Protocol {
    pub fn validate(&self) -> Result<()> {
        if self.hypothesis.trim().is_empty()
            || self.hypothesis.chars().count() > 500
            || self.hypothesis.chars().any(char::is_control)
            || !(8..=32).contains(&self.groups)
            || !(8..=32).contains(&self.samples_per_group)
            || !(0.01..=0.50).contains(&self.minimum_improvement)
        {
            return Err(EngineError::new(
                "invalid_study_protocol",
                "Expected a one-line hypothesis, 8–32 groups and samples per group, and a 0.01–0.50 improvement threshold.",
            ));
        }
        Ok(())
    }

    pub fn operational_hypothesis(&self) -> String {
        format!(
            "On the frozen held-out synthetic groups, {} will exceed {} in balanced accuracy by at least {:.3}.",
            Method::Proposed.label(self.dataset),
            Method::Baseline.label(self.dataset),
            self.minimum_improvement
        )
    }

    fn python_config(&self) -> String {
        let config = json!({
            "version": VERSION,
            "dataset": self.dataset,
            "seed": self.seed,
            "groups": self.groups,
            "samples_per_group": self.samples_per_group,
        });
        format!("json.loads({:?})", config.to_string())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Baseline,
    Proposed,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Proposed => "proposed",
        }
    }

    fn label(self, dataset: Dataset) -> &'static str {
        match (dataset, self) {
            (Dataset::Signal, Self::Baseline) => "Nearest centroid using the first reading",
            (Dataset::Signal, Self::Proposed) => "Nearest centroid using the waveform mean",
            (Dataset::Tabular, Self::Baseline) => "Nearest centroid using the first feature",
            (Dataset::Tabular, Self::Proposed) => "Nearest centroid using all four features",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Prediction {
    pub group: u8,
    pub sample: u8,
    pub actual: u8,
    pub predicted: u8,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Metrics {
    pub balanced_accuracy: f64,
    pub class_count: [u32; 2],
    pub class_correct: [u32; 2],
    pub class_recall: [f64; 2],
}

impl Metrics {
    fn recount(rows: &[Prediction]) -> Result<Self> {
        let mut class_count = [0; 2];
        let mut class_correct = [0; 2];
        for row in rows {
            if row.actual > 1 || row.predicted > 1 {
                return Err(invalid_output());
            }
            let label = usize::from(row.actual);
            class_count[label] += 1;
            class_correct[label] += u32::from(row.actual == row.predicted);
        }
        if class_count.contains(&0) {
            return Err(invalid_output());
        }
        let class_recall = [0, 1].map(|i| f64::from(class_correct[i]) / f64::from(class_count[i]));
        Ok(Self {
            balanced_accuracy: (class_recall[0] + class_recall[1]) / 2.0,
            class_count,
            class_correct,
            class_recall,
        })
    }

    fn agrees_with(&self, replay: &Self) -> bool {
        self.class_count == replay.class_count
            && self.class_correct == replay.class_correct
            && (self.balanced_accuracy - replay.balanced_accuracy).abs() <= f64::EPSILON
            && self
                .class_recall
                .iter()
                .zip(replay.class_recall)
                .all(|(saved, fresh)| (saved - fresh).abs() <= f64::EPSILON)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Experiment {
    pub dataset: Dataset,
    pub dataset_sha256: String,
    pub seed: u32,
    pub groups: u8,
    pub samples_per_group: u8,
    pub train_groups: Vec<u8>,
    pub test_groups: Vec<u8>,
    pub method: Method,
    pub method_label: String,
    pub version: String,
    pub python_version: String,
    pub code_sha256: String,
    pub metrics: Metrics,
    pub rows: Vec<Prediction>,
}

impl Experiment {
    fn reproduces(&self, replay: &Self) -> bool {
        self.method == replay.method
            && self.method_label == replay.method_label
            && self.dataset == replay.dataset
            && self.dataset_sha256 == replay.dataset_sha256
            && self.seed == replay.seed
            && self.groups == replay.groups
            && self.samples_per_group == replay.samples_per_group
            && self.train_groups == replay.train_groups
            && self.test_groups == replay.test_groups
            && self.version == replay.version
            && self.code_sha256 == replay.code_sha256
            && self.rows == replay.rows
            && self.metrics.agrees_with(&replay.metrics)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Verification {
    pub reproduced: bool,
    pub supported: bool,
    pub baseline_balanced_accuracy: f64,
    pub proposed_balanced_accuracy: f64,
    pub improvement: f64,
    pub minimum_improvement: f64,
    pub baseline_recount: Metrics,
    pub proposed_recount: Metrics,
    pub replay_python_version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PythonOutput {
    dataset_sha256: String,
    train_groups: Vec<u8>,
    test_groups: Vec<u8>,
    results: Vec<PythonResult>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PythonResult {
    method: Method,
    rows: Vec<Prediction>,
}

fn invalid_output() -> EngineError {
    EngineError::new(
        "study_experiment_output",
        "Python returned invalid experiment evidence.",
    )
}

impl PythonOutput {
    fn into_experiments(
        self,
        protocol: &Protocol,
        methods: &[Method],
        python_version: &str,
    ) -> Result<Vec<Experiment>> {
        let mut all_groups = [&self.train_groups[..], &self.test_groups[..]].concat();
        all_groups.sort_unstable();
        if !all_groups.into_iter().eq(0..protocol.groups)
            || !self.train_groups.windows(2).all(|w| w[0] < w[1])
            || !self.test_groups.windows(2).all(|w| w[0] < w[1])
            || self.test_groups.len() != usize::from(protocol.groups / 4)
            || self.dataset_sha256.len() != 64
            || !self
                .dataset_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || !self
                .results
                .iter()
                .map(|result| result.method)
                .eq(methods.iter().copied())
        {
            return Err(invalid_output());
        }
        let code_sha256 = format!("{:x}", Sha256::digest(PYTHON));
        let expected_rows = self
            .test_groups
            .iter()
            .flat_map(|&group| (0..protocol.samples_per_group).map(move |sample| (group, sample)));
        let mut experiments = Vec::new();
        for result in self.results {
            if !result
                .rows
                .iter()
                .map(|row| (row.group, row.sample))
                .eq(expected_rows.clone())
            {
                return Err(invalid_output());
            }
            let metrics = Metrics::recount(&result.rows)?;
            if let Some(first) = experiments.first() {
                let first: &Experiment = first;
                if !first
                    .rows
                    .iter()
                    .map(|row| row.actual)
                    .eq(result.rows.iter().map(|row| row.actual))
                {
                    return Err(invalid_output());
                }
            }
            experiments.push(Experiment {
                dataset: protocol.dataset,
                dataset_sha256: self.dataset_sha256.clone(),
                seed: protocol.seed,
                groups: protocol.groups,
                samples_per_group: protocol.samples_per_group,
                train_groups: self.train_groups.clone(),
                test_groups: self.test_groups.clone(),
                method: result.method,
                method_label: result.method.label(protocol.dataset).into(),
                version: VERSION.into(),
                python_version: python_version.into(),
                code_sha256: code_sha256.clone(),
                metrics,
                rows: result.rows,
            });
        }
        Ok(experiments)
    }
}

pub async fn execute(
    protocol: &Protocol,
    method: Method,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<Experiment> {
    let mut outputs = run(protocol, vec![method], cancel, timeout).await?;
    outputs.pop().ok_or_else(invalid_output)
}

pub(super) async fn execute_pair(
    protocol: &Protocol,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<[Experiment; 2]> {
    run(
        protocol,
        vec![Method::Baseline, Method::Proposed],
        cancel,
        timeout,
    )
    .await?
    .try_into()
    .map_err(|_| invalid_output())
}

pub async fn verify(
    protocol: &Protocol,
    baseline: &Experiment,
    proposed: &Experiment,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<Verification> {
    let [fresh_baseline, fresh_proposed] = execute_pair(protocol, cancel, timeout).await?;
    let reproduced = baseline.reproduces(&fresh_baseline) && proposed.reproduces(&fresh_proposed);
    let baseline_balanced_accuracy = fresh_baseline.metrics.balanced_accuracy;
    let proposed_balanced_accuracy = fresh_proposed.metrics.balanced_accuracy;
    let improvement = proposed_balanced_accuracy - baseline_balanced_accuracy;
    Ok(Verification {
        reproduced,
        supported: reproduced && improvement + f64::EPSILON >= protocol.minimum_improvement,
        baseline_balanced_accuracy,
        proposed_balanced_accuracy,
        improvement,
        minimum_improvement: protocol.minimum_improvement,
        baseline_recount: fresh_baseline.metrics,
        proposed_recount: fresh_proposed.metrics,
        replay_python_version: fresh_baseline.python_version,
    })
}

async fn run(
    protocol: &Protocol,
    methods: Vec<Method>,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<Vec<Experiment>> {
    protocol.validate()?;
    let cancelled = || EngineError::new("research_cancelled", "Research task cancelled.");
    let elapsed = || EngineError::new("research_timeout", "Experiment deadline elapsed.");
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    if timeout.is_zero() {
        return Err(elapsed());
    }
    let deadline = Instant::now() + timeout.min(Duration::from_secs(90));
    let token = cancel.child_token();
    let _cancel_on_drop = token.clone().drop_guard();
    let worker_token = token.clone();
    let protocol = protocol.clone();
    let mut worker = tokio::task::spawn_blocking(move || {
        let kernel = discover_python_kernels_with_cancel(&worker_token)
            .into_iter()
            .next()
            .ok_or_else(|| {
                EngineError::new(
                    "study_python_unavailable",
                    "A local Python 3.11 or newer compatible with the notebook kernel is required.",
                )
            })?;
        let work = tempfile::tempdir().map_err(|_| {
            EngineError::new(
                "study_experiment_workspace",
                "Could not create an experiment workspace.",
            )
        })?;
        let mut session = PythonKernelSession::start_with_cancel(
            &kernel,
            "grouped-classification-study",
            work.path(),
            protocol.seed,
            &worker_token,
        )?;
        let config = protocol.python_config();
        let methods_json = json!(methods);
        let source = format!(
            "{PYTHON}\n\nprint(json.dumps(run({config}, {methods_json}), allow_nan=False))"
        );
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(elapsed)?;
        let execution = session.execute_cell(&source, remaining, worker_token)?;
        let [CellOutput::Text {
            stream: Stream::Stdout,
            text,
            ..
        }] = execution.outputs.as_slice()
        else {
            return Err(invalid_output());
        };
        serde_json::from_str::<PythonOutput>(text)
            .map_err(|_| invalid_output())?
            .into_experiments(&protocol, &methods, &execution.environment.python_version)
    });
    let reason = tokio::select! {
        biased;
        _ = cancel.cancelled() => cancelled(),
        _ = tokio::time::sleep_until(deadline) => elapsed(),
        result = &mut worker => return result.map_err(|_| EngineError::new(
            "study_experiment_worker", "The experiment worker stopped unexpectedly.",
        ))?,
    };
    token.cancel();
    let _ = worker.await;
    Err(reason)
}

pub fn notebook(protocol: &Protocol) -> Value {
    let config = protocol.python_config();
    let threshold = json!(protocol.minimum_improvement);
    let code = format!(
        "{PYTHON}\n\nevidence = run({config}, ['baseline', 'proposed'])\nthreshold = {threshold}\n"
    );
    let summary = r#"scores = []
for result in evidence["results"]:
    rows = result["rows"]
    recall = [sum(x["actual"] == x["predicted"] == label for x in rows)
              / sum(x["actual"] == label for x in rows) for label in (0, 1)]
    scores.append(sum(recall) / 2)
    print(result["method"], "balanced accuracy", scores[-1], "class recall", recall)
print("Balanced accuracy gain", scores[1] - scores[0], "minimum gain", threshold)
print("Training groups", evidence["train_groups"], "held-out groups", evidence["test_groups"])
print("Synthetic dataset SHA-256", evidence["dataset_sha256"])
"#;
    json!({
        "nbformat": 4, "nbformat_minor": 5,
        "metadata": { "kernelspec": { "name": "python3", "display_name": "Python 3", "language": "python" } },
        "cells": [
            { "id": "design", "cell_type": "markdown", "metadata": {}, "source":
                "# Grouped synthetic classification\nNearest centroids are fitted on training groups and evaluated on disjoint test groups. The evidence variable contains the predictions for each held-out sample." },
            { "id": "replay", "cell_type": "code", "metadata": {}, "execution_count": null,
                "outputs": [], "source": code + summary }
        ]
    })
}

pub fn csv(baseline: &Experiment, proposed: &Experiment) -> String {
    let mut data = "method,group,sample,actual,predicted\n".to_owned();
    for experiment in [baseline, proposed] {
        for row in &experiment.rows {
            writeln!(
                &mut data,
                "{},{},{},{},{}",
                experiment.method.name(),
                row.group,
                row.sample,
                row.actual,
                row.predicted
            )
            .expect("writing to a String succeeds");
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protocol(dataset: Dataset) -> Protocol {
        Protocol {
            hypothesis:
                "The proposed features improve held-out balanced accuracy by at least 0.03.".into(),
            dataset,
            seed: 1729,
            groups: 16,
            samples_per_group: 24,
            minimum_improvement: 0.03,
        }
    }

    #[test]
    fn protocol_rejects_extra_inputs_and_out_of_range_parameters() {
        let mut valid = protocol(Dataset::Signal);
        assert!(valid.validate().is_ok());
        let mut extra = serde_json::to_value(&valid).unwrap();
        extra["code"] = json!("print('arbitrary code')");
        assert!(serde_json::from_value::<Protocol>(extra).is_err());
        valid.minimum_improvement = f64::NAN;
        assert!(valid.validate().is_err());
    }

    #[tokio::test]
    async fn local_python_replays_grouped_predictions_and_checks_the_threshold() {
        let cancel = CancellationToken::new();
        let timeout = Duration::from_secs(20);
        for dataset in [Dataset::Signal, Dataset::Tabular] {
            let mut protocol = protocol(dataset);
            let baseline = match execute(&protocol, Method::Baseline, &cancel, timeout).await {
                Err(error) if error.code == "study_python_unavailable" => {
                    assert!(
                        std::env::var_os("ATHENA_REQUIRE_LIVE_SCIENCE").is_none(),
                        "{error}"
                    );
                    eprintln!("SKIPPED: {error}");
                    return;
                }
                result => result.unwrap(),
            };
            let proposed = execute(&protocol, Method::Proposed, &cancel, timeout)
                .await
                .unwrap();
            let baseline: Experiment =
                serde_json::from_slice(&serde_json::to_vec(&baseline).unwrap()).unwrap();
            let proposed: Experiment =
                serde_json::from_slice(&serde_json::to_vec(&proposed).unwrap()).unwrap();
            assert_eq!(baseline.dataset_sha256, proposed.dataset_sha256);
            assert!(baseline
                .test_groups
                .iter()
                .all(|group| !baseline.train_groups.contains(group)));
            assert_eq!(baseline.rows.len(), baseline.test_groups.len() * 24);
            assert_eq!(
                csv(&baseline, &proposed).lines().count(),
                1 + 2 * baseline.rows.len()
            );
            let result = verify(&protocol, &baseline, &proposed, &cancel, timeout)
                .await
                .unwrap();
            assert!(result.reproduced && result.supported, "{result:?}");
            assert!(result.proposed_recount.agrees_with(&proposed.metrics));
            assert_ne!(
                result.proposed_recount.class_count[0],
                result.proposed_recount.class_count[1]
            );

            protocol.minimum_improvement = 0.50;
            let high_threshold = verify(&protocol, &baseline, &proposed, &cancel, timeout)
                .await
                .unwrap();
            assert!(high_threshold.reproduced && !high_threshold.supported);
            protocol.minimum_improvement = 0.03;
            let mut modified = proposed.clone();
            modified.rows[0].predicted ^= 1;
            let tampered = verify(&protocol, &baseline, &modified, &cancel, timeout)
                .await
                .unwrap();
            assert!(!tampered.reproduced && !tampered.supported);
        }
    }

    #[tokio::test]
    async fn cancelled_execution_does_not_start_a_kernel() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let error = execute(
            &protocol(Dataset::Signal),
            Method::Baseline,
            &cancel,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "research_cancelled");
    }
}
