#![forbid(unsafe_code)]

use athena_core::surface::VerificationLevel;
use athena_core::v040::{
    ArtifactRef, ExecutionReceipt, KernelRef, ProvenanceRef, ReproductionManifest,
};
use athena_storage::research_bundle::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const PROJECT: &str = "study-A";
const INPUT: &str = "data/calibration.bin";
const EXTERNAL: &str = "data/controlled.bin";
const OUTPUT: &str = "artifacts/sample-2.bin";
const NOTEBOOK: &str = "notebooks/analysis.json";
const PAPER: &str = "manuscript/paper-2.md";
const DATE: &str = "2026-12-01T00:00:00Z";

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn simulate(mut seed: u64, n: usize, calibration: &[u8]) -> (Vec<u8>, f64) {
    let values: Vec<_> = (0..n)
        .map(|i| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 56) as u8 ^ calibration[i % calibration.len()]
        })
        .collect();
    let mean = values.iter().map(|&b| f64::from(b)).sum::<f64>() / n as f64;
    (values, mean)
}

struct Fixture {
    dir: TempDir,
    m: BundleManifest,
    sources: BTreeMap<String, PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        let node: ProvenanceRef = serde_json::from_value(
            json!({"projectId":PROJECT, "sourceKind":"kernel", "sourceId":"rng", "seed":42}),
        )
        .unwrap();
        let kernel: KernelRef = serde_json::from_value(
            json!({"kernelId":"rng","language":"Rust","runtimeKind":"wasi","version":"1.0"}),
        )
        .unwrap();
        let mut downstream = node.clone();
        downstream.source_kind = "artifact".into();
        downstream.source_id = "sample".into();
        let receipt: ExecutionReceipt = serde_json::from_value(json!({
            "receiptId":"r1", "invocationId":"run1", "projectId":PROJECT, "status":"completed",
            "startedAt":DATE, "finishedAt":DATE, "outputDigests":[], "summary":"Sample produced", "provenance":node
        })).unwrap();
        let mut f = Self {
            dir: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
            sources: BTreeMap::new(),
            m: BundleManifest {
                reproduction: ReproductionManifest {
                    schema_version: 1,
                    project_id: PROJECT.into(),
                    bundle_id: "b1".into(),
                    created_at: DATE.into(),
                    includes_secrets: false,
                    dataset_digests: vec![],
                    artifact_digests: vec![],
                    execution_receipts: vec!["r1".into()],
                    environment_spec: BTreeMap::from([("os".into(), "linux".into())]),
                },
                project_metadata: BTreeMap::from([("title".into(), "Seeded sampling".into())]),
                kernels: vec![kernel],
                packages: BTreeMap::from([("sampler".into(), "1.2".into())]),
                seeds: BTreeMap::from([("sampling".into(), 42)]),
                parameters: BTreeMap::from([("n".into(), json!(32))]),
                receipts: vec![receipt],
                provenance: vec![ProvenanceEdge {
                    from: node,
                    to: downstream,
                }],
                expected_metrics: BTreeMap::new(),
                entries: BTreeMap::new(),
            },
        };
        let input = [4, 6, 5, 8];
        f.add(
            INPUT,
            "calibration",
            1,
            EntryKind::Dataset {
                license: "CC0-1.0".into(),
                policy: DatasetInclusionPolicy::RedistributableEmbed,
            },
            "application/octet-stream",
            &input,
        );
        f.add(
            EXTERNAL,
            "controlled",
            1,
            EntryKind::Dataset {
                license: "Research agreement".into(),
                policy: DatasetInclusionPolicy::NonRedistributableDigestRef {
                    acquisition: "Request accession 123 from the custodian".into(),
                },
            },
            "application/octet-stream",
            b"restricted observations, subject 123",
        );
        let (sample, mean) = simulate(42, 32, &input);
        f.add(
            "artifacts/sample-1.bin",
            "sample",
            1,
            EntryKind::Artifact {
                deterministic: false,
            },
            "application/octet-stream",
            b"prior sample",
        );
        f.add(
            OUTPUT,
            "sample",
            2,
            EntryKind::Artifact {
                deterministic: true,
            },
            "application/octet-stream",
            &sample,
        );
        f.add(
            "manuscript/paper-1.md",
            "paper",
            1,
            EntryKind::Manuscript,
            "text/markdown",
            b"First manuscript.",
        );
        f.add(
            PAPER,
            "paper",
            2,
            EntryKind::Manuscript,
            "text/markdown",
            b"Revised manuscript.",
        );
        f.add(NOTEBOOK,"analysis",1,EntryKind::Notebook,"application/json",&serde_json::to_vec(&json!({
            "notebook_id":"analysis", "project_id":PROJECT, "version":1, "cells":[], "history":[],
        })).unwrap());
        f.m.expected_metrics.insert("mean".into(), mean);
        f.m.receipts[0].output_digests.push(sha(&sample));
        f
    }

    fn add(
        &mut self,
        path: &str,
        id: &str,
        version: u64,
        kind: EntryKind,
        media: &str,
        bytes: &[u8],
    ) {
        let source = self
            .dir
            .path()
            .join(format!("source-{}", self.sources.len()));
        fs::write(&source, bytes).unwrap();
        self.sources.insert(path.into(), source);
        let pin = ArtifactRef {
            artifact_id: id.into(),
            project_id: PROJECT.into(),
            version,
            size_bytes: bytes.len() as u64,
            sha256: sha(bytes),
            media_type: media.into(),
            verification_level: VerificationLevel::IntegrityVerified,
        };
        if matches!(kind, EntryKind::Dataset { .. }) {
            &mut self.m.reproduction.dataset_digests
        } else {
            &mut self.m.reproduction.artifact_digests
        }
        .push(pin.clone());
        self.m.entries.insert(
            path.into(),
            BundleEntry {
                artifact: pin,
                kind,
                recorded_at: format!("2026-12-0{version}T00:00:00Z"),
            },
        );
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn export(&self) -> PathBuf {
        let path = self.path("project.athena");
        export_bundle(&path, &self.m, &self.sources).unwrap();
        path
    }
    fn replace_payload(&mut self, path: &str, bytes: &[u8]) {
        fs::write(&self.sources[path], bytes).unwrap();
        let pin = &mut self.m.entries.get_mut(path).unwrap().artifact;
        pin.sha256 = sha(bytes);
        pin.size_bytes = bytes.len() as u64;
        *self
            .m
            .reproduction
            .artifact_digests
            .iter_mut()
            .find(|p| p.artifact_id == pin.artifact_id && p.version == pin.version)
            .unwrap() = pin.clone();
    }
}

fn approval(path: &Path) -> ImportApproval {
    ImportApproval {
        bundle_sha256: preview_bundle(path).unwrap().bundle_sha256,
    }
}
fn ls(path: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

// Independently assemble hostile, correctly sealed input so exporter checks
// cannot mask a missing check in the untrusted import/preview path.
fn frame(json: &[u8], count: u32, frames: &[Vec<u8>]) -> Vec<u8> {
    let total: u64 = frames.iter().map(|bytes| bytes.len() as u64).sum();
    let mut out = b"ATHENA1\0".to_vec();
    out.extend(1u16.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(total.to_le_bytes());
    out.extend(json);
    for bytes in frames {
        out.extend((bytes.len() as u64).to_le_bytes());
        out.extend(bytes);
    }
    out.extend(Sha256::digest(&out));
    out
}

fn forge(f: &Fixture, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let frames: Vec<_> = f
        .sources
        .iter()
        .filter(|(path, _)| path.as_str() != EXTERNAL)
        .map(|(_, source)| fs::read(source).unwrap())
        .collect();
    let mut m = serde_json::to_value(&f.m).unwrap();
    edit(&mut m);
    m.sort_all_objects();
    frame(
        &serde_json::to_vec(&m).unwrap(),
        m["entries"].as_object().unwrap().len() as u32,
        &frames,
    )
}

fn rejected(f: &Fixture, bytes: &[u8]) {
    let path = f.path("hostile.athena");
    let ws = f.path("empty");
    fs::create_dir_all(&ws).unwrap();
    fs::write(&path, bytes).unwrap();
    assert!(preview_bundle(&path).is_err());
    assert!(import_bundle_atomic(
        &path,
        &ws,
        PROJECT,
        &ImportApproval {
            bundle_sha256: sha(bytes)
        }
    )
    .is_err());
    assert!(ls(&ws).is_empty());
}

#[test]
fn export_preview_and_atomic_import_into_fresh_workspace() {
    let f = Fixture::new();
    let path = f.export();
    let wire = fs::read(&path).unwrap();
    assert_eq!(forge(&f, |_| {}), wire);
    let other = f.path("second.athena");
    export_bundle(&other, &f.m, &f.sources).unwrap();
    assert_eq!(fs::read(other).unwrap(), wire);
    let before = ls(f.dir.path());
    let p = preview_bundle(&path).unwrap();
    assert_eq!(ls(f.dir.path()), before);
    assert_eq!(p.manifest, f.m);
    assert_eq!(
        (
            p.embedded_count,
            p.notebook_count,
            p.manuscript_versions,
            p.artifact_versions
        ),
        (6, 1, 2, 2)
    );
    assert_eq!(p.external_datasets, [EXTERNAL]);
    assert_eq!(
        p.licenses.into_iter().collect::<Vec<_>>(),
        ["CC0-1.0", "Research agreement"]
    );
    assert_eq!(p.bundle_sha256, sha(&wire));
    let ws = f.path("workspace");
    let dest = import_bundle_atomic(&path, &ws, PROJECT, &approval(&path)).unwrap();
    assert_eq!(dest, ws.join(PROJECT));
    assert_eq!(ls(&ws), [PROJECT]);
    let manifest: BundleManifest =
        serde_json::from_slice(&fs::read(dest.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest, f.m);
    let mut total = 0;
    for (name, entry) in manifest.entries {
        if name == EXTERNAL {
            assert!(!dest.join(name).exists());
            continue;
        }
        let bytes = fs::read(dest.join(&name)).unwrap();
        assert_eq!(bytes, fs::read(&f.sources[&name]).unwrap());
        assert_eq!(entry.artifact.sha256, sha(&bytes));
        assert_eq!(entry.artifact.size_bytes, bytes.len() as u64);
        total += entry.artifact.size_bytes;
    }
    assert_eq!(p.total_uncompressed_bytes, total);
    assert!(import_bundle_atomic(&path, &ws, PROJECT, &approval(&path)).is_err());
}

#[test]
fn numerical_reproduction_verifies_imported_bundle() {
    let f = Fixture::new();
    let path = f.export();
    let dest =
        import_bundle_atomic(&path, &f.path("workspace"), PROJECT, &approval(&path)).unwrap();
    let m: BundleManifest =
        serde_json::from_slice(&fs::read(dest.join("manifest.json")).unwrap()).unwrap();
    let (output, mean) = simulate(
        m.seeds["sampling"],
        m.parameters["n"].as_u64().unwrap() as usize,
        &fs::read(dest.join(INPUT)).unwrap(),
    );
    let mut outputs = BTreeMap::from([(OUTPUT.to_string(), output)]);
    let mut metrics = BTreeMap::from([("mean".to_string(), mean)]);
    let exact = NumericalTolerance::default();
    let audit = verify_reproduction(&m, &metrics, &outputs, exact).unwrap();
    assert!(audit.passed && audit.artifacts[OUTPUT].passed && audit.metrics["mean"].passed);
    metrics.insert("mean".into(), mean + 0.000001);
    assert!(
        !verify_reproduction(&m, &metrics, &outputs, exact)
            .unwrap()
            .passed
    );
    for tolerance in [
        NumericalTolerance {
            absolute: 1e-5,
            relative: 0.0,
        },
        NumericalTolerance {
            absolute: 0.0,
            relative: 1e-6,
        },
    ] {
        assert!(
            verify_reproduction(&m, &metrics, &outputs, tolerance)
                .unwrap()
                .passed
        );
    }
    outputs.get_mut(OUTPUT).unwrap()[0] ^= 1;
    metrics.insert("mean".into(), f64::NAN);
    let drift = verify_reproduction(&m, &metrics, &outputs, exact).unwrap();
    assert!(!drift.passed && !drift.artifacts[OUTPUT].passed && !drift.metrics["mean"].passed);
    let missing = verify_reproduction(&m, &BTreeMap::new(), &BTreeMap::new(), exact).unwrap();
    assert!(
        !missing.passed
            && missing.metrics["mean"].actual.is_none()
            && missing.artifacts[OUTPUT].actual.is_none()
    );
    assert!(verify_reproduction(
        &m,
        &metrics,
        &outputs,
        NumericalTolerance {
            absolute: f64::INFINITY,
            relative: 0.0
        }
    )
    .is_err());
}

#[test]
fn tampered_bundle_header_manifest_or_payload_is_rejected() {
    let f = Fixture::new();
    let wire = fs::read(f.export()).unwrap();
    let title = wire.windows(6).position(|w| w == b"Seeded").unwrap();
    for offset in [0, 8, 10, 14, 18, title, wire.len() - 33, wire.len() - 1] {
        let mut changed = wire.clone();
        changed[offset] ^= 1;
        rejected(&f, &changed);
    }
    let mut resealed = wire[..wire.len() - 32].to_vec();
    *resealed.last_mut().unwrap() ^= 1;
    resealed.extend(Sha256::digest(&resealed));
    rejected(&f, &resealed);
    rejected(&f, &wire[..wire.len() - 1]);
    rejected(&f, &[wire, vec![7]].concat());
}

#[test]
fn path_traversal_and_absolute_paths_are_rejected() {
    let f = Fixture::new();
    for name in [
        "../escape",
        "/tmp/escape",
        "a/../../b",
        "C:/x",
        "D:x",
        "a\\b",
        "a\0b",
        "a//b",
        "a/./b",
        "NUL.txt",
        "manifest.json/x",
        "artifacts",
        "Artifacts/new.bin",
        "DATA/CALIBRATION.BIN",
    ] {
        let bytes = forge(&f, |m| {
            let e = m["entries"].as_object_mut().unwrap().remove(PAPER).unwrap();
            m["entries"][name] = e;
        });
        rejected(&f, &bytes);
    }
    let m = serde_json::to_value(&f.m).unwrap();
    let value = serde_json::to_string(&m["entries"][PAPER]).unwrap();
    let needle = format!("\"{PAPER}\":{value}");
    let json = serde_json::to_string(&m)
        .unwrap()
        .replace(&needle, &format!("{needle},{needle}"));
    assert!(json.matches(&needle).count() == 2);
    let frames: Vec<_> = f
        .sources
        .iter()
        .filter(|(p, _)| p.as_str() != EXTERNAL)
        .map(|(_, p)| fs::read(p).unwrap())
        .collect();
    rejected(&f, &frame(json.as_bytes(), 7, &frames));
}

#[test]
fn archive_bomb_entry_and_total_byte_caps_are_rejected_before_allocation() {
    let f = Fixture::new();
    let path = f.export();
    let p = preview_bundle(&path).unwrap();
    let caps = BundleLimits::default();
    for limit in [
        BundleLimits {
            max_entry_bytes: 2,
            ..caps
        },
        BundleLimits {
            max_entries: 6,
            ..caps
        },
        BundleLimits {
            max_total_bytes: p.total_uncompressed_bytes - 1,
            ..caps
        },
        BundleLimits {
            max_expansion_ratio: 0,
            ..caps
        },
    ] {
        assert!(preview_bundle_with_limits(&path, limit).is_err());
    }
    let original = fs::read(&path).unwrap();
    for (pos, len) in [(10, 4), (14, 4), (18, 8)] {
        let mut bytes = original.clone();
        bytes[pos..pos + len].fill(0xff);
        rejected(&f, &bytes);
    }
    let start = 26 + u32::from_le_bytes(original[14..18].try_into().unwrap()) as usize;
    for size in [0, u64::MAX] {
        let mut bytes = original.clone();
        bytes[start..start + 8].copy_from_slice(&size.to_le_bytes());
        rejected(&f, &bytes);
    }
    rejected(
        &f,
        &forge(&f, |m| {
            m["entries"][OUTPUT]["artifact"]["sizeBytes"] = json!(u64::MAX);
            for a in m["reproduction"]["artifactDigests"].as_array_mut().unwrap() {
                if a["artifactId"] == "sample" && a["version"] == 2 {
                    a["sizeBytes"] = json!(u64::MAX);
                }
            }
        }),
    );
}

#[test]
fn cross_project_reference_inside_bundle_is_rejected() {
    let mut f = Fixture::new();
    for ptr in [
        "/provenance/0/from/projectId",
        "/provenance/0/to/projectId",
        "/receipts/0/projectId",
        "/receipts/0/provenance/projectId",
        "/reproduction/artifactDigests/0/projectId",
        "/reproduction/datasetDigests/0/projectId",
    ] {
        rejected(
            &f,
            &forge(&f, |m| *m.pointer_mut(ptr).unwrap() = json!("foreign")),
        );
    }
    for path in [NOTEBOOK, OUTPUT] {
        f.replace_payload(
            path,
            br#"{"history":[{"project_id":"foreign","project_id":"study-A"}]}"#,
        );
        rejected(&f, &forge(&f, |_| {}));
        f.replace_payload(path, br#"{"projectId":"study-A"}"#);
    }
    let path = f.export();
    assert!(
        import_bundle_atomic(&path, &f.path("workspace"), "foreign", &approval(&path)).is_err()
    );
    assert!(!f.path("workspace").exists());
}

#[test]
fn secret_exclusion_blocks_api_keys_tokens_and_private_keys() {
    let mut f = Fixture::new();
    let path = f.path("export.athena");
    for marker in [
        ["sk", "-example"].concat(),
        ["ghp", "_example"].concat(),
        ["AIza", "Example"].concat(),
        ["Bearer ", "example"].concat(),
        "ANTHROPIC_API_KEY".into(),
        "OPENAI_API_KEY".into(),
        "AWS_SECRET_ACCESS_KEY".into(),
        ["-----BEGIN ", "RSA PRIVATE KEY-----"].concat(),
        ["-----BEGIN ", "PRIVATE KEY-----"].concat(),
        ["-----BEGIN ", "OPENSSH PRIVATE KEY-----"].concat(),
        ["ssh-ed25519 ", "AAAAexample"].concat(),
        ["ssh://user:", "example@host/path"].concat(),
        ["access_token=", "example"].concat(),
        "refresh_token".into(),
        ["gho", "_example"].concat(),
        ["ya29", ".example"].concat(),
        ["eyJ", "hbGciOi.example"].concat(),
        ["Authorization: Basic ", "example"].concat(),
    ] {
        f.m.project_metadata
            .insert("comment".into(), marker.clone());
        let err = export_bundle(&path, &f.m, &f.sources).unwrap_err();
        assert!(!err.to_string().contains(&marker));
        assert!(!path.exists());
    }
    f.m.project_metadata.clear();
    f.m.reproduction
        .environment_spec
        .insert("OPENAI_API_KEY".into(), "example".into());
    assert!(export_bundle(&path, &f.m, &f.sources).is_err());
    f.m.reproduction.environment_spec.clear();
    f.m.receipts[0].summary = ["Bearer ", "example"].concat();
    assert!(export_bundle(&path, &f.m, &f.sources).is_err());
    rejected(&f, &forge(&f, |_| {}));
    f.m.receipts[0].summary.clear();
    let token = ["ghp", "_example"].concat();
    for (name, bytes) in [
        (PAPER, format!("private: {token}").into_bytes()),
        (
            NOTEBOOK,
            [
                br#"{"cells":[{"text":"\u0073k"#.as_slice(),
                br#"-example"}]}"#,
            ]
            .concat(),
        ),
        (OUTPUT, [b"\xff\0".as_slice(), token.as_bytes()].concat()),
    ] {
        f.replace_payload(name, &bytes);
        assert!(export_bundle(&path, &f.m, &f.sources).is_err());
        assert!(!path.exists());
        rejected(&f, &forge(&f, |_| {}));
        f.replace_payload(name, b"{}");
    }
}

#[test]
fn secret_exclusion_recognizes_gitlab_github_and_slack_tokens_in_binary_payloads() {
    let mut f = Fixture::new();
    let path = f.path("export.athena");
    for token in [
        ["glpat", "-synthetic"].concat(),
        ["github_pat", "_synthetic"].concat(),
        ["xoxb", "-synthetic"].concat(),
        ["xoxp", "-synthetic"].concat(),
    ] {
        f.replace_payload(OUTPUT, &[&b"\xff\0"[..], token.as_bytes()].concat());
        let err = export_bundle(&path, &f.m, &f.sources).unwrap_err();
        assert!(err.to_string().contains("Credential marker"));
        assert!(!err.to_string().contains(&token));
        assert!(!path.exists());
        rejected(&f, &forge(&f, |_| {}));
    }
}

#[test]
fn non_redistributable_dataset_exports_digest_only_and_verifies_external_copy() {
    let mut f = Fixture::new();
    let path = f.export();
    let bytes = fs::read(&path).unwrap();
    let restricted = fs::read(&f.sources[EXTERNAL]).unwrap();
    assert!(!bytes.windows(restricted.len()).any(|s| s == restricted));
    let preview = preview_bundle(&path).unwrap();
    let entry = &preview.manifest.entries[EXTERNAL];
    assert_eq!(entry.artifact.sha256, sha(&restricted));
    assert_eq!(entry.artifact.size_bytes, restricted.len() as u64);
    assert!(
        matches!(&entry.kind, EntryKind::Dataset {license, policy:DatasetInclusionPolicy::NonRedistributableDigestRef {acquisition}} if license=="Research agreement" && acquisition.contains("123"))
    );
    let ws = f.path("workspace");
    let root = import_bundle_atomic(&path, &ws, PROJECT, &approval(&path)).unwrap();
    assert!(!root.join(EXTERNAL).exists());
    verify_external_dataset(entry, &f.sources[EXTERNAL]).unwrap();
    let alias = "artifacts/alias.bin";
    f.add(
        alias,
        "alias",
        1,
        EntryKind::Artifact {
            deterministic: false,
        },
        "application/octet-stream",
        &restricted,
    );
    assert!(export_bundle(&f.path("alias.athena"), &f.m, &f.sources).is_err());
    f.m.entries.remove(alias);
    f.sources.remove(alias);
    f.m.reproduction.artifact_digests.pop();
    for wrong in [vec![0; restricted.len()], vec![0; restricted.len() - 1]] {
        fs::write(&f.sources[EXTERNAL], wrong).unwrap();
        assert!(verify_external_dataset(entry, &f.sources[EXTERNAL]).is_err());
        assert!(export_bundle(&f.path("bad-copy.athena"), &f.m, &f.sources).is_err());
        assert!(!f.path("bad-copy.athena").exists());
    }
}

#[test]
fn interrupted_import_leaves_zero_partial_files_and_recovers_cleanly() {
    let f = Fixture::new();
    let path = f.export();
    let ws = f.path("workspace");
    fs::create_dir(&ws).unwrap();
    fs::write(ws.join("existing"), b"previous work").unwrap();
    let approved = approval(&path);
    let err = import_bundle_atomic_with_hook(&path, &ws, PROJECT, &approved, |n| {
        assert!(!ws.join(PROJECT).exists());
        if n == 2 {
            return Err(io::Error::other("injected interruption"));
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(err.to_string(), "injected interruption");
    assert_eq!(ls(&ws), ["existing"]);
    assert_eq!(fs::read(ws.join("existing")).unwrap(), b"previous work");
    import_bundle_atomic(&path, &ws, PROJECT, &approved).unwrap();
    assert_eq!(ls(&ws), ["existing", PROJECT]);
}

#[test]
fn import_requires_matching_explicit_approval_digest() {
    let mut f = Fixture::new();
    let path = f.export();
    let approved = approval(&path);
    f.m.seeds.insert("sampling".into(), 43);
    let changed = f.path("changed.athena");
    export_bundle(&changed, &f.m, &f.sources).unwrap();
    fs::copy(&changed, &path).unwrap();
    for denial in [
        approved,
        ImportApproval {
            bundle_sha256: String::new(),
        },
    ] {
        assert!(import_bundle_atomic(&path, &f.path("workspace"), PROJECT, &denial).is_err());
        assert!(!f.path("workspace").exists());
    }
    import_bundle_atomic(&path, &f.path("workspace"), PROJECT, &approval(&path)).unwrap();
}

#[test]
fn staged_bytes_and_manifest_are_reread_before_publication() {
    let f = Fixture::new();
    let path = f.export();
    let approved = approval(&path);
    let ws = f.path("workspace");
    for name in ["manifest.json", "artifacts/sample-1.bin", "unlisted.bin"] {
        let err = import_bundle_atomic_with_hook(&path, &ws, PROJECT, &approved, |n| {
            if n == 2 {
                let stage = ws.join(
                    ls(&ws)
                        .into_iter()
                        .find(|p| p.starts_with(".athena-import-staging-"))
                        .unwrap(),
                );
                fs::write(stage.join(name), b"changed")?;
            }
            Ok(())
        });
        assert!(err.is_err());
        assert!(ls(&ws).is_empty());
    }
}

#[test]
fn crash_recovery_discards_abandoned_stage_after_process_exit() {
    const CHILD: &str = "ATHENA_BUNDLE_TEST_CRASH_ROOT";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let path = root.join("project.athena");
        import_bundle_atomic_with_hook(
            &path,
            &root.join("workspace"),
            PROJECT,
            &approval(&path),
            |n| {
                if n == 2 {
                    std::process::exit(86);
                } // Skip every Rust destructor.
                Ok(())
            },
        )
        .unwrap();
        panic!("missed crash injection");
    }
    let f = Fixture::new();
    let path = f.export();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_recovery_discards_abandoned_stage_after_process_exit",
        ])
        .env(CHILD, f.dir.path())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(86));
    let ws = f.path("workspace");
    let abandoned = ls(&ws);
    assert_eq!(abandoned.len(), 1);
    assert!(abandoned[0].starts_with(".athena-import-staging-"));
    fs::write(ws.join(&abandoned[0]).join("stale"), b"abandoned").unwrap();
    let root = import_bundle_atomic(&path, &ws, PROJECT, &approval(&path)).unwrap();
    assert_eq!(ls(&ws), [PROJECT]);
    assert!(!root.join("stale").exists());
}

#[test]
fn concurrent_import_cannot_clean_an_active_stage() {
    let f = Fixture::new();
    let path = f.export();
    let ws = f.path("workspace");
    let approved = approval(&path);
    import_bundle_atomic_with_hook(&path, &ws, PROJECT, &approved, |n| {
        if n == 1 {
            assert!(import_bundle_atomic(&path, &ws, PROJECT, &approved).is_err());
            assert!(!ws.join(PROJECT).exists());
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(ls(&ws), [PROJECT]);
}

#[cfg(unix)]
#[test]
fn symlinks_in_workspace_ancestry_and_staging_are_rejected() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let path = f.export();
    let approved = approval(&path);
    let ws = f.path("workspace");
    let outside = f.path("outside");
    fs::create_dir_all(ws.join("existing")).unwrap();
    fs::create_dir(&outside).unwrap();
    symlink(&outside, ws.join("existing/deep-link")).unwrap();
    assert!(import_bundle_atomic(&path, &ws, PROJECT, &approved).is_err());
    assert_eq!(ls(&ws), ["existing"]);
    fs::remove_file(ws.join("existing/deep-link")).unwrap();
    let linked = f.path("alias");
    symlink(&ws, &linked).unwrap();
    for target in [&linked, &linked.join("new-workspace")] {
        assert!(import_bundle_atomic(&path, target, PROJECT, &approved).is_err());
    }
    assert!(
        import_bundle_atomic_with_hook(&path, &ws, PROJECT, &approved, |n| {
            if n == 1 {
                let stage = ls(&ws)
                    .into_iter()
                    .find(|p| p.starts_with(".athena-import-staging-"))
                    .unwrap();
                symlink(&outside, ws.join(stage).join("data"))?;
            }
            Ok(())
        })
        .is_err()
    );
    assert!(ls(&outside).is_empty());
    assert_eq!(ls(&ws), ["existing"]);
}

#[test]
fn manifest_pins_receipts_and_wire_schema_must_agree() {
    let f = Fixture::new();
    for ptr in [
        "/reproduction/artifactDigests/0/sha256",
        "/reproduction/executionReceipts/0",
        "/entries/data~1controlled.bin/kind/license",
    ] {
        rejected(&f, &forge(&f, |m| *m.pointer_mut(ptr).unwrap() = json!("")));
    }
    rejected(
        &f,
        &forge(&f, |m| m["reproduction"]["includesSecrets"] = json!(true)),
    );
    rejected(
        &f,
        &forge(&f, |m| m["reproduction"]["schemaVersion"] = json!(2)),
    );
    rejected(
        &f,
        &forge(&f, |m| {
            m["entries"][EXTERNAL]["kind"]["policy"]["rawBytes"] = json!([42])
        }),
    );
}

#[cfg(unix)]
#[test]
fn source_parent_and_staged_leaf_replacements_cannot_redirect_io() {
    use std::os::unix::fs::symlink;
    let mut f = Fixture::new();
    let bundle = f.export();
    let original = f.sources[OUTPUT].clone();
    let alias = f.path("source-alias");
    symlink(original.parent().unwrap(), &alias).unwrap();
    f.sources
        .insert(OUTPUT.into(), alias.join(original.file_name().unwrap()));
    assert!(export_bundle(&f.path("alias.athena"), &f.m, &f.sources).is_err());
    let leaf = f.path("leaf");
    symlink(original, &leaf).unwrap();
    f.sources.insert(OUTPUT.into(), leaf);
    assert!(export_bundle(&f.path("alias.athena"), &f.m, &f.sources).is_err());

    let workspace = f.path("workspace");
    let outside = f.path("sentinel");
    fs::write(&outside, b"intact").unwrap();
    let result =
        import_bundle_atomic_with_hook(&bundle, &workspace, PROJECT, &approval(&bundle), |n| {
            if n == 1 {
                let stage = fs::read_dir(&workspace)?.next().unwrap()?.path();
                let second =
                    f.m.entries
                        .keys()
                        .filter(|k| k.as_str() != EXTERNAL)
                        .nth(1)
                        .unwrap();
                symlink(&outside, stage.join(second))?;
            }
            Ok(())
        });
    assert!(result.is_err());
    assert_eq!(fs::read(outside).unwrap(), b"intact");
    assert!(ls(&workspace).is_empty());
}
