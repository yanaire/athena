//! Authenticated local RMS of a registered recording interval.
use super::{cancelled, error, Result};
use athena_core::{
    surface::VerificationLevel,
    v040::{ArtifactRef, SelectionContext},
};
use athena_runtime::CancellationToken;
use athena_storage::{blob_store::CHUNK_BYTES, DatasetFormat, ScientificBlobStore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{ops::Range, time::Instant};

pub(super) const TOOL_VERSION: &str = "athena.signal_rms.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    UnavailableNoGroundTruthLabels,
}

pub const CLASSIFICATION_REASON: &str =
    "No ground-truth class labels are attached to this recording edition.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RmsRow {
    pub channel: String,
    pub unit: String,
    pub samples: u64,
    pub rms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub early_rms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_rms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalResult {
    pub dataset: ArtifactRef,
    pub modality: String,
    pub sampling_hz: f64,
    pub range_seconds: [f64; 2],
    pub frame_range: [u64; 2],
    /// First late-half frame. Present when there are at least two selected frames.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub half_split_frame: Option<u64>,
    /// Hash of little-endian Float32 samples in frame order and selected channel order.
    pub selected_samples_sha256: String,
    pub rows: Vec<RmsRow>,
    pub classification: Classification,
}

impl SignalResult {
    pub fn matches_replay(&self, replay: &Self) -> bool {
        self.dataset == replay.dataset
            && self.modality == replay.modality
            && close(self.sampling_hz, replay.sampling_hz)
            && self
                .range_seconds
                .iter()
                .zip(replay.range_seconds)
                .all(|(&previous, current)| close(previous, current))
            && self.frame_range == replay.frame_range
            && self.half_split_frame == replay.half_split_frame
            && self.selected_samples_sha256 == replay.selected_samples_sha256
            && self.classification == replay.classification
            && self.rows.len() == replay.rows.len()
            && self.rows.iter().zip(&replay.rows).all(|(a, b)| {
                a.channel == b.channel
                    && a.unit == b.unit
                    && a.samples == b.samples
                    && close(a.rms, b.rms)
                    && close_optional(a.early_rms, b.early_rms)
                    && close_optional(a.late_rms, b.late_rms)
            })
    }

    pub(super) fn matches_selection(&self, selection: &SelectionContext) -> bool {
        self.dataset.project_id == selection.project_id
            && self.dataset.artifact_id == selection.artifact_id
            && self.dataset.version == selection.artifact_version
            && self.dataset.sha256 == selection.sha256
            && selection.range.is_some_and(|range| {
                close(self.range_seconds[0], range[0]) && close(self.range_seconds[1], range[1])
            })
            && self
                .rows
                .iter()
                .map(|row| &row.channel)
                .eq(&selection.channels)
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
}

fn close_optional(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => close(a, b),
        (None, None) => true,
        _ => false,
    }
}

pub struct SignalPlan {
    dataset: ArtifactRef,
    modality: String,
    sampling_hz: f64,
    range: [f64; 2],
    frames: Range<u64>,
    channel_count: usize,
    channels: Vec<String>,
    selected: Vec<usize>,
    unit: String,
}

fn invalid_selection() -> athena_core::EngineError {
    error(
        "invalid_rms_selection",
        "Open a registered signal edition and select its recorded channels and time range.",
    )
}

pub(super) fn validate_selection(project: &str, selection: &SelectionContext) -> Result<()> {
    selection.validate()?;
    if selection.project_id != project {
        return Err(error(
            "cross_project_reference",
            "The recording selection belongs to a different project.",
        ));
    }
    if selection.source_kind != "signal_interval"
        || !(1..=64).contains(&selection.channels.len())
        || selection.channels.iter().enumerate().any(|(index, name)| {
            name.chars().count() > 128 || selection.channels[..index].contains(name)
        })
        || !matches!(selection.range, Some([start, end]) if start >= 0. && start < end)
    {
        return Err(invalid_selection());
    }
    if selection
        .provenance
        .digest
        .as_ref()
        .is_some_and(|digest| digest != &selection.sha256)
    {
        return Err(error(
            "signal_edition_changed",
            "The provenance digest does not match the selected recording edition.",
        ));
    }
    Ok(())
}

pub fn resolve(
    blobs: &ScientificBlobStore,
    project: &str,
    selection: &SelectionContext,
) -> Result<SignalPlan> {
    validate_selection(project, selection)?;
    let version = i64::try_from(selection.artifact_version).map_err(|_| invalid_selection())?;
    let entry = blobs
        .registry()
        .get(project, &selection.artifact_id, version)
        .map_err(|_| {
            error(
                "signal_edition_unavailable",
                "The exact recording edition is unavailable in this project.",
            )
        })?;
    if entry.blob.sha256 != selection.sha256 {
        return Err(error(
            "signal_edition_changed",
            "The supplied digest does not match the selected recording edition.",
        ));
    }
    let Some(DatasetFormat::Signal {
        modality,
        sampling_hz,
        channels,
        unit,
        ..
    }) = entry.format
    else {
        return Err(invalid_selection());
    };
    let unit = unit.ok_or_else(|| {
        error(
            "signal_unit_required",
            "Register a recording edition with its known sample unit before calculating RMS.",
        )
    })?;
    let selected = selection
        .channels
        .iter()
        .map(|name| {
            channels
                .iter()
                .position(|label| label == name)
                .ok_or_else(|| {
                    error(
                        "invalid_rms_channel",
                        "Choose a channel recorded in this edition.",
                    )
                })
        })
        .collect::<Result<Vec<_>>>()?;
    let channel_count = channels.len();
    let range = selection.range.ok_or_else(invalid_selection)?;
    let frames = sample_range(
        entry.blob.size_bytes / (4 * channel_count as u64),
        sampling_hz,
        range,
    )?;
    Ok(SignalPlan {
        dataset: ArtifactRef {
            project_id: entry.blob.project_id,
            artifact_id: entry.dataset_id,
            version: selection.artifact_version,
            sha256: entry.blob.sha256,
            media_type: entry.blob.media_type,
            size_bytes: entry.blob.size_bytes,
            verification_level: VerificationLevel::Published,
        },
        modality,
        sampling_hz,
        range,
        frames,
        channel_count,
        channels: selection.channels.clone(),
        selected,
        unit,
    })
}

impl SignalPlan {
    pub fn compute(
        &self,
        blobs: &ScientificBlobStore,
        cancel: &CancellationToken,
        deadline: Instant,
    ) -> Result<SignalResult> {
        let metrics = measure_window(
            blobs,
            &self.dataset.project_id,
            &self.dataset.sha256,
            self.channel_count,
            self.frames.clone(),
            &self.selected,
            || {
                if cancel.is_cancelled() {
                    return Err(cancelled());
                }
                if Instant::now() >= deadline {
                    return Err(error("timeout", "The research time limit was reached."));
                }
                Ok(())
            },
        )?;
        let samples = self.frames.end - self.frames.start;
        let half_rms = metrics.half_rms.as_deref();
        Ok(SignalResult {
            dataset: self.dataset.clone(),
            modality: self.modality.clone(),
            sampling_hz: self.sampling_hz,
            range_seconds: self.range,
            frame_range: [self.frames.start, self.frames.end],
            half_split_frame: half_rms.map(|_| self.frames.start + samples / 2),
            selected_samples_sha256: metrics.selected_samples_sha256,
            rows: self
                .channels
                .iter()
                .zip(metrics.rms)
                .enumerate()
                .map(|(index, (channel, rms))| RmsRow {
                    channel: channel.clone(),
                    unit: self.unit.clone(),
                    samples,
                    rms,
                    early_rms: half_rms.map(|halves| halves[index][0]),
                    late_rms: half_rms.map(|halves| halves[index][1]),
                })
                .collect(),
            classification: Classification::UnavailableNoGroundTruthLabels,
        })
    }
}

pub fn sample_range(frame_count: u64, sampling_hz: f64, range: [f64; 2]) -> Result<Range<u64>> {
    let invalid = || {
        error(
            "invalid_rms_range",
            "Choose a time range within the recording that contains at least one sample.",
        )
    };
    let [start, end] = range;
    if !sampling_hz.is_finite()
        || sampling_hz <= 0.
        || !start.is_finite()
        || !end.is_finite()
        || start < 0.
        || start >= end
        || end > frame_count as f64 / sampling_hz
    {
        return Err(invalid());
    }
    // Compare time coordinates directly to avoid rounding a sample across an interval boundary.
    let first_at_or_after = |time| {
        let (mut lo, mut hi) = (0, frame_count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if mid as f64 / sampling_hz < time {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let frames = first_at_or_after(start)..first_at_or_after(end);
    if frames.is_empty() {
        return Err(invalid());
    }
    Ok(frames)
}

pub struct WindowMetrics {
    pub rms: Vec<f64>,
    half_rms: Option<Vec<[f64; 2]>>,
    pub selected_samples_sha256: String,
}

pub fn measure_window(
    blobs: &ScientificBlobStore,
    project: &str,
    sha256: &str,
    channel_count: usize,
    frames: Range<u64>,
    selected: &[usize],
    check: impl Fn() -> Result<()>,
) -> Result<WindowMetrics> {
    if !(1..=64).contains(&channel_count)
        || selected.is_empty()
        || selected.iter().any(|&index| index >= channel_count)
        || frames.is_empty()
    {
        return Err(invalid_selection());
    }
    let stride = 4 * channel_count;
    if frames.end.checked_mul(stride as u64).is_none() {
        return Err(invalid_selection());
    }
    let batch_frames = (CHUNK_BYTES / stride) as u64;
    let mut digest = Sha256::new();
    let mut squares = vec![0_f64; selected.len()];
    let mut halves = [squares.clone(), squares.clone()];
    let samples = frames.end - frames.start;
    let early_samples = samples / 2;
    let split_frame = frames.start + early_samples;
    let mut frame = frames.start;
    while frame < frames.end {
        check()?;
        let count = (frames.end - frame).min(batch_frames);
        let bytes = blobs.read_range(
            project,
            sha256,
            frame * stride as u64,
            count as usize * stride,
        )?;
        for (offset, bytes) in bytes.chunks_exact(stride).enumerate() {
            let half = usize::from(frame + offset as u64 >= split_frame);
            for ((&index, sum), half_sum) in
                selected.iter().zip(&mut squares).zip(&mut halves[half])
            {
                let start = index * 4;
                let encoded: [u8; 4] = bytes[start..start + 4].try_into().expect("frame stride");
                let sample = f32::from_le_bytes(encoded) as f64;
                if !sample.is_finite() {
                    return Err(error(
                        "nonfinite_signal_sample",
                        "A selected channel contains a non-finite sample in the requested interval.",
                    ));
                }
                digest.update(encoded);
                let square = sample * sample;
                *sum += square;
                *half_sum += square;
            }
        }
        frame += count;
    }
    check()?;
    let half_rms = (samples >= 2).then(|| {
        let [early, late] = halves;
        early
            .into_iter()
            .zip(late)
            .map(|(early, late)| {
                [
                    (early / early_samples as f64).sqrt(),
                    (late / (samples - early_samples) as f64).sqrt(),
                ]
            })
            .collect()
    });
    Ok(WindowMetrics {
        rms: squares
            .into_iter()
            .map(|sum| (sum / samples as f64).sqrt())
            .collect(),
        half_rms,
        selected_samples_sha256: format!("{:x}", digest.finalize()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autonomous::study::{
        literature::{Candidate, Discovery, Review},
        report,
        state::{Limits, Stage, Study, Task},
    };
    use athena_core::v040::ProvenanceRef;
    use athena_storage::{research_bundle::preview_bundle, DatasetEntry, DesktopStore, StoreQuota};
    use serde_json::json;
    use std::{fs, sync::atomic::AtomicBool, time::Duration};

    fn register(blobs: &ScientificBlobStore, frames: &[[f32; 2]]) -> DatasetEntry {
        let bytes: Vec<_> = frames
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        let blob = blobs
            .import(
                "project",
                "application/octet-stream",
                bytes.as_slice(),
                &AtomicBool::new(false),
            )
            .unwrap();
        blobs
            .registry()
            .register_with_format(
                "project",
                "recording",
                &blob.sha256,
                Some(DatasetFormat::Signal {
                    modality: "EMG".into(),
                    sampling_hz: 2.0,
                    channels: vec!["L".into(), "R".into()],
                    unit: Some("mV".into()),
                    file_name: None,
                }),
            )
            .unwrap()
    }

    fn selection(entry: &DatasetEntry) -> SelectionContext {
        SelectionContext {
            project_id: "project".into(),
            artifact_id: "recording".into(),
            artifact_version: entry.version as u64,
            sha256: entry.blob.sha256.clone(),
            source_kind: "signal_interval".into(),
            range: Some([0.5, 1.5]),
            channels: vec!["R".into(), "L".into()],
            slice: None,
            passage: None,
            graph_node_id: None,
            manuscript_section: None,
            provenance: ProvenanceRef {
                source_kind: "biomedical_signal".into(),
                source_id: "recording".into(),
                project_id: "project".into(),
                digest: None,
                tool_version: None,
                seed: None,
                recorded_at: None,
            },
        }
    }

    #[test]
    fn selected_edition_survives_replacement_and_exports_digest_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let blobs = ScientificBlobStore::open(&root.join("blobs"), StoreQuota::default()).unwrap();
        let store = DesktopStore::open(&root.join("workspace/native.db"), None).unwrap();
        store.create_project("project", "Study").unwrap();
        store.create_session("project", "session", "Study").unwrap();
        let edition = register(&blobs, &[[20., 30.], [3., -7.], [-4., 7.], [90., 90.]]);
        let selection = selection(&edition);
        Study::create_with_selection(
            &store,
            "project",
            "session",
            "Calculate RMS",
            "ollama",
            "test",
            Limits::default(),
            Some(selection.clone()),
        )
        .unwrap();
        let replacement = register(&blobs, &[[1000., 2000.]; 4]);
        assert_eq!(replacement.version, 2);
        let mut study = Study::load(&store, "project", "session").unwrap().unwrap();
        assert_eq!(study.selection(), Some(&selection));
        let cancel = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let plan = resolve(&blobs, "project", &selection).unwrap();
        let signal = plan.compute(&blobs, &cancel, deadline).unwrap();
        assert_eq!(signal.dataset.version, 1);
        assert_eq!(signal.frame_range, [1, 3]);
        assert_eq!(signal.half_split_frame, Some(2));
        assert_eq!(signal.rows[0].channel, "R");
        assert_eq!(signal.rows[0].unit, "mV");
        assert_eq!(signal.rows[0].samples, 2);
        assert_eq!(signal.rows[0].rms, 7.0);
        assert_eq!(signal.rows[1].rms, 12.5_f64.sqrt());
        assert_eq!(signal.rows[1].early_rms, Some(3.0));
        assert_eq!(signal.rows[1].late_rms, Some(4.0));
        assert_eq!(
            signal.classification,
            Classification::UnavailableNoGroundTruthLabels
        );
        let sample_bytes: Vec<u8> = [-7_f32, 3., 7., -4.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        assert_eq!(
            signal.selected_samples_sha256,
            format!("{:x}", Sha256::digest(sample_bytes))
        );
        let replay = resolve(&blobs, "project", &selection)
            .unwrap()
            .compute(&blobs, &cancel, deadline)
            .unwrap();
        let mut altered = replay.clone();
        altered.rows[1].late_rms = Some(5.0);
        assert!(!signal.matches_replay(&altered));
        for (stage, output) in [
            (Stage::Baseline, json!(signal)),
            (
                Stage::Verify,
                json!({"reproduced":true,"method":"exact_edition_replay","signal":replay}),
            ),
        ] {
            study.tasks.push(Task {
                stage,
                attempt: 1,
                output,
                artifacts: vec![],
            });
        }
        let discovery = Discovery {
            receipts: vec![],
            records: vec![],
            searches: vec![],
        };
        let review = Review {
            candidates: vec![Candidate {
                id: "signal".into(),
                title: "Signal amplitude".into(),
                question: "What is the measured RMS?".into(),
                gap: "The interval was unmeasured.".into(),
                feasibility: "Registered recording.".into(),
                evidence_ids: vec![],
            }],
            selected: "signal".into(),
            claims: vec![],
        };
        let receipts = report::publish(
            &store,
            &study,
            &discovery,
            &review,
            None,
            &cancel,
            tokio::time::Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        let archive = receipts.last().unwrap();
        let (_, bytes) = store
            .publication("project", &archive.name, archive.version)
            .unwrap();
        let archive_path = root.join("project.athena");
        fs::write(&archive_path, bytes).unwrap();
        let preview = preview_bundle(&archive_path).unwrap();
        let manifest = preview.manifest;
        assert_eq!(manifest.reproduction.dataset_digests, [signal.dataset]);
        assert_eq!(
            manifest.parameters["signal_interval"]["range_seconds"],
            json!([0.5, 1.5])
        );
        assert_eq!(
            manifest.parameters["signal_interval"]["channels"][0]["unit"],
            "mV"
        );
        assert_eq!(manifest.expected_metrics["signal.channel_0.rms"], 7.0);
        assert_eq!(manifest.expected_metrics["signal.channel_1.early_rms"], 3.0);
        assert_eq!(manifest.expected_metrics["signal.channel_1.late_rms"], 4.0);
        assert_eq!(
            manifest.parameters["signal_interval"]["half_split_frame"],
            2
        );
        assert!(!manifest.entries.contains_key("research_notebook.ipynb"));
        assert_eq!(preview.embedded_count + 1, manifest.entries.len());
        let manuscript = &manifest.entries["manuscript.md"].artifact;
        let (_, body) = store
            .publication("project", &manuscript.artifact_id, manuscript.version)
            .unwrap();
        let body = String::from_utf8(body).unwrap();
        assert!(body.contains("**R** RMS **7 mV** over 2 samples."));
        assert!(body.contains("Early RMS 3 mV. Late RMS 4 mV. Late minus early +1 mV."));
        assert!(body.contains(CLASSIFICATION_REASON));
    }

    #[test]
    fn split_uses_each_frame_once_and_is_unavailable_for_one_frame() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap().join("blobs");
        let blobs = ScientificBlobStore::open(&root, StoreQuota::default()).unwrap();
        let edition = register(&blobs, &[[20., 30.], [3., -7.], [-4., 7.], [12., 19.]]);
        let mut selection = selection(&edition);
        let cancel = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        selection.range = Some([0.5, 2.0]);
        let odd = resolve(&blobs, "project", &selection)
            .unwrap()
            .compute(&blobs, &cancel, deadline)
            .unwrap();
        assert_eq!(odd.frame_range, [1, 4]);
        assert_eq!(odd.half_split_frame, Some(2));
        assert_eq!(odd.rows[1].early_rms, Some(3.0));
        assert_eq!(odd.rows[1].late_rms, Some(80.0_f64.sqrt()));

        selection.range = Some([0.5, 1.0]);
        let one = resolve(&blobs, "project", &selection)
            .unwrap()
            .compute(&blobs, &cancel, deadline)
            .unwrap();
        assert_eq!(one.rows[1].rms, 3.0);
        assert!(one.half_split_frame.is_none());
        assert!(one.rows[1].early_rms.is_none());
        assert!(one.rows[1].late_rms.is_none());
    }

    #[test]
    fn rejects_wrong_unavailable_and_tampered_editions() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap().join("blobs");
        let blobs = ScientificBlobStore::open(&root, StoreQuota::default()).unwrap();
        let edition = register(&blobs, &[[20., 30.], [3., -7.], [-4., 7.], [90., 90.]]);
        let mut wrong = selection(&edition);
        wrong.sha256 = "0".repeat(64);
        assert_eq!(
            resolve(&blobs, "project", &wrong).err().unwrap().code,
            "signal_edition_changed"
        );
        let mut stale = selection(&edition);
        stale.artifact_version += 1;
        assert_eq!(
            resolve(&blobs, "project", &stale).err().unwrap().code,
            "signal_edition_unavailable"
        );
        let plan = resolve(&blobs, "project", &selection(&edition)).unwrap();
        let payload = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(&edition.blob.sha256)
            })
            .unwrap();
        fs::write(payload, vec![0; edition.blob.size_bytes as usize]).unwrap();
        let cancel = CancellationToken::new();
        assert_eq!(
            plan.compute(&blobs, &cancel, Instant::now() + Duration::from_secs(5))
                .unwrap_err()
                .code,
            "blob_integrity"
        );
    }
}
