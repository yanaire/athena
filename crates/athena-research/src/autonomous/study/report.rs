use super::{
    cancelled, docs_prefix, error, Discovery, Experiment, Protocol, Result, Review, Verification,
};
use super::{
    signal::{SignalResult, CLASSIFICATION_REASON, TOOL_VERSION},
    state::{Stage, Study},
};
use athena_core::{
    surface::VerificationLevel,
    v040::{ArtifactRef, ProvenanceRef, ReproductionManifest},
};
use athena_runtime::CancellationToken;
use athena_storage::{
    publication::{Publication, Receipt, MAX_PUBLICATION_BYTES},
    research_bundle::{
        BundleEntry, BundleManifest, BundleSnapshot, DatasetInclusionPolicy, EntryKind,
        ProvenanceEdge,
    },
    DesktopStore,
};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

fn failed() -> athena_core::EngineError {
    error(
        "research_bundle",
        "Could not publish the reproducible study artifacts.",
    )
}

struct File {
    path: String,
    kind: EntryKind,
    media: &'static str,
    bytes: Vec<u8>,
}

impl File {
    fn json(path: impl Into<String>, value: &impl Serialize) -> Result<Self> {
        Ok(Self {
            path: path.into(),
            kind: EntryKind::Artifact {
                deterministic: true,
            },
            media: "application/json",
            bytes: serde_json::to_vec_pretty(value).map_err(|_| failed())?,
        })
    }

    fn text(path: &str, media: &'static str, text: String) -> Self {
        Self {
            path: path.into(),
            kind: EntryKind::Artifact {
                deterministic: true,
            },
            media,
            bytes: text.into_bytes(),
        }
    }
}

fn sanitized(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\n' | '\r' | '\t' => ' ',
            '<' => '‹',
            '>' => '›',
            '[' => '(',
            ']' => ')',
            '`' => '\'',
            ch => ch,
        })
        .filter(|ch| !ch.is_control())
        .collect()
}

pub(super) fn publish(
    store: &DesktopStore,
    study: &Study,
    discovery: &Discovery,
    review: &Review,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<Vec<Receipt>> {
    let check = || {
        if cancel.is_cancelled() {
            Err(cancelled())
        } else if Instant::now() >= deadline {
            Err(error("timeout", "The research time limit was reached."))
        } else {
            Ok(())
        }
    };
    check()?;
    let path = tempfile::tempdir().map_err(|_| failed())?;
    let prefix = docs_prefix(study);
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failed())?
        .as_secs()
        .to_string();
    let selected = review
        .candidates
        .iter()
        .find(|item| item.id == review.selected)
        .ok_or_else(failed)?;
    let signal = if let Some(selection) = study.selection() {
        let signal: SignalResult = super::task_output(study, Stage::Baseline)?;
        if !signal.matches_selection(selection) {
            return Err(failed());
        }
        Some(signal)
    } else {
        None
    };
    let (literature, gap, bib) = super::literature::review_docs(discovery, review);
    let mut files = vec![
        File::json(
            "research_plan.json",
            &json!({"goal":study.goal,"model":study.model,"limits":study.limits,"topics":review,"literature_editions":discovery.receipts,"tokens_used":study.tokens_used,"experiments_used":study.experiments_used,"inference_cost_usd":0,
                "experiment_data": if signal.is_some() {"attached_recording"} else {"synthetic"}}),
        )?,
        File::text("literature_review.md", "text/markdown", literature),
        File::text("research_gap.md", "text/markdown", gap),
        File::text("references.bib", "application/x-bibtex", bib),
    ];
    let mut summary = String::new();
    let mut metrics = BTreeMap::new();
    let mut seeds = BTreeMap::new();
    let mut edges: Vec<(String, String)> = vec![
        ("literature_review.md".into(), "research_gap.md".into()),
        ("research_gap.md".into(), "research_plan.json".into()),
        ("literature_review.md".into(), "manuscript.md".into()),
    ];
    let (methods, scope, runtime) = if let Some(signal) = &signal {
        let verification: serde_json::Value = super::task_output(study, Stage::Verify)?;
        let reproduced = verification
            .get("reproduced")
            .and_then(|value| value.as_bool());
        if reproduced == Some(true)
            && !verification
                .get("signal")
                .and_then(|value| serde_json::from_value::<SignalResult>(value.clone()).ok())
                .is_some_and(|replay| signal.matches_replay(&replay))
        {
            return Err(failed());
        }
        let [start, end] = signal.range_seconds;
        summary.push_str(&format!(
            "### Selected recording interval\n\nRecording **{}**, edition **{}**. Measured interval **[{start}, {end}) s** at **{} Hz**.\n\nRecording SHA-256 `{}`. Selected sample SHA-256 `{}`.\n\n",
            sanitized(&signal.dataset.artifact_id),
            signal.dataset.version,
            signal.sampling_hz,
            signal.dataset.sha256,
            signal.selected_samples_sha256,
        ));
        if let Some(split) = signal.half_split_frame {
            let [first, end] = signal.frame_range;
            summary.push_str(&format!(
                "The early segment contains recording frames [{first}, {split}) and the late segment contains frames [{split}, {end}).\n\n"
            ));
        } else {
            summary
                .push_str("An early-to-late contrast requires at least two selected frames.\n\n");
        }
        for (index, row) in signal.rows.iter().enumerate() {
            summary.push_str(&format!(
                "- **{}** RMS **{} {}** over {} samples.",
                sanitized(&row.channel),
                row.rms,
                sanitized(&row.unit),
                row.samples,
            ));
            if reproduced == Some(true) {
                metrics.insert(format!("signal.channel_{index}.rms"), row.rms);
            }
            if let (Some(early), Some(late)) = (row.early_rms, row.late_rms) {
                let unit = sanitized(&row.unit);
                summary.push_str(&format!(
                    " Early RMS {early} {unit}. Late RMS {late} {unit}. Late minus early {:+} {unit}.",
                    late - early
                ));
                if reproduced == Some(true) {
                    metrics.insert(format!("signal.channel_{index}.early_rms"), early);
                    metrics.insert(format!("signal.channel_{index}.late_rms"), late);
                }
            }
            summary.push('\n');
        }
        let verification_summary = match reproduced {
            Some(true) => "Replay of the exact recording edition reproduced the selected sample digest and RMS.",
            Some(false) => "Replay of the exact recording edition did not reproduce the result.",
            None => "Replay verification is unavailable.",
        };
        summary.push_str(&format!(
            "\n{verification_summary}\n\nClassification unavailable. {CLASSIFICATION_REASON}\n\n"
        ));
        files.extend([
            File::json("signal_rms.json", signal)?,
            File::json("verification_report.json", &verification)?,
        ]);
        edges.extend([
            ("signal_rms.json".into(), "verification_report.json".into()),
            ("signal_rms.json".into(), "manuscript.md".into()),
            ("verification_report.json".into(), "manuscript.md".into()),
        ]);
        (
            "RMS was calculated separately for each selected channel as the square root of the mean of squared samples. The calculation used authenticated samples from the pinned recording edition. For intervals with at least two frames, the calculation also measured two nonoverlapping segments, with the first floor(n/2) frames assigned to the early segment and the remainder to the late segment.",
            "The early-to-late difference describes recorded signal amplitude in the selected channels. The recording has no annotations to associate that difference with a particular action or ground-truth muscle state. Classification and clinical performance remain unevaluated.",
            "Athena local Rust signal RMS",
        )
    } else {
        (
            "A preregistered synthetic classification benchmark separated training and test groups. Protocol, seed and prediction-level results are provided with each completed experiment.",
            "These results describe the implemented synthetic generator. Performance in real participants, sensors, environments or clinical deployments remains unmeasured.",
            "Athena local Python notebook kernel",
        )
    };
    for design in study
        .tasks
        .iter()
        .filter(|t| signal.is_none() && t.stage == Stage::Design)
    {
        let attempt = design.attempt;
        let protocol: Protocol =
            serde_json::from_value(design.output.clone()).map_err(|_| failed())?;
        seeds.insert(format!("experiment_{attempt}"), u64::from(protocol.seed));
        let output = |stage| {
            study
                .tasks
                .iter()
                .find(|t| t.stage == stage && t.attempt == attempt)
                .map(|t| &t.output)
        };
        let name = |file: &str| {
            if attempt == 1 {
                file.to_owned()
            } else {
                format!("replication-{attempt}-{file}")
            }
        };
        let protocol_name = name("experiment_protocol.json");
        let baseline_name = name("baseline.json");
        let proposed_name = name("proposed.json");
        let verification_name = name("verification_report.json");
        let mut notebook = File::json(
            name("research_notebook.ipynb"),
            &super::experiment::notebook(&protocol),
        )?;
        notebook.kind = EntryKind::Notebook;
        files.extend([
            File::json(name("hypothesis.json"), &json!({"model_proposal":protocol.hypothesis,"hypothesis":protocol.operational_hypothesis(),"minimum_improvement":protocol.minimum_improvement}))?,
            File::json(&protocol_name, &protocol)?,
            notebook,
        ]);
        summary.push_str(&format!(
            "### Experiment {attempt}\n\nModel-authored hypothesis: {}\n\nPreregistered synthetic comparison: {}\n\n",
            sanitized(&protocol.hypothesis), protocol.operational_hypothesis()
        ));
        if let Some(baseline) = output(Stage::Baseline) {
            files.push(File::json(&baseline_name, baseline)?);
            edges.push((protocol_name.clone(), baseline_name.clone()));
        }
        if let Some(proposed) = output(Stage::Proposed) {
            files.push(File::json(&proposed_name, proposed)?);
            edges.push((protocol_name.clone(), proposed_name.clone()));
        }
        if let (Some(baseline), Some(proposed)) = (output(Stage::Baseline), output(Stage::Proposed))
        {
            if let (Ok(baseline), Ok(proposed)) = (
                serde_json::from_value::<Experiment>(baseline.clone()),
                serde_json::from_value::<Experiment>(proposed.clone()),
            ) {
                files.push(File::text(
                    &name("experiment_results.csv"),
                    "text/csv",
                    super::experiment::csv(&baseline, &proposed),
                ));
            }
        }
        if let Some(verification) = output(Stage::Verify) {
            files.push(File::json(&verification_name, verification)?);
            edges.extend([
                (baseline_name, verification_name.clone()),
                (proposed_name, verification_name.clone()),
                (verification_name, "manuscript.md".into()),
            ]);
            match serde_json::from_value::<Verification>(verification.clone()) {
                Ok(v) => {
                    let outcome = match (v.reproduced, v.supported) {
                        (true, true) => "Fresh-kernel replay reproduced the results. The difference met the numeric threshold.",
                        (true, false) => "Fresh-kernel replay reproduced the results. The difference fell short of the numeric threshold.",
                        (false, _) => "Fresh-kernel replay differed from the original results. Threshold status is unverified.",
                    };
                    summary.push_str(&format!(
                        "In the synthetic classifier comparison, replay balanced accuracy was {:.4} for baseline and {:.4} for the proposed method (difference {:+.4}, preregistered threshold {:.4}). {outcome}\n\n",
                        v.baseline_balanced_accuracy, v.proposed_balanced_accuracy, v.improvement, v.minimum_improvement,
                    ));
                    if v.reproduced {
                        metrics.insert(
                            format!("experiment_{attempt}.baseline_balanced_accuracy"),
                            v.baseline_balanced_accuracy,
                        );
                        metrics.insert(
                            format!("experiment_{attempt}.proposed_balanced_accuracy"),
                            v.proposed_balanced_accuracy,
                        );
                    }
                }
                Err(_) => {
                    let reason = verification
                        .pointer("/failure/message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown failure");
                    summary.push_str(&format!(
                        "Verification unavailable. {}\n\n",
                        sanitized(reason)
                    ));
                }
            }
        }
    }
    let mut manuscript = File::text("manuscript.md", "text/markdown", format!(
        "# {}\n\n## Research question\n\n{}\n\n{}\n\n## Methods\n\n{methods}\n\n## Results\n\n{summary}## Scope\n\n{scope} The literature assessment is limited to the retrieved records and accessible text. See the literature review, research gap assessment and bibliography for source links and access levels.\n",
        sanitized(&selected.title), sanitized(&selected.question), sanitized(&study.goal)
    ));
    manuscript.kind = EntryKind::Manuscript;
    files.push(manuscript);

    let names: Vec<_> = files
        .iter()
        .map(|f| format!("{prefix}-{}", f.path))
        .collect();
    let publications: Vec<_> = files
        .iter()
        .zip(&names)
        .map(|(file, name)| Publication {
            name,
            media_type: file.media,
            bytes: &file.bytes,
        })
        .collect();
    let mut payloads = BTreeMap::new();
    for file in &files {
        check()?;
        payloads.insert(file.path.clone(), file.bytes.clone());
    }
    let target = path
        .path()
        .canonicalize()
        .map_err(|_| failed())?
        .join("project.athena");
    let seal = |receipts: &[Receipt]| {
        check()?;
        let mut entries = BTreeMap::new();
        for (file, receipt) in files.iter().zip(receipts) {
            entries.insert(
                file.path.clone(),
                BundleEntry {
                    artifact: ArtifactRef {
                        project_id: receipt.project.clone(),
                        artifact_id: receipt.name.clone(),
                        version: receipt.version,
                        sha256: receipt.sha256.clone(),
                        media_type: receipt.media_type.clone(),
                        size_bytes: receipt.size as u64,
                        verification_level: VerificationLevel::IntegrityVerified,
                    },
                    recorded_at: created.clone(),
                    kind: file.kind.clone(),
                },
            );
        }
        let node = |name: &str| -> Option<ProvenanceRef> {
            let artifact = &entries.get(name)?.artifact;
            Some(ProvenanceRef {
                source_kind: "publication".into(),
                source_id: artifact.artifact_id.clone(),
                project_id: artifact.project_id.clone(),
                digest: Some(artifact.sha256.clone()),
                tool_version: None,
                seed: None,
                recorded_at: Some(created.clone()),
            })
        };
        let mut provenance: Vec<_> = edges
            .iter()
            .filter_map(|(from, to)| {
                Some(ProvenanceEdge {
                    from: node(from)?,
                    to: node(to)?,
                })
            })
            .collect();
        let artifact_digests = entries.values().map(|e| e.artifact.clone()).collect();
        let mut dataset_digests = vec![];
        let mut parameters = BTreeMap::new();
        if let Some(signal) = &signal {
            let dataset = &signal.dataset;
            let result = node("signal_rms.json").ok_or_else(failed)?;
            provenance.push(ProvenanceEdge {
                from: ProvenanceRef {
                    source_kind: "dataset".into(),
                    source_id: format!("{}@{}", dataset.artifact_id, dataset.version),
                    project_id: dataset.project_id.clone(),
                    digest: Some(dataset.sha256.clone()),
                    tool_version: Some(TOOL_VERSION.into()),
                    seed: None,
                    recorded_at: None,
                },
                to: result,
            });
            dataset_digests.push(dataset.clone());
            entries.insert(
                "datasets/signal-source.f32".into(),
                BundleEntry {
                    artifact: dataset.clone(),
                    recorded_at: created.clone(),
                    kind: EntryKind::Dataset {
                        license: "Rights unspecified for the locally supplied recording".into(),
                        policy: DatasetInclusionPolicy::NonRedistributableDigestRef {
                            acquisition: "Use the original local recording that matches the registered dataset ID, edition and SHA-256 in this bundle.".into(),
                        },
                    },
                },
            );
            parameters.insert(
                "signal_interval".into(),
                json!({
                    "range_seconds": signal.range_seconds,
                    "frame_range": signal.frame_range,
                    "half_split_frame": signal.half_split_frame,
                    "sampling_hz": signal.sampling_hz,
                    "modality": signal.modality,
                    "selected_samples_sha256": signal.selected_samples_sha256,
                    "channels": signal.rows.iter().map(|row| {
                        json!({"channel":row.channel,"unit":row.unit,"samples":row.samples})
                    }).collect::<Vec<_>>(),
                }),
            );
        }
        let manifest = BundleManifest {
            reproduction: ReproductionManifest {
                schema_version: 1,
                bundle_id: prefix.clone(),
                project_id: study.project().into(),
                created_at: created,
                dataset_digests,
                artifact_digests,
                execution_receipts: vec![],
                environment_spec: BTreeMap::from([("runtime".into(), runtime.into())]),
                includes_secrets: false,
            },
            project_metadata: BTreeMap::new(),
            kernels: vec![],
            packages: BTreeMap::new(),
            seeds,
            parameters,
            expected_metrics: metrics,
            receipts: vec![],
            provenance,
            entries,
        };
        BundleSnapshot { manifest, payloads }
            .export(&target)
            .map_err(|_| failed())?;
        athena_storage::research_bundle::read_bounded(&target, MAX_PUBLICATION_BYTES as u64)
            .map_err(|_| failed())
    };
    store.publish_sealed_bundle(
        study.project(),
        &publications,
        &format!("{prefix}-project.athena"),
        seal,
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autonomous::study::{
        literature::Candidate,
        state::{Limits, Task},
    };
    use athena_storage::research_bundle::preview_bundle;
    use std::{fs, time::Duration};

    #[test]
    fn failed_seal_rolls_back_and_retry_pins_exact_editions() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let store = DesktopStore::open(&root.join("workspace/native.db"), None).unwrap();
        store.create_project("project", "Study").unwrap();
        store.create_session("project", "session", "Study").unwrap();
        let mut study = Study::create(
            &store,
            "project",
            "session",
            "Synthetic comparison",
            "ollama",
            "test-model",
            Limits::default(),
        )
        .unwrap();
        study.tasks.push(Task {
            stage: Stage::Design,
            attempt: 1,
            output: json!({"hypothesis":"The classifier will generalize to real sensors.","dataset":"signal","seed":7,"groups":8,"samples_per_group":8,"minimum_improvement":0.1}),
            artifacts: vec![],
        });
        let metric = |accuracy| json!({"balanced_accuracy":accuracy,"class_count":[8,8],"class_correct":[4,4],"class_recall":[accuracy,accuracy]});
        study.tasks.push(Task {
            stage: Stage::Verify,
            attempt: 1,
            output: json!({"reproduced": true, "supported": true, "baseline_balanced_accuracy": 0.5,
                "proposed_balanced_accuracy": 0.75, "improvement": 0.25, "minimum_improvement": 0.1,
                "baseline_recount": metric(0.5), "proposed_recount": metric(0.75), "replay_python_version": "3.12"}),
            artifacts: vec![],
        });
        let discovery = Discovery {
            receipts: vec![],
            records: vec![],
            searches: vec![],
        };
        let mut review = Review {
            candidates: vec![Candidate {
                id: "signal".into(),
                title: "Test fixture with a password marker".into(),
                question: "Does averaging help?".into(),
                gap: "No comparison available.".into(),
                feasibility: "Synthetic data.".into(),
                evidence_ids: vec![],
            }],
            selected: "signal".into(),
            claims: vec![],
        };
        let manuscript_name = format!("{}-manuscript.md", docs_prefix(&study));
        store
            .publish(
                "project",
                &manuscript_name,
                "text/markdown",
                None,
                b"Old draft",
            )
            .unwrap();
        let original = store.publications_page("project", None).unwrap().editions;
        let cancel = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        assert_eq!(
            publish(&store, &study, &discovery, &review, &cancel, Instant::now())
                .unwrap_err()
                .code,
            "timeout"
        );
        assert_eq!(
            publish(&store, &study, &discovery, &review, &cancel, deadline)
                .unwrap_err()
                .code,
            "research_bundle"
        );
        assert_eq!(
            store.publications_page("project", None).unwrap().editions,
            original
        );

        review.candidates[0].title = "Synthetic signal comparison".into();
        let mut receipts = publish(&store, &study, &discovery, &review, &cancel, deadline).unwrap();
        let archive = receipts.pop().unwrap();
        let (_, bytes) = store
            .publication("project", &archive.name, archive.version)
            .unwrap();
        let archive_path = root.join("project.athena");
        fs::write(&archive_path, bytes).unwrap();
        let preview = preview_bundle(&archive_path).unwrap();
        assert_eq!(preview.manifest.entries.len(), receipts.len());
        for edition in receipts {
            let entry = preview
                .manifest
                .entries
                .values()
                .find(|entry| entry.artifact.artifact_id == edition.name)
                .unwrap();
            assert_eq!(entry.artifact.version, edition.version);
            assert_eq!(entry.artifact.sha256, edition.sha256);
        }
        let manuscript = &preview.manifest.entries["manuscript.md"].artifact;
        assert_eq!(manuscript.version, 2);
        let (_, bytes) = store
            .publication("project", &manuscript_name, manuscript.version)
            .unwrap();
        let manuscript = String::from_utf8(bytes).unwrap();
        assert!(manuscript.contains(
            "Model-authored hypothesis: The classifier will generalize to real sensors."
        ));
        assert!(manuscript.contains("The difference met the numeric threshold."));
    }
}
