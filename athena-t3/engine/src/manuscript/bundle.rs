use super::{invalid, Receipt, Result, Results, ARCHIVE, MAX_PUBLICATION_BYTES, REPORT};
use athena_core::{
    surface::VerificationLevel,
    v040::{ArtifactRef, ProvenanceRef, ReproductionManifest},
};
use athena_storage::research_bundle::{
    self, BundleEntry, BundleManifest, BundleSnapshot, DatasetInclusionPolicy, EntryKind,
    ProvenanceEdge,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

// Called under the publication transaction. Do not access the store here.
pub(super) fn seal<'a>(
    project: &str,
    goal: &str,
    results: Results,
    files: BTreeMap<String, (Receipt, Vec<u8>)>,
    sources: impl Iterator<Item = &'a Receipt>,
) -> Result<Vec<u8>> {
    let failed = || {
        invalid("Could not seal the research bundle. Check attachment size, file names and sensitive content.")
    };
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failed())?
        .as_secs()
        .to_string();
    let node = |receipt: &Receipt, kind: &str| ProvenanceRef {
        source_kind: kind.into(),
        source_id: format!("{}@{}", receipt.name, receipt.version),
        project_id: receipt.project.clone(),
        digest: Some(receipt.sha256.clone()),
        tool_version: None,
        seed: None,
        recorded_at: None,
    };
    let manuscript = node(&files.get(REPORT).ok_or_else(failed)?.0, "publication");
    let edge = |from| ProvenanceEdge {
        from,
        to: manuscript.clone(),
    };
    let mut provenance: Vec<_> = sources
        .map(|source| edge(node(source, "literature")))
        .collect();
    let mut entries = BTreeMap::new();
    let mut payloads = BTreeMap::new();
    for (path, (r, data)) in files {
        let kind = if path == REPORT {
            EntryKind::Manuscript
        } else {
            provenance.push(edge(node(&r, "publication")));
            if path.ends_with(".ipynb") {
                EntryKind::Notebook
            } else {
                EntryKind::Artifact {
                    deterministic: false,
                }
            }
        };
        entries.insert(
            path.clone(),
            BundleEntry {
                artifact: ArtifactRef {
                    project_id: r.project,
                    artifact_id: r.name,
                    version: r.version,
                    sha256: r.sha256,
                    media_type: r.media_type,
                    size_bytes: r.size as u64,
                    verification_level: VerificationLevel::IntegrityVerified,
                },
                recorded_at: created.clone(),
                kind,
            },
        );
        payloads.insert(path, data);
    }
    let artifact_digests = entries
        .values()
        .map(|entry| entry.artifact.clone())
        .collect();
    let mut dataset_digests = Vec::new();
    // A raw recording is project-private, even when the report and summaries
    // are exported. Replay requires the exact original editions.
    for (dataset, receipt) in results.datasets {
        provenance.push(ProvenanceEdge {
            from: ProvenanceRef {
                source_kind: "dataset".into(),
                source_id: format!("{}@{}", dataset.artifact_id, dataset.version),
                project_id: dataset.project_id.clone(),
                digest: Some(dataset.sha256.clone()),
                tool_version: Some("athena.signal_rms.v1".into()),
                seed: None,
                recorded_at: None,
            },
            to: node(&receipt, "publication"),
        });
        let path = format!("datasets/{}-v{}", dataset.artifact_id, dataset.version);
        dataset_digests.push(dataset.clone());
        entries.insert(
            path,
            BundleEntry {
                artifact: dataset,
                recorded_at: created.clone(),
                kind: EntryKind::Dataset {
                    license: "Private recording. Redistribution rights unspecified.".into(),
                    policy: DatasetInclusionPolicy::NonRedistributableDigestRef {
                        acquisition:
                            "Use the project-local dataset edition matching this SHA-256 digest."
                                .into(),
                    },
                },
            },
        );
    }
    let manifest = BundleManifest {
        reproduction: ReproductionManifest {
            schema_version: 1,
            bundle_id: format!("chat-{}", uuid::Uuid::new_v4()),
            project_id: project.into(),
            created_at: created,
            dataset_digests,
            artifact_digests,
            execution_receipts: vec![],
            environment_spec: BTreeMap::from([("runtime".into(), "Athena T3 chat".into())]),
            includes_secrets: false,
        },
        // The original chat goal may contain private data outside the paper.
        project_metadata: BTreeMap::from([(
            "goal_sha256".into(),
            format!("{:x}", Sha256::digest(goal.as_bytes())),
        )]),
        kernels: vec![],
        packages: BTreeMap::new(),
        seeds: results.seeds,
        parameters: results.parameters,
        expected_metrics: results.metrics,
        receipts: vec![],
        provenance,
        entries,
    };
    let scratch = tempfile::tempdir().map_err(|_| failed())?;
    let target = scratch
        .path()
        .canonicalize()
        .map_err(|_| failed())?
        .join(ARCHIVE);
    BundleSnapshot { manifest, payloads }
        .export(&target)
        .map_err(|_| failed())?;
    research_bundle::read_bounded(&target, MAX_PUBLICATION_BYTES as u64).map_err(|_| failed())
}
