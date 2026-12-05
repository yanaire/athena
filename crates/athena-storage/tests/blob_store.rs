use athena_core::{surface::VerificationLevel, v040::ArtifactRef};
use athena_storage::{blob_store::CHUNK_BYTES, BlobRef, ScientificBlobStore, StoreQuota};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use tempfile::{tempdir, TempDir};

static RUN: AtomicBool = AtomicBool::new(false);
const MIB: u64 = 1 << 20;
const GIB: u64 = 1024 * MIB;

struct TestRoot {
    _parent: TempDir,
    path: PathBuf,
}

impl TestRoot {
    fn path(&self) -> &Path {
        &self.path
    }
}

fn fresh(quota: StoreQuota) -> (TestRoot, ScientificBlobStore) {
    let parent = tempdir().unwrap();
    let path = parent.path().join("private");
    let store = ScientificBlobStore::open(&path, quota).unwrap();
    (
        TestRoot {
            _parent: parent,
            path,
        },
        store,
    )
}

fn put(store: &ScientificBlobStore, project: &str, bytes: &[u8]) -> BlobRef {
    store
        .import(project, "application/octet-stream", bytes, &RUN)
        .unwrap()
}

#[test]
fn dataset_restore_preserves_gaps_and_rolls_back_conflicts() {
    let (_dir, store) = fresh(StoreQuota::default());
    let blob = put(&store, "origin", b"observations");
    let mut pin = ArtifactRef {
        project_id: "receiving".into(),
        artifact_id: "sampling".into(),
        version: 3,
        sha256: blob.sha256,
        size_bytes: blob.size_bytes,
        media_type: blob.media_type,
        verification_level: VerificationLevel::IntegrityVerified,
    };
    let registry = store.registry();
    let restored = registry
        .restore_edition(&pin, None, &b"observations"[..], &RUN)
        .unwrap();
    assert_eq!(restored.version, 3);
    assert!(registry.get("receiving", "sampling", 1).is_err());
    let different = put(&store, "origin", b"different");
    pin.sha256 = different.sha256;
    pin.size_bytes = different.size_bytes;
    let conflict = registry
        .restore_edition(&pin, None, &b"different"[..], &RUN)
        .unwrap_err();
    assert_eq!(conflict.code, "bundle_dataset_conflict");
    assert!(store.metadata("receiving", &pin.sha256).is_err());
    assert_eq!(registry.get("receiving", "sampling", 3).unwrap(), restored);
    assert_eq!(
        registry
            .register("receiving", "sampling", &restored.blob.sha256)
            .unwrap()
            .version,
        4
    );
}

fn matching(root: &Path, prefix: &str) -> Vec<PathBuf> {
    fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect()
}

struct Synthetic(u64);
impl Read for Synthetic {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(buf.len() <= CHUNK_BYTES);
        let n = (GIB - self.0).min(MIB - self.0 % MIB).min(buf.len() as u64) as usize;
        buf[..n].fill((self.0 / MIB % 251) as u8);
        self.0 += n as u64;
        Ok(n)
    }
}

#[cfg(target_os = "linux")]
fn peak_kib() -> u64 {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "run in --release for full 128 MiB / 1 GiB benchmark"
)]
fn real_gib_stream_import_ranges_and_verification() {
    let (_dir, store) = fresh(StoreQuota::default());
    #[cfg(target_os = "linux")]
    let initial = peak_kib();
    let blob = store
        .import("scope", "application/octet-stream", Synthetic(0), &RUN)
        .unwrap();
    assert_eq!(blob.size_bytes, GIB);
    // Independently computed for 1024 successive 1 MiB blocks filled with index % 251.
    assert_eq!(
        blob.sha256,
        "3d4f5e43b42cc2bb6a18381a696d0ebf4d8baf6644c9e5fd7a1e357b56eced56"
    );
    for offset in [0, GIB / 2 - 13, GIB - 32] {
        assert_eq!(
            store.read_range("scope", &blob.sha256, offset, 32).unwrap(),
            (offset..offset + 32)
                .map(|i| (i / MIB % 251) as u8)
                .collect::<Vec<_>>()
        );
    }
    store.verify("scope", &blob.sha256, &RUN).unwrap();
    #[cfg(target_os = "linux")]
    assert!(
        peak_kib().saturating_sub(initial) < 96 * 1024,
        "resident memory grew by more than 96 MiB"
    );
}

// A full chunk is already on disk before the callback runs.
struct AfterChunk<F>(Option<F>, bool);
impl<F: FnOnce() -> io::Result<()>> Read for AfterChunk<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.1 {
            self.1 = true;
            buf.fill(7);
            return Ok(buf.len());
        }
        if let Some(action) = self.0.take() {
            action()?;
        }
        Ok(0)
    }
}

#[test]
fn cancellation_discards_staging_and_partial_publication() {
    let (dir, store) = fresh(StoreQuota::default());
    let cancel = AtomicBool::new(false);
    let input = AfterChunk(
        Some(|| {
            assert_eq!(
                matching(dir.path(), ".athena-stage-")[0].metadata()?.len(),
                CHUNK_BYTES as u64
            );
            cancel.store(true, Ordering::Release);
            Ok(())
        }),
        false,
    );
    assert_eq!(
        store.import("a", "x", input, &cancel).unwrap_err().code,
        "blob_cancelled"
    );
    assert!(matching(dir.path(), ".athena-stage-").is_empty());
    assert!(matching(dir.path(), "blob-").is_empty());
    assert_eq!(store.collect_garbage("a").unwrap(), 0);
    put(&store, "a", b"retry");
}

#[test]
fn concurrent_reader_sees_committed_blob_and_gc_preserves_active_import() {
    let (dir, store) = fresh(StoreQuota::default());
    let old = put(&store, "a", b"visible");
    let other = ScientificBlobStore::open(dir.path(), StoreQuota::default()).unwrap();
    let (started, wait) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    std::thread::scope(|scope| {
        let import = scope.spawn(move || {
            let input = AfterChunk(
                Some(move || {
                    started.send(()).unwrap();
                    paused
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap();
                    Ok(())
                }),
                false,
            );
            other.import("a", "x", input, &RUN).unwrap()
        });
        wait.recv().unwrap();
        let gc = scope.spawn(|| store.collect_garbage("b").unwrap());
        assert_eq!(
            store.read_range("a", &old.sha256, 0, 7).unwrap(),
            b"visible"
        );
        assert_eq!(matching(dir.path(), ".athena-stage-").len(), 1);
        resume.send(()).unwrap();
        let blob = import.join().unwrap();
        assert_eq!(gc.join().unwrap(), 0);
        assert_eq!(store.read_range("a", &blob.sha256, 0, 3).unwrap(), [7; 3]);
    });
}

#[test]
fn project_and_global_quota_failures_clean_up_and_allow_retry() {
    let (dir, store) = fresh(StoreQuota {
        per_project_bytes: Some(CHUNK_BYTES as u64),
        store_bytes: Some(CHUNK_BYTES as u64 + 3),
    });
    let input = io::repeat(1).take(CHUNK_BYTES as u64 + 1);
    assert_eq!(
        store.import("a", "x", input, &RUN).unwrap_err().code,
        "blob_quota"
    );
    assert!(matching(dir.path(), ".athena-stage-").is_empty());
    assert!(matching(dir.path(), "blob-").is_empty());
    put(&store, "a", &vec![0; CHUNK_BYTES]);
    assert_eq!(
        store.import("b", "x", &b"four"[..], &RUN).unwrap_err().code,
        "blob_quota"
    );
    put(&store, "b", b"yes");
    assert_eq!(store.collect_garbage("a").unwrap(), 1);
    put(&store, "a", b"recovered");
}

#[test]
fn registry_history_pins_every_version_across_collection_and_restart() {
    let (dir, store) = fresh(StoreQuota::default());
    let first = put(&store, "a", b"one");
    let second = put(&store, "a", b"two");
    let orphan = put(&store, "a", b"collect me");
    assert_eq!(first, put(&store, "a", b"one"));
    let v1 = store
        .registry()
        .register("a", "signal", &first.sha256)
        .unwrap();
    let v2 = store
        .registry()
        .register("a", "signal", &second.sha256)
        .unwrap();
    assert_eq!((v1.version, v2.version), (1, 2));
    assert_eq!(store.collect_garbage("a").unwrap(), 1);
    assert!(store.read_range("a", &orphan.sha256, 0, 0).is_err());
    assert_eq!(matching(dir.path(), "blob-").len(), 2);
    drop(store);
    let stage = dir.path().join(".athena-stage-0123456789abcdef");
    let unpublished = dir
        .path()
        .join(format!("blob-{}-{}", "0".repeat(64), "1".repeat(64)));
    fs::write(&stage, b"interrupted").unwrap();
    fs::write(&unpublished, b"renamed before commit").unwrap();
    fs::write(dir.path().join("notes"), b"unmanaged").unwrap();
    let store = ScientificBlobStore::open(dir.path(), StoreQuota::default()).unwrap();
    assert!(!stage.exists() && !unpublished.exists());
    assert!(dir.path().join("notes").exists());
    assert_eq!(store.registry().get("a", "signal", 1).unwrap(), v1);
    assert_eq!(store.registry().get("a", "signal", 2).unwrap(), v2);
    for blob in [first, second] {
        store.verify("a", &blob.sha256, &RUN).unwrap();
    }
    let db = rusqlite::Connection::open(dir.path().join("registry.sqlite")).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        1
    );
}

#[test]
fn identifiers_and_project_membership_bound_access() {
    let (_dir, store) = fresh(StoreQuota::default());
    let blob = put(&store, "A", b"secret");
    for project in ["a", "other", "../../etc", "/tmp", "a/b", "a\\b", "", ".."] {
        assert!(store.read_range(project, &blob.sha256, 0, 6).is_err());
        assert!(store
            .registry()
            .register(project, "test", &blob.sha256)
            .is_err());
        assert!(store.restore(project, &blob, &b"secret"[..], &RUN).is_err());
    }
    for sha in [
        "../registry.sqlite",
        "/etc/passwd",
        "a",
        &"f".repeat(65),
        &"A".repeat(64),
    ] {
        assert!(store.read_range("A", sha, 0, 0).is_err());
    }
    assert!(store.import("../a", "x", io::empty(), &RUN).is_err());
    assert_eq!(store.collect_garbage("a").unwrap(), 0);
    assert_eq!(
        store.read_range("A", &blob.sha256, 0, 6).unwrap(),
        b"secret"
    );
}

#[cfg(unix)]
#[test]
fn symbolic_links_and_hard_links_cannot_supply_payloads() {
    use std::os::unix::fs::symlink;
    let (dir, store) = fresh(StoreQuota::default());
    let blob = put(&store, "p", b"valid");
    let path = matching(dir.path(), "blob-").pop().unwrap();
    let host = tempfile::NamedTempFile::new().unwrap();
    fs::write(host.path(), b"other").unwrap();
    fs::remove_file(&path).unwrap();
    symlink(host.path(), &path).unwrap();
    assert!(store.backup("p", &blob.sha256, io::sink(), &RUN).is_err());
    assert!(store.read_range("p", &blob.sha256, 0, 5).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(host.path(), &path).unwrap();
    assert!(store.read_range("p", &blob.sha256, 0, 5).is_err());
    assert_eq!(store.collect_garbage("p").unwrap(), 1);
    assert_eq!(fs::read(host.path()).unwrap(), b"other");
    symlink(dir.path(), dir.path().join("alias")).unwrap();
    assert!(ScientificBlobStore::open(&dir.path().join("alias"), StoreQuota::default()).is_err());
}

#[test]
fn backup_restore_detects_corruption_and_preserves_metadata() {
    let (dir, source) = fresh(StoreQuota::default());
    let (target_dir, target) = fresh(StoreQuota::default());
    let bytes = b"id,voltage\n1,0.5\n";
    let blob = source.import("lab", "text/csv", &bytes[..], &RUN).unwrap();
    let mut backup = Vec::new();
    assert_eq!(
        source
            .backup("lab", &blob.sha256, &mut backup, &RUN)
            .unwrap(),
        blob
    );
    for corrupt in [&backup[1..], &b"id,voltage\n1,0.4\n"[..]] {
        assert_eq!(
            target
                .restore("lab", &blob, corrupt, &RUN)
                .unwrap_err()
                .code,
            "blob_integrity"
        );
        assert!(matching(target_dir.path(), "blob-").is_empty());
    }
    assert_eq!(
        target.restore("lab", &blob, &backup[..], &RUN).unwrap(),
        blob
    );
    assert_eq!(
        target.read_range("lab", &blob.sha256, 11, 6).unwrap(),
        b"1,0.5\n"
    );
    fs::write(&matching(dir.path(), "blob-")[0], vec![0; bytes.len()]).unwrap();
    assert_eq!(
        source
            .read_range("lab", &blob.sha256, 0, 1)
            .unwrap_err()
            .code,
        "blob_integrity"
    );
    assert_eq!(
        source.verify("lab", &blob.sha256, &RUN).unwrap_err().code,
        "blob_integrity"
    );
}

#[test]
fn windows_are_bounded_and_cancellable_including_at_eof() {
    let (_dir, store) = fresh(StoreQuota::default());
    let blob = put(&store, "a", b"");
    assert!(store
        .read_range("a", &blob.sha256, 0, 0)
        .unwrap()
        .is_empty());
    for (offset, len) in [(0, CHUNK_BYTES + 1), (u64::MAX, 1), (1, 0), (0, 1)] {
        assert!(store.read_range("a", &blob.sha256, offset, len).is_err());
    }
    assert_eq!(
        store
            .read_range_cancellable("a", &blob.sha256, 0, 0, &AtomicBool::new(true))
            .unwrap_err()
            .code,
        "blob_cancelled"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn staging_write_failure_rolls_back_and_store_remains_writable() {
    // Isolate an OS-enforced file-size limit from the parallel test runner.
    // Ignoring SIGXFSZ makes the staging write return EFBIG after a partial file.
    const CHILD: &str = "ATHENA_TEST_LIMIT_BLOB_SIZE";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new("sh")
            .args(["-c", r#"trap '' XFSZ && ulimit -f 1024 && exec "$@""#, "sh"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "staging_write_failure_rolls_back_and_store_remains_writable",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let (dir, store) = fresh(StoreQuota::default());
    let original = put(&store, "p", b"registered");
    store
        .registry()
        .register("p", "known", &original.sha256)
        .unwrap();
    let err = store
        .import("p", "x", io::repeat(9).take(2 * MIB), &RUN)
        .unwrap_err();
    assert_eq!(err.code, "blob_io");
    let root = dir.path();
    assert!(matching(root, ".athena-stage-").is_empty());
    assert_eq!(matching(root, "blob-").len(), 1);
    store.verify("p", &original.sha256, &RUN).unwrap();
    put(&store, "p", b"retry");
}
