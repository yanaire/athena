//! Live, headless test of trusted notebook code and licensed dataset restoration.

use super::*;
use crate::native::notebook::{tests::renderer_request, NotebookService};
use athena_tooling::notebook::{CellOutput, Stream};
use serde_json::{json, Value};
use std::{fmt::Write, sync::Arc};

const STUDY: &str = "emg-study";
const RECEIVING: &str = "receiving-lab";
const DATASET: &str = "synthetic-emg";
const BOOK: &str = "emg";
const CELL: &str = "train";
const SEED: u32 = 1729;
const SOURCE: &str = include_str!("emg_acceptance.py");
const TRAIN: [&str; 5] = ["S01", "S02", "S03", "S04", "S05"];
const TEST: [&str; 3] = ["S06", "S07", "S08"];

struct Workspace {
    _root: tempfile::TempDir,
    db: PathBuf,
    host: Arc<NativeHost>,
    notebook: NotebookService,
}

impl Workspace {
    fn new(project: &str) -> Self {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let db = root.path().join("private/athena.sqlite");
        let host = NativeHost::open(&db, None, "http://127.0.0.1:11434").unwrap();
        host.store.create_project(project, project).unwrap();
        let notebook = NotebookService::new(Arc::clone(&host), &db);
        Self {
            _root: root,
            db,
            host,
            notebook,
        }
    }

    fn bundle(&self) -> ResearchBundleService<'_> {
        ResearchBundleService::for_host(&self.host)
    }

    fn blobs(&self) -> ScientificBlobStore {
        ScientificBlobStore::open(&self.bundle().blob_root, StoreQuota::default()).unwrap()
    }

    fn register_csv(&self, csv: &[u8]) -> DatasetEntry {
        let blobs = self.blobs();
        let blob = blobs
            .import(STUDY, "text/csv", csv, &AtomicBool::new(false))
            .unwrap();
        blobs
            .registry()
            .register_with_format(STUDY, DATASET, &blob.sha256, Some(DatasetFormat::Csv))
            .unwrap()
    }

    fn invoke(&self, command: &str, args: Value) -> Value {
        renderer_request(&self.notebook, &json!({"command": command, "args": args}))
            .unwrap_or_else(|e| panic!("{command} failed: {e}"))
    }

    fn train(
        &self,
        kernel: &str,
        version: i64,
    ) -> (PublicationReceipt, Report, BTreeMap<String, f64>) {
        let edition = serde_json::to_value(self.notebook.open(STUDY, BOOK).unwrap()).unwrap();
        let imported: NotebookDocument =
            serde_json::from_value(edition["document"].clone()).unwrap();
        let [cell] = imported.current.cells.as_slice() else {
            panic!("Expected exactly one trusted synthetic test cell");
        };
        assert_eq!(
            (cell.cell_id.as_str(), cell.source.as_str()),
            (CELL, SOURCE)
        );
        let environment = self.invoke(
            "native_notebook_kernel_start",
            json!({
                "projectId": STUDY, "notebookId": BOOK,
                "grant": {"kernelId": kernel, "trustBoundary": "local_host_python",
                          "approveLocalHost": true, "seed": SEED}
            }),
        );
        for package in ["numpy", "scipy", "scikit-learn"] {
            assert!(
                environment["package_versions"][package].is_string(),
                "{environment}"
            );
        }

        let blobs = self.blobs();
        let pin = blobs.registry().get(STUDY, DATASET, version).unwrap();
        assert_eq!(pin.format, Some(DatasetFormat::Csv));
        assert_eq!(pin.blob.project_id, STUDY);
        // The fixture stages verified registry bytes in the notebook worker's own directory.
        let work = self
            .db
            .with_extension("v040")
            .join(STUDY)
            .join("notebooks")
            .join(format!("work-{BOOK}"));
        let input = fs::File::create(work.join("input.csv")).unwrap();
        let verified = blobs
            .backup(STUDY, &pin.blob.sha256, input, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(verified, pin.blob);

        let executed = self
            .notebook
            .execute_cell(
                STUDY,
                BOOK,
                &serde_json::from_value(json!({
                    "pin": edition["notebookRef"], "cellId": CELL, "cellVersion": cell.cell_version,
                    "requestId": uuid::Uuid::new_v4().to_string(), "timeoutMs": 30_000
                }))
                .unwrap(),
                |_| {},
            )
            .unwrap();
        let executed = serde_json::to_value(executed).unwrap();
        let document: NotebookDocument =
            serde_json::from_value(executed["document"].clone()).unwrap();
        assert!(document.current.version > imported.current.version);
        let [CellOutput::Text {
            stream: Stream::Stdout,
            text,
            sha256,
        }] = document.current.cells[0].outputs.as_slice()
        else {
            panic!(
                "Unexpected notebook outputs: {:?}",
                document.current.cells[0].outputs
            );
        };
        let receipt: PublicationReceipt = serde_json::from_value(self.invoke(
            "native_notebook_publish_artifact", json!({
                "projectId": STUDY, "notebookId": BOOK, "artifact": {
                    "pin": executed["notebookRef"], "cellId": CELL, "outputIndex": 0, "sha256": sha256
                }
            })
        )).unwrap();
        self.notebook.shutdown(STUDY, BOOK).unwrap();
        let (published, output) = self
            .host
            .store
            .publication(STUDY, &receipt.name, receipt.version)
            .unwrap();
        assert_eq!(published, receipt);
        assert_eq!(output, text.as_bytes());

        let report: Report = serde_json::from_slice(&output).unwrap();
        let raw = blobs
            .read_range(STUDY, &pin.blob.sha256, 0, pin.blob.size_bytes as usize)
            .unwrap();
        assert_eq!(report.source_sha256, pin.blob.sha256);
        assert_eq!(digest(&raw), pin.blob.sha256);
        let metrics = independently_score(&raw, &report);
        println!(
            "Python {environment}; input {} → publication {} v{} {}",
            report.source_sha256, receipt.name, receipt.version, receipt.sha256
        );
        (receipt, report, metrics)
    }
}

fn synthetic_csv(swap_test_amplitudes: bool) -> Vec<u8> {
    use std::f64::consts::TAU;
    let mut csv = String::from("subject,trial,label,sample,emg_mv\n");
    for subject in 1..=8 {
        for trial in 0..4 {
            let label = usize::from(trial >= 2);
            let active = (label == 1) ^ (swap_test_amplitudes && subject >= 6);
            let amp = if active { 1.45 } else { 0.28 } * (1.0 + subject as f64 / 40.0);
            let freq = (68 + 3 * subject + trial) as f64;
            for sample in 0..192 {
                let t = sample as f64 / 1000.0;
                let signal = amp * (TAU * freq * t + subject as f64 / 7.0).sin()
                    + 0.11 * (TAU * 8.0 * t).sin()
                    + 0.05 * (TAU * 230.0 * t).cos();
                writeln!(
                    &mut csv,
                    "S{subject:02},{trial},{label},{sample},{signal:.7}"
                )
                .unwrap();
            }
        }
    }
    csv.into_bytes()
}

#[derive(Deserialize)]
struct Prediction {
    subject: String,
    trial: usize,
    prediction: usize,
}

#[derive(Deserialize)]
struct Report {
    source_sha256: String,
    train_subjects: Vec<String>,
    test_subjects: Vec<String>,
    predictions: Vec<Prediction>,
    accuracy: f64,
    balanced_accuracy: f64,
    confusion: [[usize; 2]; 2],
}

fn independently_score(raw: &[u8], report: &Report) -> BTreeMap<String, f64> {
    assert_eq!(report.train_subjects, TRAIN);
    assert_eq!(report.test_subjects, TEST);
    let mut labels = BTreeMap::new();
    for line in std::str::from_utf8(raw).unwrap().lines().skip(1) {
        let mut fields = line.split(',');
        let subject = fields.next().unwrap();
        let trial: usize = fields.next().unwrap().parse().unwrap();
        let label: usize = fields.next().unwrap().parse().unwrap();
        let sample = fields.next().unwrap();
        if TEST.contains(&subject) && sample == "0" {
            assert!(labels.insert((subject, trial), label).is_none());
        }
    }
    assert_eq!(labels.len(), 12);
    let mut confusion = [[0; 2]; 2];
    for prediction in &report.predictions {
        let label = labels
            .remove(&(prediction.subject.as_str(), prediction.trial))
            .unwrap();
        confusion[label][prediction.prediction] += 1;
    }
    assert!(labels.is_empty());
    let accuracy = (confusion[0][0] + confusion[1][1]) as f64 / 12.0;
    assert_eq!(confusion.map(|row| row.iter().sum::<usize>()), [6, 6]);
    let balanced_accuracy = (confusion[0][0] as f64 / 6.0 + confusion[1][1] as f64 / 6.0) / 2.0;
    assert_eq!(report.confusion, confusion);
    assert!((report.accuracy - accuracy).abs() < 1e-12);
    assert!((report.balanced_accuracy - balanced_accuracy).abs() < 1e-12);
    BTreeMap::from([
        ("accuracy".into(), accuracy),
        ("balanced_accuracy".into(), balanced_accuracy),
    ])
}

#[test]
#[ignore = "requires explicit trusted local Python approval and NumPy, SciPy, scikit-learn"]
fn synthetic_emg_subject_holdout_reproduces_after_bundle_restore() {
    assert_eq!(std::env::var("ATHENA_EMG_ACCEPTANCE").as_deref(), Ok("1"));
    let kernel = athena_tooling::notebook::discover_python_environments()
        .into_iter()
        .find(|env| {
            ["numpy", "scipy", "scikit-learn"]
                .iter()
                .all(|package| env.environment.package_versions.contains_key(*package))
        })
        .expect(
            "Put an approved Python environment with NumPy, SciPy and scikit-learn first on PATH",
        )
        .kernel
        .kernel_id;

    let origin = Workspace::new(STUDY);
    let input = synthetic_csv(false);
    let dataset = origin.register_csv(&input);
    origin.invoke(
        "native_notebook_create",
        json!({
            "projectId": STUDY, "notebookId": BOOK,
            "cells": [{"cellId": CELL, "kind": "code", "source": SOURCE}]
        }),
    );
    let (original, report, metrics) = origin.train(&kernel, dataset.version);
    assert_eq!(report.confusion, [[6, 0], [0, 6]]);
    let options = || ExportOptions {
        datasets: vec![DatasetChoice {
            dataset_id: DATASET.into(),
            version: dataset.version as u64,
            sha256: dataset.blob.sha256.clone(),
            license: "CC0-1.0".into(),
            policy: DatasetInclusionPolicy::RedistributableEmbed,
        }],
        expected_metrics: metrics.clone(),
    };
    let preview = origin.bundle().export_preview(STUDY, options()).unwrap();
    assert_eq!(
        (
            preview.artifact_count,
            preview.notebook_count,
            preview.datasets.len()
        ),
        (1, 1, 1)
    );
    assert_eq!(preview.expected_metrics, metrics);
    let path = origin.bundle().export(STUDY, options()).unwrap();

    let target = Workspace::new(RECEIVING);
    assert!(target.host.store.require_project(STUDY).is_err());
    let bundle = target.bundle();
    let preview = bundle.import_preview(RECEIVING, &path).unwrap();
    assert!(!preview.conflict);
    let approval = ImportApproval {
        bundle_sha256: preview.bundle_sha256.unwrap(),
    };
    let access = bundle
        .import_atomic(RECEIVING, STUDY, &path, &approval)
        .unwrap();
    assert_eq!(access.len(), 1);
    let entry = access.first_key_value().unwrap().0.as_str();
    assert_eq!(access[entry], DatasetAccess::ArchiveOnly);
    assert!(bundle.restore_dataset(STUDY, entry).is_err());
    target
        .host
        .change_selection(|store| store.select_project(STUDY))
        .unwrap();
    let blobs = target.blobs();
    assert!(blobs
        .registry()
        .get(STUDY, DATASET, dataset.version)
        .is_err());
    let restored = bundle.restore_dataset(STUDY, entry).unwrap();
    assert_eq!(
        restored,
        blobs
            .registry()
            .get(STUDY, DATASET, dataset.version)
            .unwrap()
    );
    assert_eq!(restored.blob.sha256, dataset.blob.sha256);

    let compare = |metrics, editions| {
        bundle.verify_reproduction(STUDY, metrics, editions, NumericalTolerance::default())
    };
    let baseline = compare(metrics.clone(), BTreeMap::new()).unwrap();
    assert!(!baseline.audit.passed);
    assert_eq!(baseline.datasets[entry].access, DatasetAccess::Registered);
    let (bundle_output, expected) = baseline.expected_artifacts.first_key_value().unwrap();
    assert_eq!(expected.artifact_id, original.name);
    assert_eq!(expected.sha256, original.sha256);
    assert!(compare(
        metrics.clone(),
        BTreeMap::from([(bundle_output.clone(), original.version)])
    )
    .is_err());

    let (rerun, repeated, measured) = target.train(&kernel, restored.version);
    assert_eq!(rerun.name, original.name);
    assert!(rerun.version > original.version);
    assert_eq!(repeated.confusion, report.confusion);
    let result = compare(
        measured,
        BTreeMap::from([(bundle_output.clone(), rerun.version)]),
    )
    .unwrap();
    assert!(result.audit.passed);

    let changed_input = synthetic_csv(true);
    for (original_row, changed_row) in std::str::from_utf8(&input)
        .unwrap()
        .lines()
        .zip(std::str::from_utf8(&changed_input).unwrap().lines())
    {
        if original_row != changed_row {
            assert!(TEST.contains(&original_row.split(',').next().unwrap()));
            assert!(original_row
                .split(',')
                .take(4)
                .eq(changed_row.split(',').take(4)));
        }
    }
    let challenge = target.register_csv(&changed_input);
    assert_ne!(challenge.blob.sha256, restored.blob.sha256);
    let (changed, report, measured) = target.train(&kernel, challenge.version);
    assert_eq!(report.confusion, [[0, 6], [6, 0]]);
    let result = compare(
        measured,
        BTreeMap::from([(bundle_output.clone(), changed.version)]),
    )
    .unwrap();
    assert!(!result.audit.passed);
    assert!(result.audit.metrics.values().all(|check| !check.passed));
    assert!(!result.audit.artifacts[bundle_output].passed);
    println!("Train S01–S05 (20 trials), test S06–S08 (12 trials); accuracy and balanced accuracy 1.0 → 1.0 → 0.0.");
}
