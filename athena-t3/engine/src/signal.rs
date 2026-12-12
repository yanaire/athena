//! Local RMS on a bounded, uniformly sampled table. There is no path or URL
//! input. The native registry retains private source editions and the results
//! shelf receives only aggregate measurements.
use athena_core::{surface::VerificationLevel, v040::ArtifactRef, EngineError};
use athena_research::autonomous::study::{
    cancelled,
    signal::{measure_window, Classification, RmsRow, SignalResult, CLASSIFICATION_REASON},
};
use athena_runtime::CancellationToken;
use athena_storage::{
    publication::{Publication, Receipt},
    DatasetFormat, DesktopStore, ScientificBlobStore, StoreQuota,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fmt::Write, sync::atomic::AtomicBool};

type Result<T> = std::result::Result<T, EngineError>;
const MAX_CSV: usize = athena_tooling::csv::MAX_INPUT;
const MAX_COLUMNS: usize = 16;
pub(super) const MEASUREMENTS: &str = "signal_rms.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    csv: String,
    channels: Vec<String>,
    sampling_hz: f64,
    unit: String,
}

struct Recording {
    input: Input,
    samples: Vec<u8>,
    frames: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Analysis {
    pub source: ArtifactRef,
    pub signal: SignalResult,
    classification_reason: String,
    scope: String,
}

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_signal", message)
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn check(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    Ok(())
}

fn parse(input: &Value) -> Result<Recording> {
    let input: Input = serde_json::from_value(input.clone())
        .map_err(|_| invalid("Supply only csv, channels, samplingHz and unit."))?;
    if input.csv.is_empty() || input.csv.len() > MAX_CSV || input.csv.contains('"') {
        return Err(invalid(
            "Use at most 1 MiB of unquoted numeric CSV with a header.",
        ));
    }
    if input.unit.is_empty()
        || input.unit.chars().count() > 32
        || input.unit.trim() != input.unit
        || !input
            .unit
            .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '%' | '°'))
        || !input
            .unit
            .chars()
            .all(|c| c.is_alphanumeric() || " %°/·^.-".contains(c))
        || input.unit.contains("..")
        || input.unit.contains("//")
    {
        return Err(invalid("Supply a known shared unit, such as mV or m/s²."));
    }
    if !input.sampling_hz.is_finite() || input.sampling_hz <= 0. {
        return Err(invalid(
            "Provide the known positive sampling frequency in Hz.",
        ));
    }
    let mut lines = input.csv.trim_start_matches('\u{feff}').lines();
    let header = lines
        .next()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .collect::<Vec<_>>();
    if header.len() > MAX_COLUMNS
        || header.iter().collect::<BTreeSet<_>>().len() != header.len()
        || header.iter().any(|s| {
            s.chars().count() > 64
                || !s.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                || !s
                    .chars()
                    .all(|c| c.is_alphanumeric() || " _.-()".contains(c))
        })
    {
        return Err(invalid(
            "Use 1–16 distinct plain column labels of up to 64 characters.",
        ));
    }
    if input.channels.is_empty()
        || input.channels.len() > header.len()
        || input.channels.iter().collect::<BTreeSet<_>>().len() != input.channels.len()
    {
        return Err(invalid(
            "Select one or more distinct columns by their exact names.",
        ));
    }
    let selected = input
        .channels
        .iter()
        .map(|name| {
            header
                .iter()
                .position(|label| label == name)
                .ok_or_else(|| invalid("A selected channel is missing from the CSV header."))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut samples = Vec::new();
    let mut frames = 0;
    let mut row = vec![0f32; header.len()];
    for line in lines {
        let mut fields = line.split(',');
        for cell in &mut row {
            let value = fields
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .ok_or_else(|| invalid("Every row must contain a number in each column."))?;
            *cell = value as f32;
            if !cell.is_finite() || (value != 0. && *cell == 0.) {
                return Err(invalid(
                    "Samples must be finite and representable as Float32.",
                ));
            }
        }
        if fields.next().is_some() {
            return Err(invalid("A data row contains more fields than the header."));
        }
        for &index in &selected {
            samples.extend(row[index].to_le_bytes());
        }
        frames += 1;
    }
    if frames < 2 || !(frames as f64 / input.sampling_hz).is_finite() {
        return Err(invalid(
            "Supply at least two uniformly spaced samples of finite duration.",
        ));
    }
    Ok(Recording {
        input,
        samples,
        frames,
    })
}

pub(crate) fn preview(input: &Value) -> Result<String> {
    let Recording { input, frames, .. } = parse(input)?;
    Ok(format!(
        "숫자 CSV를 이 프로젝트에 보관하고 전체·전반·후반의 RMS를 계산할까요?\n채널 {} · {} · {} Hz · 채널당 {}개 표본 · {}바이트\n일정한 간격으로 수집된 값으로 가정합니다. 결과 탭에는 요약값만 저장합니다.\nCSV SHA-256 {}",
        input.channels.join(", "),input.unit,input.sampling_hz,frames,input.csv.len(),digest(input.csv.as_bytes())))
}

fn register(
    blobs: &ScientificBlobStore,
    project: &str,
    name: &str,
    data: &[u8],
    format: Option<DatasetFormat>,
    cancel: &CancellationToken,
) -> Result<ArtifactRef> {
    check(cancel)?;
    let media = if format.is_some() {
        "text/csv"
    } else {
        "application/octet-stream"
    };
    let stop = AtomicBool::new(false);
    let blob = blobs.import(project, media, data, &stop)?;
    check(cancel)?;
    let registry = blobs.registry();
    let entry = registry.register_with_format(project, name, &blob.sha256, format)?;
    if registry.get(project, name, entry.version)? != entry
        || blob.sha256 != digest(data)
        || blob.size_bytes != data.len() as u64
    {
        return Err(invalid(
            "The recorded data do not match the requested edition.",
        ));
    }
    blobs.verify(project, &blob.sha256, &stop)?;
    Ok(ArtifactRef {
        project_id: project.into(),
        artifact_id: entry.dataset_id,
        version: entry.version as u64,
        sha256: blob.sha256,
        media_type: blob.media_type,
        size_bytes: blob.size_bytes,
        verification_level: VerificationLevel::IntegrityVerified,
    })
}

fn analyze(
    blobs: &ScientificBlobStore,
    project: &str,
    recording: Recording,
    cancel: &CancellationToken,
) -> Result<Analysis> {
    let Recording {
        input,
        samples,
        frames,
    } = recording;
    let source = register(
        blobs,
        project,
        "chat_signal_csv",
        input.csv.as_bytes(),
        Some(DatasetFormat::Csv),
        cancel,
    )?;
    // DatasetFormat::Signal is reserved for physiological recordings. The
    // generic edition uses the same frame-major little-endian Float32 layout.
    let dataset = register(blobs, project, "chat_signal_f32", &samples, None, cancel)?;
    let channels: Vec<_> = (0..input.channels.len()).collect();
    let measure = |range| {
        measure_window(
            blobs,
            project,
            &dataset.sha256,
            channels.len(),
            range,
            &channels,
            || check(cancel),
        )
    };
    let split = frames / 2;
    let full = measure(0..frames)?;
    let early = measure(0..split)?;
    let late = measure(split..frames)?;
    let mid = split as usize * channels.len() * 4;
    if full.selected_samples_sha256 != dataset.sha256
        || early.selected_samples_sha256 != digest(&samples[..mid])
        || late.selected_samples_sha256 != digest(&samples[mid..])
    {
        return Err(invalid("A sampled window failed integrity verification."));
    }
    let rows = input
        .channels
        .into_iter()
        .enumerate()
        .map(|(index, channel)| RmsRow {
            channel,
            unit: input.unit.clone(),
            samples: frames,
            rms: full.rms[index],
            early_rms: Some(early.rms[index]),
            late_rms: Some(late.rms[index]),
        })
        .collect();
    Ok(Analysis{
        source,signal:SignalResult{
            dataset,modality:"numeric_csv".into(),sampling_hz:input.sampling_hz,
            range_seconds:[0.,frames as f64/input.sampling_hz], frame_range:[0,frames],
            half_split_frame:Some(split),selected_samples_sha256:full.selected_samples_sha256,rows,
            classification:Classification::UnavailableNoGroundTruthLabels,
        },
        classification_reason:CLASSIFICATION_REASON.into(),
        scope:"Descriptive RMS of the supplied uniformly sampled CSV only. Values use Float32 samples in channel order. For odd frame counts the late window has one extra sample.".into(),
    })
}

pub(crate) async fn execute(
    store: &DesktopStore,
    project: &str,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<(Value, Vec<Receipt>)> {
    check(cancel)?;
    let recording = parse(input)?;
    let dir = store.v040_project_dir(project, "recordings")?;
    let owner = project.to_owned();
    let token = cancel.clone();
    let result = tokio::task::spawn_blocking(move || {
        check(&token)?;
        let blobs = ScientificBlobStore::open(&dir, StoreQuota::default())?;
        analyze(&blobs, &owner, recording, &token)
    })
    .await
    .map_err(|_| invalid("The signal worker stopped unexpectedly."))??;
    check(cancel)?;
    let value = serde_json::to_value(&result)
        .map_err(|_| invalid("Cannot serialize the signal measurements."))?;
    let mut csv = String::from("channel,rms,early_rms,late_rms,unit\n");
    for row in &result.signal.rows {
        let (Some(early), Some(late)) = (row.early_rms, row.late_rms) else {
            return Err(invalid("A half-window is missing."));
        };
        let _ = writeln!(
            csv,
            "{},{},{},{},{}",
            row.channel, row.rms, early, late, row.unit
        );
    }
    let editions = store.publish_bundle_checked(
        project,
        None,
        &[
            Publication {
                name: MEASUREMENTS,
                media_type: "application/json",
                bytes: value.to_string().as_bytes(),
            },
            Publication {
                name: "signal_rms.csv",
                media_type: "text/csv",
                bytes: csv.as_bytes(),
            },
        ],
        || check(cancel),
    )?;
    Ok((value, editions))
}

#[cfg(test)]
mod tests;
