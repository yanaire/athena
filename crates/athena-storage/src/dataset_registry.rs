//! Immutable, project-local dataset histories. Every version pins its blob during collection.
use crate::blob_store::{blob_metadata, validate_id, validate_sha, BlobRef, ScientificBlobStore};
use crate::{sql_error, Result};
use rusqlite::{params, TransactionBehavior};

pub struct DatasetRegistry<'a>(pub(crate) &'a ScientificBlobStore);

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DatasetEntry {
    pub dataset_id: String,
    pub version: i64,
    pub blob: BlobRef,
}

impl DatasetRegistry<'_> {
    /// Append the next version, beginning at one. Look up metadata in the owning project.
    pub fn register(&self, project: &str, dataset: &str, sha: &str) -> Result<DatasetEntry> {
        validate_id(project)?;
        validate_id(dataset)?;
        validate_sha(sha)?;
        let mut db = self.0.connect()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let blob = blob_metadata(&tx, project, sha)?;
        let version = tx
            .query_row(
                "INSERT INTO scientific_datasets(project,name,version,sha)
             SELECT ?1,?2,COALESCE(MAX(version),0)+1,?3 FROM scientific_datasets
             WHERE project=?1 AND name=?2 RETURNING version",
                params![project, dataset, sha],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(DatasetEntry {
            dataset_id: dataset.into(),
            version,
            blob,
        })
    }

    pub fn get(&self, project: &str, dataset: &str, version: i64) -> Result<DatasetEntry> {
        validate_id(project)?;
        validate_id(dataset)?;
        let db = self.0.connect()?;
        let sha: String = db
            .query_row(
                "SELECT sha FROM scientific_datasets WHERE project=?1 AND name=?2 AND version=?3",
                params![project, dataset, version],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        Ok(DatasetEntry {
            dataset_id: dataset.into(),
            version,
            blob: blob_metadata(&db, project, &sha)?,
        })
    }
}
