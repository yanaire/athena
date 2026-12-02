//! Wave 3 acceptance tests use the native tool launcher and isolated on-disk stores.
#![forbid(unsafe_code)]

use async_trait::async_trait;
use athena_core::{
    engineering::{Surface, SurfaceKind},
    EngineError,
};
use athena_research::autonomous::*;
use athena_runtime::{
    engineering::{
        policy::{ExecutionPolicy, Platform, ResourceLimits, WorkerPolicy},
        process::{execute, ProcessOutput},
    },
    CancellationToken,
};
use athena_storage::{DatasetEntry, DesktopStore, ScientificBlobStore, StoreQuota};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet, fmt::Write, path::Path, sync::atomic::AtomicBool, time::Duration,
};
use tempfile::{tempdir, TempDir};

const PROJECT: &str = "wave3";
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct NativeWorker {
    work: TempDir,
    policy: ExecutionPolicy,
}

impl NativeWorker {
    fn new() -> Self {
        Self {
            work: tempdir().unwrap(),
            policy: ExecutionPolicy::for_platform(
                Platform::host(),
                WorkerPolicy::Native,
                ResourceLimits {
                    timeout: Duration::from_secs(5),
                    max_stream_bytes: 4096,
                },
            ),
        }
    }

    async fn awk(
        &self,
        tool: &str,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<ProcessOutput, EngineError> {
        let program = Path::new("/usr/bin/awk");
        let output = execute(
            tool,
            program,
            args,
            self.work.path(),
            self.policy.limits,
            cancel,
        )
        .await?;
        let receipt = &output.receipt;
        assert_eq!(receipt.program, program);
        assert_eq!(receipt.tool_id, tool);
        assert_eq!(receipt.policy_hash, self.policy.hash());
        assert_eq!(receipt.isolation_level, self.policy.isolation);
        assert_eq!(receipt.exit_code, Some(0), "{:?}", output.stderr);
        assert!(receipt.streams_complete && !receipt.timed_out && !receipt.cancelled);
        assert!(output.stderr.is_empty());
        assert_eq!(receipt.stdout_bytes, output.stdout.len());
        assert_eq!(receipt.stdout_sha256, sha(&output.stdout));
        Ok(output)
    }
}

fn register(
    store: &ScientificBlobStore,
    dataset: &str,
    media_type: &str,
    bytes: &[u8],
) -> DatasetEntry {
    let blob = store.import(PROJECT, media_type, bytes, &ACTIVE).unwrap();
    assert_eq!(blob.sha256, sha(bytes));
    assert_eq!(blob.size_bytes, bytes.len() as u64);
    let entry = store
        .registry()
        .register(PROJECT, dataset, &blob.sha256)
        .unwrap();
    assert_eq!(entry.blob, blob);
    entry
}

fn read_edition(store: &ScientificBlobStore, pin: &DatasetEntry) -> Vec<u8> {
    let edition = store
        .registry()
        .get(PROJECT, &pin.dataset_id, pin.version)
        .unwrap();
    assert_eq!(&edition, pin);
    let blob = edition.blob;
    store.verify(PROJECT, &blob.sha256, &ACTIVE).unwrap();
    let mut bytes = Vec::new();
    for offset in (0..blob.size_bytes).step_by(512) {
        let len = (blob.size_bytes - offset).min(512) as usize;
        bytes.extend(
            store
                .read_range(PROJECT, &blob.sha256, offset, len)
                .unwrap(),
        );
    }
    assert_eq!(sha(&bytes), blob.sha256);
    bytes
}

// Sweep an ideal low-pass filter across its half-power frequency. Only the
// component values cross the process boundary. The objective stays in the engine.
const RC_SWEEP: &str = r#"BEGIN {
    angular_tau = (2 * atan2(0, -1)) * (r * c)
    print "frequency_hz,power_gain"
    for (i = -8; i <= 8; i++) {
        f = (1 / angular_tau) * 2^i
        x = angular_tau * f
        printf "%.17g,%.17g\n", f, 1 / (1 + x*x)
    }
}"#;

fn half_power_hz(csv: &[u8]) -> f64 {
    let mut lines = std::str::from_utf8(csv).unwrap().lines();
    assert_eq!(lines.next(), Some("frequency_hz,power_gain"));
    let points: Vec<_> = lines
        .map(|line| {
            let (f, gain) = line.split_once(',').unwrap();
            (f.parse::<f64>().unwrap(), gain.parse::<f64>().unwrap())
        })
        .collect();
    assert_eq!(points.len(), 17);
    assert!(points
        .windows(2)
        .all(|p| p[0].0 < p[1].0 && p[0].1 > p[1].1));
    let crossings: Vec<_> = points
        .iter()
        .filter(|(_, gain)| (gain - 0.5).abs() < 1e-12)
        .collect();
    assert_eq!(crossings.len(), 1);
    crossings[0].0
}

struct RcLab {
    worker: NativeWorker,
    blobs: ScientificBlobStore,
    publications: DesktopStore,
}

#[async_trait]
impl RcCutoffTool for RcLab {
    async fn measure_hz(
        &self,
        parameters: RcParameters,
        candidate_sha256: &str,
        cancel: &CancellationToken,
    ) -> Result<f64, EngineError> {
        let r = format!("r={:.17e}", parameters.resistance_ohm);
        let c = format!("c={:.17e}", parameters.capacitance_f);
        let output = self
            .worker
            .awk("rc-sweep", &["-v", &r, "-v", &c, RC_SWEEP], cancel)
            .await?;
        let trace = register(&self.blobs, "rc-response", "text/csv", &output.stdout);
        assert_eq!(trace.blob.sha256, output.receipt.stdout_sha256);
        let provenance = json!({
            "candidate_sha256": candidate_sha256, "parameters": parameters,
            "trace": trace, "execution": output.receipt,
        });
        self.publications.publish(
            PROJECT,
            &format!("rc-{candidate_sha256}.json"),
            "application/json",
            None,
            &serde_json::to_vec(&provenance).unwrap(),
        )?;
        let bytes = read_edition(&self.blobs, &trace);
        assert_eq!(
            self.blobs.read_range(PROJECT, &trace.blob.sha256, 7, 12)?,
            &output.stdout[7..19]
        );
        Ok(half_power_hz(&bytes))
    }
}

fn rc_spec() -> AutonomousMissionSpec {
    AutonomousMissionSpec::rc_low_pass(
        1000.0,
        1e-6,
        RcBounds {
            resistance_ohm: Range {
                min: 1000.0,
                max: 10_000.0,
            },
            capacitance_f: Range {
                min: 10e-9,
                max: 100e-9,
            },
        },
    )
}

#[tokio::test]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    ignore = "requires the Linux or macOS native launcher"
)]
async fn integrated_rc_circuit_optimization() {
    let root = tempdir().unwrap();
    let lab = RcLab {
        worker: NativeWorker::new(),
        blobs: ScientificBlobStore::open(&root.path().join("blobs"), StoreQuota::default())
            .unwrap(),
        publications: DesktopStore::open(&root.path().join("private/research.db"), None).unwrap(),
    };
    lab.publications.create_project(PROJECT, "Wave 3").unwrap();
    let router = ProviderRouter::default();
    let mut engine = ResearchEngine::new(rc_spec(), &CancellationToken::new()).unwrap();
    assert_eq!(
        engine.advance_with_rc_tool(&router, &lab).await.unwrap(),
        RunStatus::Running
    );
    let baseline = engine.best().unwrap().unwrap();
    while engine.status() == RunStatus::Running {
        engine.advance_with_rc_tool(&router, &lab).await.unwrap();
    }
    let result = engine.result().unwrap().unwrap();
    assert_eq!(result.reason, StopReason::ToleranceMet);
    assert!(result.iterations_completed > 1);
    let winner = result.winner.unwrap();
    assert!(baseline.measurement.absolute_error_hz > engine.spec().stopping.absolute_tolerance_hz);
    assert!(winner.measurement.absolute_error_hz <= engine.spec().stopping.absolute_tolerance_hz);

    let board = engine.blackboard().entries();
    let mut versions = BTreeSet::new();
    let mut winning_trace = None;
    for (verdict_id, entry) in board.iter().enumerate() {
        let JournalEvent::VerifierVerdict {
            execution,
            evaluation,
            accepted,
            ..
        } = entry.event
        else {
            continue;
        };
        assert!(accepted);
        assert!(matches!(
            board[execution].event,
            JournalEvent::ExecutionStarted {
                role: ResearchRole::Verifier,
                ..
            }
        ));
        let JournalEvent::DeterministicEvaluation {
            candidate,
            measurement,
        } = board[evaluation].event
        else {
            panic!("missing measurement")
        };
        let proposal = &board[candidate];
        let JournalEvent::Candidate {
            parameters,
            execution,
            hypothesis,
        } = proposal.event
        else {
            panic!("missing candidate")
        };
        assert!(matches!(
            board[execution].event,
            JournalEvent::ExecutionStarted {
                role: ResearchRole::Worker | ResearchRole::Moonshot,
                ..
            }
        ));
        let JournalEvent::Hypothesis { execution, .. } = board[hypothesis].event else {
            panic!("missing plan")
        };
        assert!(matches!(
            board[execution].event,
            JournalEvent::ExecutionStarted {
                role: ResearchRole::Chief,
                ..
            }
        ));

        let (receipt, bytes) = lab
            .publications
            .publication(PROJECT, &format!("rc-{}.json", proposal.sha256), 1)
            .unwrap();
        assert_eq!(sha(&bytes), receipt.sha256);
        let provenance: Value = serde_json::from_slice(&bytes).unwrap();
        let trace: DatasetEntry = serde_json::from_value(provenance["trace"].clone()).unwrap();
        assert!(versions.insert(trace.version));
        assert_eq!(provenance["candidate_sha256"], proposal.sha256);
        assert_eq!(provenance["parameters"], json!(parameters));
        assert_eq!(
            provenance["execution"]["policy_hash"],
            lab.worker.policy.hash()
        );
        assert_eq!(provenance["execution"]["stdout_sha256"], trace.blob.sha256);
        let csv = read_edition(&lab.blobs, &trace);
        assert_eq!(half_power_hz(&csv), measurement.cutoff_hz);
        assert_eq!(
            engine.spec().metric.evaluate(parameters).unwrap(),
            measurement
        );
        if verdict_id == winner.verdict {
            assert_eq!(candidate, winner.candidate);
            winning_trace = Some((trace, csv));
        }
    }
    assert_eq!(versions.len(), 3 * result.iterations_completed as usize);
    let (trace, csv) = winning_trace.unwrap();
    let artifact = lab
        .publications
        .publish(PROJECT, "winning-rc-response.csv", "text/csv", None, &csv)
        .unwrap();
    let descriptor = serde_json::to_vec(&Surface {
        kind: SurfaceKind::Circuit,
        artifact,
    })
    .unwrap();
    assert!(descriptor.len() < 1024);
    let surface: Surface = serde_json::from_slice(&descriptor).unwrap();
    assert_eq!(surface.kind, SurfaceKind::Circuit);
    let (receipt, published) = lab
        .publications
        .publication(PROJECT, &surface.artifact.name, surface.artifact.version)
        .unwrap();
    assert_eq!(surface.artifact, receipt);
    assert_eq!(receipt.sha256, trace.blob.sha256);
    assert_eq!(published, csv);
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct EmgWindow {
    subject: u8,
    active: bool,
    rms_uv: u16,
}

fn synthetic_emg() -> Vec<EmgWindow> {
    let mut windows = Vec::new();
    for window in 0..6 {
        for subject in 0..10 {
            for active in [false, true] {
                windows.push(EmgWindow {
                    subject,
                    active,
                    rms_uv: 30 + u16::from(subject) + 5 * window + 90 * u16::from(active),
                });
            }
        }
    }
    windows
}

// Rank unique subjects by a seeded digest so the assignment is independent of row order.
fn emg_subjects(rows: &[EmgWindow], seed: u64) -> [BTreeSet<u8>; 3] {
    let ids: BTreeSet<_> = rows.iter().map(|row| row.subject).collect();
    let mut ids: Vec<_> = ids.into_iter().collect();
    ids.sort_by_cached_key(|id| {
        Sha256::new()
            .chain_update(seed.to_le_bytes())
            .chain_update([*id])
            .finalize()
    });
    assert_eq!(ids.len(), 10);
    [&ids[..6], &ids[6..8], &ids[8..]].map(|ids| ids.iter().copied().collect())
}

#[derive(Clone, Copy, Debug, Serialize)]
struct RmsScaler {
    mean_uv: f64,
    std_uv: f64,
}

impl RmsScaler {
    fn fit(train: &[&EmgWindow]) -> Self {
        let n = train.len() as f64;
        let mean_uv = train.iter().map(|r| f64::from(r.rms_uv)).sum::<f64>() / n;
        let variance = train
            .iter()
            .map(|r| (f64::from(r.rms_uv) - mean_uv).powi(2))
            .sum::<f64>()
            / n;
        assert!(variance > 0.0);
        Self {
            mean_uv,
            std_uv: variance.sqrt(),
        }
    }

    fn normalize(self, uv: u16) -> f64 {
        (f64::from(uv) - self.mean_uv) / self.std_uv
    }
}

#[derive(Debug)]
struct PreparedEmg<'a> {
    train: Vec<&'a EmgWindow>,
    validation: Vec<&'a EmgWindow>,
    final_test: Vec<&'a EmgWindow>,
    scaler: RmsScaler,
}

fn prepare_emg<'a>(
    rows: &'a [EmgWindow],
    subjects: &[BTreeSet<u8>; 3],
) -> Result<PreparedEmg<'a>, &'static str> {
    let [train, validation, test] = subjects;
    if !train.is_disjoint(validation) || !train.is_disjoint(test) || !validation.is_disjoint(test) {
        return Err("subject overlap");
    }
    let [train, validation, final_test] = subjects.each_ref().map(|ids| {
        rows.iter()
            .filter(|row| ids.contains(&row.subject))
            .collect::<Vec<_>>()
    });
    if train.is_empty()
        || validation.is_empty()
        || final_test.is_empty()
        || train.len() + validation.len() + final_test.len() != rows.len()
    {
        return Err("incomplete split");
    }
    Ok(PreparedEmg {
        scaler: RmsScaler::fit(&train),
        train,
        validation,
        final_test,
    })
}

#[derive(Debug, Serialize)]
struct EmgScore {
    correct: usize,
    total: usize,
    predictions_sha256: String,
}

async fn score_emg<'a>(
    worker: &NativeWorker,
    scaler: RmsScaler,
    threshold_z: f64,
    rows: impl Iterator<Item = &'a EmgWindow>,
) -> EmgScore {
    let mut features = String::new();
    let mut labels = Vec::new();
    for row in rows {
        writeln!(features, "{:.17e}", scaler.normalize(row.rms_uv)).unwrap();
        labels.push(row.active);
    }
    std::fs::write(worker.work.path().join("features.txt"), features).unwrap();
    let threshold = format!("threshold={threshold_z:.17e}");
    let output = worker
        .awk(
            "emg-classify",
            &[
                "-v",
                &threshold,
                "{ print ($1 > threshold) }",
                "features.txt",
            ],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let predictions: Vec<_> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|s| match s {
            "0" => false,
            "1" => true,
            _ => panic!("invalid class prediction {s}"),
        })
        .collect();
    assert_eq!(predictions.len(), labels.len());
    EmgScore {
        correct: predictions
            .iter()
            .zip(&labels)
            .filter(|(p, y)| p == y)
            .count(),
        total: labels.len(),
        predictions_sha256: output.receipt.stdout_sha256,
    }
}

#[derive(Serialize)]
struct EmgTrial {
    fraction: f64,
    threshold_z: f64,
    validation: EmgScore,
}

async fn emg_trials(
    worker: &NativeWorker,
    scaler: RmsScaler,
    train: &[&EmgWindow],
    validation: &[&EmgWindow],
) -> Vec<EmgTrial> {
    // Fit class centroids on training windows. Tune the decision boundary between them.
    let [rest, active] = [false, true].map(|label| {
        let class: Vec<_> = train.iter().filter(|row| row.active == label).collect();
        class
            .iter()
            .map(|row| scaler.normalize(row.rms_uv))
            .sum::<f64>()
            / class.len() as f64
    });
    let mut trials = Vec::new();
    for fraction in [0.0, 0.5, 1.0] {
        let threshold_z = rest + fraction * (active - rest);
        let validation = score_emg(worker, scaler, threshold_z, validation.iter().copied()).await;
        trials.push(EmgTrial {
            fraction,
            threshold_z,
            validation,
        });
    }
    trials
}

async fn run_emg(blobs: &ScientificBlobStore, pin: &DatasetEntry, seed: u64) -> (Vec<u8>, Vec<u8>) {
    let rows: Vec<EmgWindow> = serde_json::from_slice(&read_edition(blobs, pin)).unwrap();
    let subjects = emg_subjects(&rows, seed);
    let PreparedEmg {
        train,
        validation,
        final_test,
        scaler,
    } = prepare_emg(&rows, &subjects).unwrap();
    let worker = NativeWorker::new();
    let trials = emg_trials(&worker, scaler, &train, &validation).await;
    let winner = trials.iter().max_by_key(|t| t.validation.correct).unwrap();
    assert_eq!(winner.fraction, 0.5);
    assert!(winner.validation.correct > trials[0].validation.correct);
    assert!(winner.validation.correct > trials[2].validation.correct);
    // Consume the held-out windows in a single prediction pass after model selection.
    let test = score_emg(&worker, scaler, winner.threshold_z, final_test.into_iter()).await;
    assert_eq!((test.correct, test.total), (24, 24));

    let report = serde_json::to_vec(&json!({
        "dataset": pin, "seed": seed, "policy_sha256": worker.policy.hash(),
        "subjects": {"train": subjects[0], "validation": subjects[1], "final_test": subjects[2]},
        "model": "RMS class-centroid threshold", "training_scaler": scaler,
        "trials": trials, "winning_fraction": winner.fraction, "final_test": test,
    }))
    .unwrap();
    let root = tempdir().unwrap();
    let publications = DesktopStore::open(&root.path().join("private/emg.db"), None).unwrap();
    publications.create_project(PROJECT, "Wave 3").unwrap();
    let artifact = publications
        .publish(
            PROJECT,
            "emg-evaluation.json",
            "application/json",
            None,
            &report,
        )
        .unwrap();
    let descriptor = serde_json::to_vec(&Surface {
        kind: SurfaceKind::TrainingDashboard,
        artifact,
    })
    .unwrap();
    assert!(descriptor.len() < 1024);
    let receipt = publications
        .publish(
            PROJECT,
            "emg-surface.json",
            "application/json",
            None,
            &descriptor,
        )
        .unwrap();
    let (_, descriptor) = publications
        .publication(PROJECT, &receipt.name, receipt.version)
        .unwrap();
    assert_eq!(sha(&descriptor), receipt.sha256);
    let surface: Surface = serde_json::from_slice(&descriptor).unwrap();
    assert_eq!(surface.kind, SurfaceKind::TrainingDashboard);
    let (receipt, published) = publications
        .publication(PROJECT, &surface.artifact.name, surface.artifact.version)
        .unwrap();
    assert_eq!(receipt, surface.artifact);
    assert_eq!(published, report);
    assert_eq!(receipt.sha256, sha(&published));
    let evaluation: Value = serde_json::from_slice(&published).unwrap();
    let source: DatasetEntry = serde_json::from_value(evaluation["dataset"].clone()).unwrap();
    assert_eq!(&source, pin);
    (published, descriptor)
}

#[tokio::test]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    ignore = "requires the Linux or macOS native launcher"
)]
async fn emg_classification_subject_split_anti_leakage_and_reproducibility() {
    let root = tempdir().unwrap();
    let blobs =
        ScientificBlobStore::open(&root.path().join("blobs"), StoreQuota::default()).unwrap();
    let rows = synthetic_emg();
    let pin = register(
        &blobs,
        "emg-windows",
        "application/json",
        &serde_json::to_vec(&rows).unwrap(),
    );
    assert_eq!(pin.version, 1);
    assert!(pin.blob.size_bytes > 512);
    let seed = 42;
    let subjects = emg_subjects(&rows, seed);
    for (from, to) in [(0, 1), (0, 2), (1, 2)] {
        let mut leaky = subjects.clone();
        leaky[to].insert(*subjects[from].first().unwrap());
        assert_eq!(prepare_emg(&rows, &leaky).unwrap_err(), "subject overlap");
    }
    let prepared = prepare_emg(&rows, &subjects).unwrap();
    let actual_subjects = [&prepared.train, &prepared.validation, &prepared.final_test]
        .map(|fold| fold.iter().map(|r| r.subject).collect::<BTreeSet<_>>());
    assert_eq!(actual_subjects, subjects);
    let scaler = prepared.scaler;
    let n = prepared.train.len() as f64;
    let z = prepared.train.iter().map(|r| scaler.normalize(r.rms_uv));
    assert!((z.clone().sum::<f64>() / n).abs() < 1e-12);
    assert!((z.map(|v| v * v).sum::<f64>() / n - 1.0).abs() < 1e-12);
    for held_out in &subjects[1..] {
        let mut perturbed = rows.clone();
        for row in perturbed
            .iter_mut()
            .filter(|r| held_out.contains(&r.subject))
        {
            row.rms_uv += 10_000;
        }
        let refit = prepare_emg(&perturbed, &subjects).unwrap().scaler;
        assert_eq!(scaler.mean_uv.to_bits(), refit.mean_uv.to_bits());
        assert_eq!(scaler.std_uv.to_bits(), refit.std_uv.to_bits());
    }
    let first = run_emg(&blobs, &pin, seed).await;
    let replay = run_emg(&blobs, &pin, seed).await;
    assert_eq!(
        first, replay,
        "published evaluation and surface must reproduce byte for byte"
    );
}
