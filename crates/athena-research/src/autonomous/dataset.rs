//! Provenance and subject-level partitions for tabular EMG imports.
//! The trusted importer supplies the source declaration, license review and reference digest.
//! Waveforms alone cannot establish where a recording came from.
use athena_core::EngineError;
use athena_storage::{
    publication::{Publication, Receipt, MAX_PUBLICATION_BYTES},
    DatasetEntry, DatasetFormat, DesktopStore, ScientificBlobStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
};

type Result<T> = std::result::Result<T, EngineError>;

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_dataset", message)
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataOrigin {
    RealPublic,
    UserProvided,
    Synthetic,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMetadata {
    pub name: String,
    pub unit: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingDataReport {
    pub total_rows: usize,
    pub missing_cells: usize,
    pub dropped_rows: usize,
    pub imputation_strategy: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreprocessingStep {
    pub order: u32,
    pub name: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatasetProvenance {
    pub dataset_id: String,
    /// Zero denotes a prepared import. The registry allocates positive editions.
    pub edition_version: i64,
    pub origin: DataOrigin,
    pub source_url: String,
    pub license: String,
    pub license_verified: bool,
    pub original_sha256: String,
    pub sampling_rate_hz: Option<f64>,
    pub units: Option<String>,
    pub channels: Vec<ChannelMetadata>,
    pub labels: Vec<String>,
    pub subject_ids: Vec<String>,
    pub missing_data: MissingDataReport,
    /// Prepared records start with the source_ingest declaration and raw byte digest.
    pub preprocessing: Vec<PreprocessingStep>,
}

fn unique_nonblank<'a>(values: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .all(|s| !s.is_empty() && s.trim() == s && seen.insert(s))
}

impl DatasetProvenance {
    pub fn validate(&self) -> Result<()> {
        // Pin the original declaration in the first processing record. Removing or
        // renaming the pin also invalidates the prepared provenance.
        let source = self
            .preprocessing
            .first()
            .filter(|step| step.name == "source_ingest")
            .ok_or_else(origin_conflict)?;
        if source.parameters.get("origin") != Some(&json!(self.origin))
            || source.parameters.get("sha256").and_then(Value::as_str)
                != Some(&self.original_sha256)
        {
            return Err(origin_conflict());
        }
        if self.dataset_id.is_empty()
            || self.dataset_id.len() > 128
            || !self
                .dataset_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || self.edition_version < 0
        {
            return Err(invalid(
                "Expected a storage dataset ID and a nonnegative edition.",
            ));
        }
        if self.original_sha256.len() != 64
            || !self
                .original_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(invalid("Expected a 64-digit lowercase SHA-256."));
        }
        if self.license.trim().is_empty() {
            return Err(invalid("Supply the license or terms for the input bytes."));
        }
        if self.origin == DataOrigin::RealPublic {
            if !self.source_url.starts_with("https://")
                || self
                    .source_url
                    .contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
                || !reqwest::Url::parse(&self.source_url).is_ok_and(|url| {
                    url.has_host()
                        && !url.cannot_be_a_base()
                        && url.username().is_empty()
                        && url.password().is_none()
                })
                || self.source_url["https://".len()..].starts_with('/')
            {
                return Err(invalid(
                    "A real public dataset requires an HTTPS source URL with a host.",
                ));
            }
            if !self.license_verified {
                return Err(EngineError::new(
                    "unverified_license",
                    "Verify the public source license before importing the dataset.",
                ));
            }
        }
        if self
            .sampling_rate_hz
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
            || self.units.as_ref().is_some_and(|s| s.trim().is_empty())
            || self.channels.is_empty()
            || !unique_nonblank(self.channels.iter().map(|c| c.name.as_str()))
            || self.subject_ids.is_empty()
            || !unique_nonblank(self.subject_ids.iter().map(String::as_str))
            || !unique_nonblank(self.labels.iter().map(String::as_str))
        {
            return Err(invalid(
                "Invalid sampling metadata, channels, labels or subject IDs.",
            ));
        }
        if self.missing_data.dropped_rows > self.missing_data.total_rows
            || self.missing_data.imputation_strategy.trim().is_empty()
            || self
                .preprocessing
                .iter()
                .any(|step| step.name.trim().is_empty())
            || self
                .preprocessing
                .windows(2)
                .any(|pair| pair[0].order >= pair[1].order)
        {
            return Err(invalid(
                "Invalid missing-data report or preprocessing sequence.",
            ));
        }
        Ok(())
    }

    pub fn require_labeled_for_classification(&self) -> Result<()> {
        let windowing = self
            .preprocessing
            .iter()
            .find(|step| step.name == "windowing");
        let feature_table = self
            .preprocessing
            .iter()
            .any(|step| step.name == "feature_extraction");
        if self.labels.len() < 2
            || !unique_nonblank(self.labels.iter().map(String::as_str))
            || (feature_table
                && windowing.and_then(|step| step.parameters["unlabeled_windows"].as_u64())
                    != Some(0))
        {
            return Err(EngineError::new(
                "unlabeled_dataset",
                "Classification accuracy cannot be computed on an unlabeled dataset.",
            ));
        }
        Ok(())
    }

    pub fn require_real_data(&self) -> Result<()> {
        if self.origin == DataOrigin::Synthetic
            || self.preprocessing.iter().any(|step| {
                step.name == "source_ingest"
                    && step.parameters["origin"] == json!(DataOrigin::Synthetic)
            })
        {
            return Err(EngineError::new(
                "synthetic_data_not_real",
                "Synthetic data cannot be used as real observations.",
            ));
        }
        self.validate()
    }
}

fn origin_conflict() -> EngineError {
    EngineError::new(
        "dataset_origin_conflict",
        "The declared data origin conflicts with the source pin.",
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectSplit {
    pub seed: u64,
    pub train_subjects: Vec<String>,
    pub validation_subjects: Vec<String>,
    pub test_subjects: Vec<String>,
}

impl SubjectSplit {
    pub fn verify_disjoint(&self) -> Result<()> {
        let subjects = self
            .train_subjects
            .iter()
            .chain(&self.validation_subjects)
            .chain(&self.test_subjects);
        if self.train_subjects.is_empty()
            || self.test_subjects.is_empty()
            || !unique_nonblank(subjects.map(String::as_str))
        {
            return Err(invalid(
                "Partitions require training and test subjects and each ID exactly once.",
            ));
        }
        Ok(())
    }
}

/// Fisher–Yates with SplitMix64. Sorting before shuffling makes row order irrelevant.
pub fn split_by_subject(
    subjects: &[String],
    train_ratio: f64,
    val_ratio: f64,
    seed: u64,
) -> Result<SubjectSplit> {
    if !(train_ratio > 0.0 && val_ratio >= 0.0 && train_ratio + val_ratio < 1.0) {
        return Err(invalid("Ratios must reserve positive train and test fractions and a nonnegative validation fraction."));
    }
    let mut ids = subjects.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() < 2 || ids.iter().any(|s| s.is_empty() || s.trim() != s) {
        return Err(invalid(
            "Expected at least two unique, nonblank subject IDs.",
        ));
    }
    let mut state = seed;
    for i in (1..ids.len()).rev() {
        state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        let index = ((z ^ (z >> 31)) % (i as u64 + 1)) as usize;
        ids.swap(i, index);
    }
    let n = ids.len();
    let min_val = usize::from(n >= 3 && val_ratio > 0.0);
    let train = ((n as f64 * train_ratio) as usize).clamp(1, n - 1 - min_val);
    let val = ((n as f64 * val_ratio) as usize).clamp(min_val, n - train - 1);
    let test_subjects = ids.split_off(train + val);
    let validation_subjects = ids.split_off(train);
    Ok(SubjectSplit {
        seed,
        train_subjects: ids,
        validation_subjects,
        test_subjects,
    })
}

const PROVENANCE_NAME: &str = "dataset_provenance.json";

/// A project-local content pin prevents a fresh import under another dataset ID from
/// converting known synthetic bytes into observations, including concurrent imports.
fn bind_origin(store: &DesktopStore, project: &str, provenance: &DatasetProvenance) -> Result<()> {
    let name = format!("dataset-origin-{}.json", provenance.original_sha256);
    let bytes = if provenance.origin == DataOrigin::Synthetic {
        br#"{"synthetic":true}"#.as_slice()
    } else {
        br#"{"synthetic":false}"#.as_slice()
    };
    let pin = Publication {
        name: &name,
        media_type: "application/json",
        bytes,
    };
    if store.publish_if_latest(project, pin, 0)?.is_none()
        && store.publication(project, &name, 1)?.1 != bytes
    {
        return Err(origin_conflict());
    }
    Ok(())
}

/// Registers the input bytes. After registry success the caller retains the exact
/// edition in `provenance`, including on a subsequent DesktopStore write failure.
/// Retry with that provenance to finish or recover the original publication receipt.
pub fn register_emg_dataset_edition(
    blobs: &ScientificBlobStore,
    store: &DesktopStore,
    project: &str,
    dataset_id: &str,
    raw_bytes: &[u8],
    provenance: &mut DatasetProvenance,
) -> Result<(DatasetEntry, Receipt)> {
    provenance.validate()?;
    if dataset_id != provenance.dataset_id || sha256(raw_bytes) != provenance.original_sha256 {
        return Err(invalid(
            "The dataset identifier or raw SHA-256 does not match the provenance.",
        ));
    }
    store.require_project(project)?;
    let encode = |value: &DatasetProvenance| {
        serde_json::to_vec(value).map_err(|_| invalid("Cannot encode dataset provenance."))
    };
    // Reserve room for the decimal edition before committing anything to either store.
    let reserved_digits = if provenance.edition_version == 0 {
        18
    } else {
        0
    };
    if encode(provenance)?.len() + reserved_digits > MAX_PUBLICATION_BYTES {
        return Err(invalid(
            "Dataset provenance exceeds the publication size limit.",
        ));
    }

    let registry = blobs.registry();
    let mut reviewed = 0;
    let entry = if provenance.edition_version == 0 {
        reviewed = store
            .latest_publication(project, PROVENANCE_NAME)?
            .map_or(0, |(r, _)| r.version);
        let header = emg_header(emg_text(raw_bytes)?, &mut Vec::new())?;
        let media_type = if header.separator == b'\t' {
            "text/tab-separated-values"
        } else {
            "text/csv"
        };
        let blob = blobs.import(project, media_type, raw_bytes, &AtomicBool::new(false))?;
        bind_origin(store, project, provenance)?;
        let entry = registry.register_with_format(
            project,
            dataset_id,
            &blob.sha256,
            Some(DatasetFormat::Csv),
        )?;
        provenance.edition_version = entry.version;
        entry
    } else {
        let entry = registry.get(project, dataset_id, provenance.edition_version)?;
        if entry.blob.sha256 != provenance.original_sha256
            || entry.format != Some(DatasetFormat::Csv)
        {
            return Err(invalid(
                "The registered edition does not match this tabular source.",
            ));
        }
        blobs.verify(project, &entry.blob.sha256, &AtomicBool::new(false))?;
        bind_origin(store, project, provenance)?;
        entry
    };

    let bytes = encode(provenance)?;
    loop {
        let publication = Publication {
            name: PROVENANCE_NAME,
            media_type: "application/json",
            bytes: &bytes,
        };
        if let Some(receipt) = store.publish_if_latest(project, publication, reviewed)? {
            return Ok((entry, receipt));
        }
        // Check editions appended since our last read before trying the append again.
        let (latest, _) = store
            .latest_publication(project, PROVENANCE_NAME)?
            .ok_or_else(|| invalid("Dataset provenance history is unavailable."))?;
        for version in (reviewed + 1..=latest.version).rev() {
            let (receipt, stored) = store.publication(project, PROVENANCE_NAME, version)?;
            let pin: DatasetProvenance = serde_json::from_slice(&stored)
                .map_err(|_| invalid("Cannot read the stored dataset provenance."))?;
            if pin.dataset_id == dataset_id && pin.edition_version == entry.version {
                if stored != bytes {
                    return Err(invalid(
                        "This edition already has different immutable provenance.",
                    ));
                }
                return Ok((entry, receipt));
            }
        }
        reviewed = latest.version;
    }
}

/// Handling of empty or NaN channel readings. Missing identity and time always drop the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingPolicy {
    DropRow,
    ZeroFill,
}

impl MissingPolicy {
    fn name(self) -> &'static str {
        match self {
            Self::DropRow => "drop_row",
            Self::ZeroFill => "zero_fill",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmgPreprocessConfig {
    pub dataset_id: String,
    pub origin: DataOrigin,
    pub source_url: String,
    pub license: String,
    pub license_verified: bool,
    /// Independently supplied digest of this exact tabular export. Required for RealPublic.
    pub expected_sha256: Option<String>,
    pub sampling_rate_hz: Option<f64>,
    pub units: Option<String>,
    pub window_size: usize,
    pub step_size: usize,
    pub missing_policy: MissingPolicy,
    pub require_labels: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmgChannelFeatures {
    pub rms: f64,
    pub mav: f64,
    pub wl: f64,
    pub zc: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmgFeatureWindow {
    pub subject_id: String,
    pub label: Option<String>,
    pub start_time_s: f64,
    /// Timestamp of the last sample included in this window.
    pub end_time_s: f64,
    /// One entry per channel in provenance order.
    pub features: Vec<EmgChannelFeatures>,
}

#[derive(Clone, Debug)]
pub struct PreparedEmgDataset {
    pub provenance: DatasetProvenance,
    pub windows: Vec<EmgFeatureWindow>,
}

impl PreparedEmgDataset {
    pub fn feature_table_csv(&self, split: &SubjectSplit) -> Result<String> {
        use std::fmt::Write;

        split.verify_disjoint()?;
        let mut assignments = BTreeMap::new();
        for (subjects, partition) in [
            (&split.train_subjects, "train"),
            (&split.validation_subjects, "validation"),
            (&split.test_subjects, "test"),
        ] {
            for subject in subjects {
                assignments.insert(subject.as_str(), partition);
            }
        }
        if !assignments.keys().copied().eq(self
            .provenance
            .subject_ids
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>())
        {
            return Err(invalid(
                "The subject split must cover this dataset exactly.",
            ));
        }

        let mut csv = String::from("subject_id,split,label");
        for channel in &self.provenance.channels {
            for feature in ["rms", "mav", "wl", "zc"] {
                csv.push(',');
                write_emg_csv_field(&mut csv, &format!("{}_{feature}", channel.name));
            }
        }
        csv.push('\n');

        for window in &self.windows {
            let partition = assignments
                .get(window.subject_id.as_str())
                .ok_or_else(|| invalid("A feature window is missing its subject assignment."))?;
            if window.features.len() != self.provenance.channels.len() {
                return Err(invalid(
                    "Feature columns do not match the provenance channels.",
                ));
            }
            write_emg_csv_field(&mut csv, &window.subject_id);
            write!(csv, ",{partition},").expect("writing into String");
            write_emg_csv_field(&mut csv, window.label.as_deref().unwrap_or_default());
            for feature in &window.features {
                if ![feature.rms, feature.mav, feature.wl]
                    .into_iter()
                    .all(f64::is_finite)
                {
                    return Err(invalid("The feature table contains a nonfinite value."));
                }
                write!(
                    csv,
                    ",{},{},{},{}",
                    feature.rms, feature.mav, feature.wl, feature.zc
                )
                .expect("writing into String");
            }
            csv.push('\n');
        }
        Ok(csv)
    }
}

fn write_emg_csv_field(csv: &mut String, value: &str) {
    if value.contains([',', '"', '\r', '\n']) {
        csv.push('"');
        for character in value.chars() {
            if character == '"' {
                csv.push('"');
            }
            csv.push(character);
        }
        csv.push('"');
    } else {
        csv.push_str(value);
    }
}

struct EmgRecords<'a> {
    rest: &'a str,
    separator: u8,
}

impl<'a> EmgRecords<'a> {
    fn next(&mut self, fields: &mut Vec<std::borrow::Cow<'a, str>>) -> Result<bool> {
        use std::borrow::Cow;

        fields.clear();
        self.rest = self.rest.trim_start_matches(['\r', '\n']);
        if self.rest.is_empty() {
            return Ok(false);
        }
        loop {
            let is_boundary = |byte| matches!(byte, b'\r' | b'\n') || byte == self.separator;
            let (value, end) = if let Some(quoted) = self.rest.strip_prefix('"') {
                let mut cursor = 0;
                let mut escaped = false;
                let close = loop {
                    let position = quoted[cursor..]
                        .find('"')
                        .map(|position| cursor + position)
                        .ok_or_else(|| invalid("An EMG table field has an unclosed quote."))?;
                    if quoted.as_bytes().get(position + 1) != Some(&b'"') {
                        break position;
                    }
                    escaped = true;
                    cursor = position + 2;
                };
                let raw = &quoted[..close];
                let value = if escaped {
                    Cow::Owned(raw.replace("\"\"", "\""))
                } else {
                    Cow::Borrowed(raw)
                };
                (value, close + 2)
            } else {
                let end = self
                    .rest
                    .bytes()
                    .position(|byte| is_boundary(byte) || byte == b'"')
                    .unwrap_or(self.rest.len());
                (Cow::Borrowed(&self.rest[..end]), end)
            };
            fields.push(value);
            match self.rest.as_bytes().get(end).copied() {
                Some(byte) if byte == self.separator => self.rest = &self.rest[end + 1..],
                Some(b'\r' | b'\n') => {
                    self.rest = &self.rest[end + 1..];
                    return Ok(true);
                }
                None => {
                    self.rest = "";
                    return Ok(true);
                }
                Some(_) => return Err(invalid("An EMG table field has malformed quoting.")),
            }
        }
    }
}

fn emg_text(raw_bytes: &[u8]) -> Result<&str> {
    let text =
        std::str::from_utf8(raw_bytes).map_err(|_| invalid("The EMG table must use UTF-8."))?;
    if raw_bytes.contains(&0) {
        return Err(invalid("An EMG table cannot contain NUL characters."));
    }
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

fn emg_header<'a>(
    text: &'a str,
    fields: &mut Vec<std::borrow::Cow<'a, str>>,
) -> Result<EmgRecords<'a>> {
    for &separator in b",\t" {
        let mut records = EmgRecords {
            rest: text,
            separator,
        };
        if records.next(fields).unwrap_or(false)
            && fields.iter().any(|field| field.trim() == "subject_id")
            && fields.iter().any(|field| field.trim() == "time_s")
        {
            return Ok(records);
        }
    }
    Err(invalid(
        "Use a comma- or tab-separated EMG header with subject_id and time_s.",
    ))
}

#[derive(Default)]
struct EmgSubject {
    times: Vec<f64>,
    samples: Vec<f64>,
    runs: Vec<EmgRun>,
    previous_time: Option<f64>,
    break_run: bool,
    epoch: usize,
}

struct EmgRun {
    start: usize,
    label: Option<usize>,
}

/// A parsed EMG table with subject-local recording order and interleaved channel samples.
pub struct EmgTabularDataset {
    pub channels: Vec<String>,
    pub labels: Vec<String>,
    subjects: BTreeMap<String, EmgSubject>,
    pub missing_data: MissingDataReport,
}

fn emg_cell_present(cell: &str) -> bool {
    !cell.trim().is_empty() && !cell.trim().eq_ignore_ascii_case("nan")
}

fn emg_number(cell: &str) -> Result<Option<f64>> {
    let cell = cell.trim();
    if !emg_cell_present(cell) {
        return Ok(None);
    }
    let value = cell
        .parse::<f64>()
        .map_err(|_| invalid("EMG sample channels and time_s must be numeric."))?;
    if value.is_nan() {
        return Ok(None);
    }
    if !value.is_finite() {
        return Err(invalid("EMG sample channels and time_s must be finite."));
    }
    Ok(Some(value))
}

impl EmgTabularDataset {
    /// Read source-order rows and apply the configured missing-cell policy.
    /// Use `parse_and_preprocess_emg_csv` for source validation and model features.
    pub fn read(raw_bytes: &[u8], config: &EmgPreprocessConfig) -> Result<Self> {
        let text = emg_text(raw_bytes)?;
        let mut fields = Vec::new();
        let mut records = emg_header(text, &mut fields)?;

        let mut names = BTreeMap::new();
        let mut channels = BTreeMap::new();
        for (column, field) in fields.iter().enumerate() {
            let name = field.trim();
            if name.is_empty() || names.insert(name, column).is_some() {
                return Err(invalid("EMG header names must be unique and nonempty."));
            }
            if matches!(
                name.to_ascii_lowercase().replace(['-', '_'], "").as_str(),
                "origin"
                    | "dataorigin"
                    | "datasetorigin"
                    | "sourceorigin"
                    | "declaredorigin"
                    | "synthetic"
                    | "issynthetic"
                    | "syntheticdata"
                    | "issyntheticdata"
            ) {
                return Err(invalid(
                    "Supply dataset origin using the EMG provenance configuration.",
                ));
            }
            if let Some(suffix) = name.strip_prefix("ch").filter(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            }) {
                let index = suffix
                    .parse::<usize>()
                    .ok()
                    .filter(|_| !suffix.starts_with('0'))
                    .ok_or_else(|| {
                        invalid("EMG channel names must use canonical positive indices.")
                    })?;
                channels.insert(index, (name.to_owned(), column));
            }
        }
        if channels.is_empty() {
            return Err(invalid(
                "The EMG header needs at least one channel named chN.",
            ));
        }
        let columns = fields.len();
        let subject_column = names["subject_id"];
        let time_column = names["time_s"];
        let label_column = names.get("label").copied();
        if config.require_labels && label_column.is_none() {
            return Err(invalid("Classification requires a label column."));
        }
        let (channel_names, channel_positions): (Vec<_>, Vec<_>) = channels.into_values().unzip();

        let mut labels = Vec::new();
        let mut label_indices = BTreeMap::new();
        let mut subjects: BTreeMap<String, EmgSubject> = BTreeMap::new();
        let mut readings = Vec::with_capacity(channel_positions.len());
        let mut epoch = 0;
        let mut missing_data = MissingDataReport {
            total_rows: 0,
            missing_cells: 0,
            dropped_rows: 0,
            imputation_strategy: config.missing_policy.name().into(),
        };

        while records.next(&mut fields)? {
            if fields.len() > columns {
                return Err(invalid("An EMG row has more fields than its header."));
            }
            missing_data.total_rows += 1;
            let field = |column| {
                fields
                    .get(column)
                    .map_or("", |value: &std::borrow::Cow<'_, str>| value.as_ref())
            };
            let subject = field(subject_column).trim();
            let time = emg_number(field(time_column))?;
            let label = label_column
                .map(field)
                .map(str::trim)
                .filter(|label| emg_cell_present(label));
            if config.require_labels && label.is_none() {
                return Err(invalid(
                    "Classification requires a ground-truth label on every EMG row.",
                ));
            }
            let has_subject = emg_cell_present(subject);
            missing_data.missing_cells += usize::from(!has_subject)
                + usize::from(time.is_none())
                + usize::from(label_column.is_some() && label.is_none());
            readings.clear();
            let mut missing_channel = false;
            for &column in &channel_positions {
                let sample = emg_number(field(column))?;
                if sample.is_none() {
                    missing_channel = true;
                    missing_data.missing_cells += 1;
                }
                readings.push(sample.unwrap_or(0.));
            }
            let drop = !has_subject
                || time.is_none()
                || (missing_channel && config.missing_policy == MissingPolicy::DropRow);
            missing_data.dropped_rows += usize::from(drop);

            // With no subject ID the row cannot be assigned to a particular recording.
            if !has_subject {
                epoch = missing_data.total_rows;
                continue;
            }
            if !subjects.contains_key(subject) {
                subjects.insert(subject.to_owned(), EmgSubject::default());
            }
            let series = subjects.get_mut(subject).expect("subject entry exists");
            let Some(time) = time else {
                series.break_run = true;
                series.previous_time = None;
                continue;
            };

            // Keep source order within a subject. A reset starts a new recording run;
            // at a declared sampling rate, an elapsed gap can reveal missing source rows.
            let discontinuity = series.previous_time.is_some_and(|previous| {
                let elapsed = time - previous;
                elapsed <= 0.
                    || !elapsed.is_finite()
                    || config
                        .sampling_rate_hz
                        .is_some_and(|rate| elapsed * rate > 1.5)
            });
            series.previous_time = Some(time);
            if drop {
                series.break_run = true;
                continue;
            }
            let label = label.map(|label| {
                if let Some(&index) = label_indices.get(label) {
                    return index;
                }
                let index = labels.len();
                labels.push(label.to_owned());
                label_indices.insert(label.to_owned(), index);
                index
            });
            if discontinuity
                || series.break_run
                || series.epoch != epoch
                || series.runs.last().is_none_or(|run| run.label != label)
            {
                series.runs.push(EmgRun {
                    start: series.times.len(),
                    label,
                });
            }
            series.break_run = false;
            series.epoch = epoch;
            series.times.push(time);
            series.samples.extend_from_slice(&readings);
        }
        if missing_data.total_rows == 0 {
            return Err(invalid("The EMG table has no sample rows."));
        }
        subjects.retain(|_, subject| !subject.times.is_empty());
        Ok(Self {
            channels: channel_names,
            labels,
            subjects,
            missing_data,
        })
    }
}

fn center_emg_subject(samples: &mut [f64], channel_count: usize) -> Result<()> {
    for channel in 0..channel_count {
        let values = samples[channel..].iter().copied().step_by(channel_count);
        let scale = values.clone().map(f64::abs).fold(0., f64::max);
        if scale == 0. {
            continue;
        }
        let length = values.len() as f64;
        let (mut sum, mut correction) = (0_f64, 0_f64);
        for value in values.map(|value| value / scale) {
            let next = sum + value;
            correction += if sum.abs() >= value.abs() {
                (sum - next) + value
            } else {
                (value - next) + sum
            };
            sum = next;
        }
        let mean = (((sum + correction) / length).clamp(-1., 1.)) * scale;
        for value in samples[channel..].iter_mut().step_by(channel_count) {
            *value -= mean;
            if !value.is_finite() {
                return Err(invalid("An EMG sample overflowed during DC removal."));
            }
        }
    }
    Ok(())
}

fn emg_window_features(samples: &[f64], channel_count: usize) -> Result<Vec<EmgChannelFeatures>> {
    let count = (samples.len() / channel_count) as f64;
    let mut features = Vec::with_capacity(channel_count);
    for channel in 0..channel_count {
        let values = samples[channel..].iter().copied().step_by(channel_count);
        let scale = values.clone().map(f64::abs).fold(0., f64::max);
        let (mut squared, mut magnitude, mut wl, mut zc) = (0., 0., 0., 0);
        let mut previous: Option<f64> = None;
        for value in values {
            if scale > 0. {
                // Full-wave rectification is applied only to amplitude features.
                let rectified = value.abs() / scale;
                squared += rectified * rectified;
                magnitude += rectified;
            }
            if let Some(last) = previous {
                wl += (value - last).abs();
                zc += usize::from((last < 0. && value > 0.) || (last > 0. && value < 0.));
            }
            previous = Some(value);
        }
        if !f64::is_finite(wl) {
            return Err(invalid(
                "An EMG waveform length exceeds the finite numeric range.",
            ));
        }
        features.push(EmgChannelFeatures {
            rms: (squared / count).sqrt() * scale,
            mav: (magnitude / count) * scale,
            wl,
            zc,
        });
    }
    Ok(features)
}

/// Prepare explicit UTF-8 CSV/TSV bytes and record their digest before any normalization.
pub fn parse_and_preprocess_emg_csv(
    raw_bytes: &[u8],
    config: &EmgPreprocessConfig,
) -> Result<PreparedEmgDataset> {
    if config.window_size == 0 || config.step_size == 0 {
        return Err(invalid("EMG window and step sizes must be positive."));
    }
    if config.origin == DataOrigin::RealPublic && config.expected_sha256.is_none() {
        return Err(invalid("Real public data requires an expected SHA-256."));
    }
    let digest = sha256(raw_bytes);
    if config
        .expected_sha256
        .as_deref()
        .is_some_and(|expected| expected != digest)
    {
        return Err(invalid(
            "The original EMG bytes do not match the expected SHA-256.",
        ));
    }
    let EmgTabularDataset {
        channels,
        labels,
        subjects,
        missing_data,
    } = EmgTabularDataset::read(raw_bytes, config)?;

    let channel_count = channels.len();
    // Split and label metadata describes the rows the model can actually consume.
    let mut subject_ids = Vec::new();
    let mut window_labels = BTreeSet::new();
    let mut unlabeled_windows = 0usize;
    let mut windows = Vec::new();
    for (subject_id, mut series) in subjects {
        let before = windows.len();
        center_emg_subject(&mut series.samples, channel_count)?;
        for (index, run) in series.runs.iter().enumerate() {
            let end = series
                .runs
                .get(index + 1)
                .map_or(series.times.len(), |next| next.start);
            if end - run.start < config.window_size {
                continue;
            }
            if let Some(label) = run.label {
                window_labels.insert(labels[label].clone());
            }
            for start in (run.start..=end - config.window_size).step_by(config.step_size) {
                unlabeled_windows += usize::from(run.label.is_none());
                let last = start + config.window_size - 1;
                windows.push(EmgFeatureWindow {
                    subject_id: subject_id.clone(),
                    label: run.label.map(|label| labels[label].clone()),
                    start_time_s: series.times[start],
                    end_time_s: series.times[last],
                    features: emg_window_features(
                        &series.samples[start * channel_count..(last + 1) * channel_count],
                        channel_count,
                    )?,
                });
            }
        }
        if windows.len() > before {
            subject_ids.push(subject_id);
        }
    }
    if windows.is_empty() {
        return Err(invalid("The EMG table has no complete feature windows."));
    }
    let labels = window_labels.into_iter().collect();
    let preprocessing = [
        (
            "source_ingest",
            json!({"origin": config.origin, "sha256": digest}),
        ),
        (
            "missing_data",
            json!({
                "channel_policy": config.missing_policy.name(),
                "require_labels": config.require_labels,
            }),
        ),
        (
            "dc_removal",
            json!({"scope": "subject_channel", "statistic": "mean"}),
        ),
        (
            "full_wave_rectification",
            json!({"applied_to": ["rms", "mav"]}),
        ),
        (
            "windowing",
            json!({
                "window_size": config.window_size,
                "subject_ids_and_labels": "complete_windows_only",
                "unlabeled_windows": unlabeled_windows,
                "step_size": config.step_size,
                "recording_order": "subject_source_order",
                "run_boundaries": ["label_change", "dropped_row", "time_reset", "sampling_gap"],
                "sampling_gap_threshold_intervals": config.sampling_rate_hz.map(|_| 1.5),
            }),
        ),
        (
            "feature_extraction",
            json!({
                "features": ["rms", "mav", "wl", "zc"],
                "waveform_length": "signed_dc_centered",
                "zero_crossings": "opposite_adjacent_nonzero_signs",
            }),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (name, parameters))| PreprocessingStep {
        order: index as u32 + 1,
        name: name.to_owned(),
        parameters,
    })
    .collect();

    let provenance = DatasetProvenance {
        dataset_id: config.dataset_id.clone(),
        edition_version: 0,
        origin: config.origin,
        source_url: config.source_url.clone(),
        license: config.license.clone(),
        license_verified: config.license_verified,
        original_sha256: digest,
        sampling_rate_hz: config.sampling_rate_hz,
        units: config.units.clone(),
        channels: channels
            .into_iter()
            .map(|name| ChannelMetadata {
                name,
                unit: config.units.clone().unwrap_or_default(),
                description: None,
            })
            .collect(),
        labels,
        subject_ids,
        missing_data,
        preprocessing,
    };
    provenance.validate()?;
    Ok(PreparedEmgDataset {
        provenance,
        windows,
    })
}
