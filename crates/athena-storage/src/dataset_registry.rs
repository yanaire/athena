//! Immutable, project-local dataset histories. Every version pins its blob during collection.
use crate::blob_store::{blob_metadata, validate_id, validate_sha, BlobRef, ScientificBlobStore};
use crate::{sql_error, Result};
use athena_core::{v040::ArtifactRef, EngineError};
use rusqlite::{params, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{io::Read, sync::atomic::AtomicBool};

pub struct DatasetRegistry<'a>(pub(crate) &'a ScientificBlobStore);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DatasetFormat {
    Csv,
    Nifti,
    /// Interleaved little-endian Float32 samples, in the recorded channel order.
    Signal {
        modality: String,
        #[serde(rename = "samplingHz")]
        sampling_hz: f64,
        channels: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        #[serde(rename = "fileName", default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
    },
}

pub fn valid_recording_file_name(name: &str) -> bool {
    !matches!(name.trim(), "" | "." | "..")
        && name.len() <= 255
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

impl DatasetFormat {
    fn validate(&self, blob: &BlobRef) -> Result<()> {
        if let Self::Signal {
            modality,
            sampling_hz,
            channels,
            unit,
            file_name,
        } = self
        {
            if !matches!(modality.as_str(), "EMG" | "ECG" | "EEG" | "EDA")
                || !sampling_hz.is_finite()
                || *sampling_hz <= 0.
                || !(1..=64).contains(&channels.len())
                || channels.iter().enumerate().any(|(i, name)| {
                    name.trim().is_empty()
                        || name.chars().count() > 128
                        || channels[..i].contains(name)
                })
                || blob.size_bytes == 0
                || !blob.size_bytes.is_multiple_of(4 * channels.len() as u64)
                || !(blob.size_bytes as f64 / (4. * channels.len() as f64 * sampling_hz))
                    .is_finite()
                || unit.as_ref().is_some_and(|unit| {
                    unit.is_empty()
                        || unit.trim() != unit
                        || unit.chars().count() > 32
                        || unit.chars().any(char::is_control)
                })
                || file_name
                    .as_deref()
                    .is_some_and(|name| !valid_recording_file_name(name))
            {
                return Err(EngineError::new(
                    "invalid_dataset_format",
                    "Invalid interleaved Float32 recording metadata.",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatasetEntry {
    pub dataset_id: String,
    pub version: i64,
    pub blob: BlobRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<DatasetFormat>,
}

const ENTRIES: &str = "SELECT d.name,d.version,b.project,b.sha,b.size,b.media,b.created,f.format
    FROM scientific_datasets d JOIN scientific_blobs b USING(project,sha)
    LEFT JOIN scientific_dataset_formats f USING(project,name,version)";

fn entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<DatasetEntry> {
    let format = row
        .get::<_, Option<String>>(7)?
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, e.into())
        })?;
    Ok(DatasetEntry {
        dataset_id: row.get(0)?,
        version: row.get(1)?,
        blob: BlobRef {
            project_id: row.get(2)?,
            sha256: row.get(3)?,
            size_bytes: row.get::<_, i64>(4)? as u64,
            media_type: row.get(5)?,
            created_at: row.get(6)?,
            version: 1,
        },
        format,
    })
}

impl DatasetRegistry<'_> {
    /// Restore the exact archived version, including histories with digest-only gaps.
    pub fn restore_edition(
        &self,
        pin: &ArtifactRef,
        format: Option<DatasetFormat>,
        input: impl Read,
        cancel: &AtomicBool,
    ) -> Result<DatasetEntry> {
        pin.validate()?;
        let project = pin.project_id.as_str();
        let name = pin.artifact_id.as_str();
        validate_id(name)?;
        validate_sha(&pin.sha256)?;
        let mismatch = || {
            EngineError::new(
                "bundle_dataset_conflict",
                "Archived dataset bytes, metadata, or edition conflict with the dataset registry.",
            )
        };
        let version = i64::try_from(pin.version).map_err(|_| mismatch())?;
        self.0.ingest(project, &pin.media_type, input, cancel, None, |tx, blob| {
            if blob.sha256 != pin.sha256 || blob.size_bytes != pin.size_bytes || blob.media_type != pin.media_type {
                return Err(mismatch());
            }
            let inserted = tx.execute(
                "INSERT INTO scientific_datasets(project,name,version,sha) VALUES (?1,?2,?3,?4)
                 ON CONFLICT(project,name,version) DO NOTHING",
                params![project, name, version, pin.sha256],
            ).map_err(sql_error)?;
            let stored = tx.query_row(
                &format!("{ENTRIES} WHERE d.project=?1 AND d.name=?2 AND d.version=?3"),
                params![project, name, version],
                entry,
            ).map_err(sql_error)?;
            if stored.blob != *blob {
                return Err(mismatch());
            }
            if let Some(format) = &format {
                format.validate(blob)?;
                if inserted == 0 && stored.format.as_ref() != Some(format) {
                    return Err(mismatch());
                }
                if inserted == 1 {
                    let json = serde_json::to_string(format).map_err(|_| mismatch())?;
                    tx.execute("INSERT INTO scientific_dataset_formats(project,name,version,format) VALUES (?1,?2,?3,?4)",
                        params![project, name, version, json]).map_err(sql_error)?;
                }
            }
            Ok(())
        })?;
        self.get(project, name, version)
    }

    /// Append the next version, beginning at one. Look up metadata in the owning project.
    pub fn register(&self, project: &str, dataset: &str, sha: &str) -> Result<DatasetEntry> {
        self.register_with_format(project, dataset, sha, None)
    }

    pub fn register_with_format(
        &self,
        project: &str,
        dataset: &str,
        sha: &str,
        format: Option<DatasetFormat>,
    ) -> Result<DatasetEntry> {
        validate_id(project)?;
        validate_id(dataset)?;
        validate_sha(sha)?;
        let mut db = self.0.connect()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let blob = blob_metadata(&tx, project, sha)?;
        if let Some(format) = &format {
            format.validate(&blob)?;
        }
        let version = tx
            .query_row(
                "INSERT INTO scientific_datasets(project,name,version,sha)
             SELECT ?1,?2,COALESCE(MAX(version),0)+1,?3 FROM scientific_datasets
             WHERE project=?1 AND name=?2 RETURNING version",
                params![project, dataset, sha],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if let Some(format) = &format {
            let json = serde_json::to_string(format).map_err(|_| {
                EngineError::new("invalid_dataset_format", "Invalid dataset format.")
            })?;
            tx.execute("INSERT INTO scientific_dataset_formats(project,name,version,format) VALUES (?1,?2,?3,?4)",
                params![project, dataset, version, json]).map_err(sql_error)?;
        }
        tx.commit().map_err(sql_error)?;
        Ok(DatasetEntry {
            dataset_id: dataset.into(),
            version,
            blob,
            format,
        })
    }

    pub fn get(&self, project: &str, dataset: &str, version: i64) -> Result<DatasetEntry> {
        validate_id(project)?;
        validate_id(dataset)?;
        self.0
            .connect()?
            .query_row(
                &format!("{ENTRIES} WHERE d.project=?1 AND d.name=?2 AND d.version=?3"),
                params![project, dataset, version],
                entry,
            )
            .map_err(sql_error)
    }

    /// Registered editions only, including those created before format metadata was recorded.
    pub fn list(&self, project: &str) -> Result<Vec<DatasetEntry>> {
        validate_id(project)?;
        let db = self.0.connect()?;
        let mut stmt = db
            .prepare(&format!(
                "{ENTRIES} WHERE d.project=?1 ORDER BY d.name,d.version DESC"
            ))
            .map_err(sql_error)?;
        let rows = stmt.query_map([project], entry).map_err(sql_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
    }
}
