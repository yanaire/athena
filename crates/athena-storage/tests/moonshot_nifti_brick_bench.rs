#![forbid(unsafe_code)]
use athena_storage::{
    nifti_brick::{build, BrickRef, BrickVolume, Datatype, Slice},
    BlobRef, ScientificBlobStore, StoreQuota,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufWriter, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const PROJECT: &str = "atlas";
const N: usize = 256;
const SAMPLES: usize = 32;
const AXES: [&str; 3] = ["Axial", "Coronal", "Sagittal"];
static RUN: AtomicBool = AtomicBool::new(false);

fn short(h: &mut [u8], at: usize, value: i16, le: bool) {
    h[at..at + 2].copy_from_slice(&if le {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    });
}
fn float(h: &mut [u8], at: usize, value: f32, le: bool) {
    h[at..at + 4].copy_from_slice(&if le {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    });
}
fn header(dims: [usize; 3], dtype: Datatype, le: bool) -> [u8; 352] {
    let mut h = [0; 352];
    h[..4].copy_from_slice(&if le {
        348i32.to_le_bytes()
    } else {
        348i32.to_be_bytes()
    });
    for (i, d) in [3, dims[0], dims[1], dims[2], 1, 1, 1, 1]
        .into_iter()
        .enumerate()
    {
        short(&mut h, 40 + 2 * i, d as i16, le);
    }
    let (datatype, bitpix) = match dtype {
        Datatype::F32 => (16, 32),
        Datatype::I16 => (4, 16),
    };
    short(&mut h, 70, datatype, le);
    short(&mut h, 72, bitpix, le);
    for (i, v) in [1., 1.25, 2.5, 4.].into_iter().enumerate() {
        float(&mut h, 76 + 4 * i, v, le);
    }
    float(&mut h, 108, 352., le);
    h[344..348].copy_from_slice(b"n+1\0");
    h
}

struct Fixture {
    temp: tempfile::TempDir,
    store: ScientificBlobStore,
    dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store =
            ScientificBlobStore::open(&temp.path().join("source"), StoreQuota::default()).unwrap();
        let dir = temp.path().join("bricks");
        Self { temp, store, dir }
    }

    fn import(&self, project: &str, bytes: &[u8]) -> BlobRef {
        self.store
            .import(project, "application/x-nifti", bytes, &RUN)
            .unwrap()
    }

    fn build(&self, source: &BlobRef) -> BrickRef {
        build(&self.store, PROJECT, source, &self.dir).unwrap()
    }

    fn open(&self, source: &BlobRef, receipt: &BrickRef) -> BrickVolume {
        BrickVolume::open(&self.store, PROJECT, source, &self.dir, receipt).unwrap()
    }
}

fn slice(
    volume: &mut BrickVolume,
    axis: usize,
    index: usize,
) -> Result<Slice, athena_core::EngineError> {
    match axis {
        0 => volume.slice_axial(index),
        1 => volume.slice_coronal(index),
        2 => volume.slice_sagittal(index),
        _ => unreachable!(),
    }
}

// Independent ground truth in world RAS coordinates. Width varies fastest.
fn world(axis: usize, u: usize, v: usize, fixed: usize) -> [usize; 3] {
    match axis {
        0 => [u, v, fixed],
        1 => [u, fixed, v],
        2 => [fixed, u, v],
        _ => unreachable!(),
    }
}

fn check(slice: &Slice, axis: usize, index: usize, value: impl Fn([usize; 3]) -> f32) -> usize {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    let mut mismatches = 0;
    assert_eq!(slice.pixels.len(), slice.width * slice.height);
    for (i, &actual) in slice.pixels.iter().enumerate() {
        let expected = value(world(axis, i % slice.width, i / slice.width, index));
        mismatches += usize::from(actual.to_bits() != expected.to_bits());
        if expected.is_finite() {
            lo = lo.min(expected);
            hi = hi.max(expected);
        }
    }
    assert_eq!(slice.range, (lo <= hi).then_some([lo, hi]));
    mismatches
}

fn noise(i: usize) -> f32 {
    // Reversible integer avalanche, including NaN, signed-zero and subnormal bit patterns.
    let n = (i as u32).wrapping_mul(0x85eb_ca6b);
    let n = (n ^ (n >> 13)).wrapping_mul(0xc2b2_ae35);
    f32::from_bits(n ^ (n >> 16))
}

#[test]
fn literal_bricks_partial_edges_and_finite_windows() {
    let f = Fixture::new();
    let [nx, ny, nz] = [35, 39, 33];
    let mut bytes = header([nx, ny, nz], Datatype::F32, true).to_vec();
    for i in 0..nx * ny * nz {
        bytes.extend(noise(i).to_le_bytes());
    }
    let blob = f.import(PROJECT, &bytes);
    let receipt = f.build(&blob);
    let mut volume = f.open(&blob, &receipt);
    assert_eq!(volume.header().datatype, Datatype::F32);
    let mut mismatches = 0;
    for (axis, (width, height, depth)) in [(nx, ny, nz), (nx, nz, ny), (ny, nz, nx)]
        .into_iter()
        .enumerate()
    {
        for index in [0, 31, 32, depth - 1] {
            let s = slice(&mut volume, axis, index).unwrap();
            assert_eq!((s.width, s.height, s.bricks_read), (width, height, 4));
            mismatches += check(&s, axis, index, |[x, y, z]| noise((z * ny + y) * nx + x));
        }
        assert!(slice(&mut volume, axis, depth).is_err());
        assert!(slice(&mut volume, axis, usize::MAX).is_err());
    }
    assert_eq!(mismatches, 0);

    let mut bytes = header([2, 2, 1], Datatype::F32, true).to_vec();
    for pixel in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x7fc01234),
    ] {
        bytes.extend(pixel.to_le_bytes());
    }
    let blob = f.import(PROJECT, &bytes);
    let slice = f.open(&blob, &f.build(&blob)).slice_axial(0).unwrap();
    assert_eq!(slice.range, None);
    assert_eq!(slice.pixels[3].to_bits(), 0x7fc01234);
}

#[test]
fn big_endian_i16_qform_permutation_scaling_and_offset() {
    let f = Fixture::new();
    let [nx, ny, nz] = [35, 34, 37];
    let mut bytes = header([nx, ny, nz], Datatype::I16, false).to_vec();
    short(&mut bytes, 252, 1, false);
    for (at, v) in [
        (76, -1.),
        (108, 512.),
        (112, -2.),
        (116, 10.),
        (256, 0.5),
        (260, 0.5),
        (264, 0.5),
    ] {
        float(&mut bytes, at, v, false);
    }
    bytes.resize(512, 0);
    for i in 0..nx * ny * nz {
        bytes.extend((i as i16).to_be_bytes());
    }
    let blob = f.import(PROJECT, &bytes);
    let mut volume = f.open(&blob, &f.build(&blob));
    assert_eq!(volume.header().orientation_code(), "ASL");
    assert_eq!(volume.header().datatype, Datatype::I16);
    for (axis, (width, height, depth)) in [(nz, nx, ny), (nz, ny, nx), (nx, ny, nz)]
        .into_iter()
        .enumerate()
    {
        for index in [0, 31, 32, depth - 1] {
            let s = slice(&mut volume, axis, index).unwrap();
            assert_eq!((s.width, s.height, s.bricks_read), (width, height, 4));
            assert_eq!(
                check(&s, axis, index, |[r, a, s]| {
                    10. - 2. * (((nz - 1 - r) * ny * nx + s * nx + a) as i16 as f32)
                }),
                0
            );
        }
    }
}

fn tiny() -> Vec<u8> {
    let mut bytes = header([3, 2, 33], Datatype::I16, true).to_vec();
    for i in 0..198i16 {
        bytes.extend(i.to_le_bytes());
    }
    bytes
}

fn only_file(dir: &Path) -> PathBuf {
    let paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(paths.len(), 1);
    paths.into_iter().next().unwrap()
}

#[test]
fn pin_manifest_verify_only_touched_bricks_and_never_clobber() {
    let f = Fixture::new();
    let source = f.import(PROJECT, &tiny());
    let receipt = f.build(&source);
    assert_eq!(receipt, f.build(&source));
    let path = only_file(&f.dir);
    let original = fs::read(&path).unwrap();
    let mut corrupted = original.clone();
    *corrupted.last_mut().unwrap() ^= 1;
    let mut volume = f.open(&source, &receipt);
    fs::write(&path, &corrupted).unwrap();
    assert!(volume.slice_axial(31).is_ok()); // second brick is untouched
    assert_eq!(volume.slice_axial(32).unwrap_err().code, "brick_integrity");
    assert_eq!(volume.slice_coronal(0).unwrap_err().code, "brick_integrity");
    assert_eq!(
        volume.slice_sagittal(0).unwrap_err().code,
        "brick_integrity"
    );
    drop(volume);
    assert!(build(&f.store, PROJECT, &source, &f.dir).is_err());
    assert_eq!(fs::read(&path).unwrap(), corrupted);
    assert_eq!(only_file(&f.dir), path);

    // Forge the digest together with the second payload. The external manifest
    // receipt still detects this, as well as independent changes to header fields.
    const PREFIX: usize = 8 + 2 + 2 + 32 + 64 + 348;
    let last = PREFIX + 36;
    let len = u32::from_le_bytes(original[last..last + 4].try_into().unwrap()) as usize;
    let forged = Sha256::digest(&corrupted[corrupted.len() - len..]);
    corrupted[last + 4..last + 36].copy_from_slice(&forged);
    fs::write(&path, &corrupted).unwrap();
    let open = || BrickVolume::open(&f.store, PROJECT, &source, &f.dir, &receipt);
    assert!(open().is_err());
    for at in [
        0,
        8,
        10,
        12,
        44,
        PREFIX - 348 + 42,
        PREFIX - 348 + 70,
        PREFIX - 348 + 116,
        PREFIX,
    ] {
        let mut bad = original.clone();
        bad[at] ^= 1;
        fs::write(&path, bad).unwrap();
        assert!(open().is_err(), "modified byte {at}");
    }
    fs::write(&path, &original[..original.len() - 1]).unwrap();
    assert!(open().is_err());
    let mut long = original;
    long.push(0);
    fs::write(&path, long).unwrap();
    assert!(open().is_err());
}

#[test]
fn project_and_source_binding_survives_copy_and_rename() {
    let f = Fixture::new();
    let mut bytes = tiny();
    let a = f.import(PROJECT, &bytes);
    let receipt = f.build(&a);
    let original_path = only_file(&f.dir);
    let other = f.import("Atlas", &bytes); // distinct project, identical SHA
    assert!(build(&f.store, "Atlas", &a, &f.dir).is_err());
    assert!(BrickVolume::open(&f.store, "Atlas", &a, &f.dir, &receipt).is_err());
    let other_receipt = build(&f.store, "Atlas", &other, &f.dir).unwrap();
    assert_ne!(other_receipt, receipt);

    *bytes.last_mut().unwrap() ^= 1;
    let different = f.import(PROJECT, &bytes);
    let different_receipt = f.build(&different);
    assert!(BrickVolume::open(&f.store, PROJECT, &different, &f.dir, &receipt).is_err());
    let mut spoof = a.clone();
    spoof.size_bytes += 1;
    assert!(build(&f.store, PROJECT, &spoof, &f.dir).is_err());
    for path in fs::read_dir(&f.dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p != &original_path)
    {
        fs::copy(&original_path, path).unwrap();
    }
    for (project, blob, own_receipt) in [
        ("Atlas", &other, &other_receipt),
        (PROJECT, &different, &different_receipt),
    ] {
        for pinned in [own_receipt, &receipt] {
            assert!(BrickVolume::open(&f.store, project, blob, &f.dir, pinned).is_err());
        }
    }
}

#[cfg(unix)]
#[test]
fn refuse_links_and_public_files() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = Fixture::new();
    let source = f.import(PROJECT, &tiny());
    let receipt = f.build(&source);
    let path = only_file(&f.dir);
    let original = f.temp.path().join("original");
    fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(BrickVolume::open(&f.store, PROJECT, &source, &f.dir, &receipt).is_err());
    assert!(build(&f.store, PROJECT, &source, &f.dir).is_err());
    assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&original, &path).unwrap();
    assert!(BrickVolume::open(&f.store, PROJECT, &source, &f.dir, &receipt).is_err());
    fs::remove_file(&original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(BrickVolume::open(&f.store, PROJECT, &source, &f.dir, &receipt).is_err());
    let alias = f.temp.path().join("alias");
    symlink(&f.dir, &alias).unwrap();
    assert!(build(&f.store, PROJECT, &source, &alias).is_err());
}

#[test]
fn bad_headers_and_truncated_or_oversized_volumes() {
    let f = Fixture::new();
    let clean = tiny();
    let rejects = |bytes: &[u8]| {
        let blob = f.import(PROJECT, bytes);
        assert!(build(&f.store, PROJECT, &blob, &f.dir).is_err());
        assert!(!f.dir.exists());
    };
    rejects(&clean[..347]);
    rejects(&clean[..clean.len() - 1]);
    for (at, value) in [
        (0, 540),
        (344, 0),
        (40, 8),
        (40, 2),
        (42, 0),
        (44, -1),
        (70, 64),
        (72, 32),
        (254, -1),
    ] {
        let mut bad = clean.clone();
        short(&mut bad, at, value, true);
        rejects(&bad);
    }
    for (at, value) in [
        (80, 0.),
        (84, f32::NAN),
        (108, 351.),
        (108, usize::MAX as f32),
        (108, 352.5),
        (112, f32::INFINITY),
    ] {
        let mut bad = clean.clone();
        float(&mut bad, at, value, true);
        rejects(&bad);
    }
    let mut ranked = clean.clone();
    short(&mut ranked, 40, 4, true);
    short(&mut ranked, 48, 2, true);
    rejects(&ranked);
    // Valid but above the plane allocation limit even with a full payload.
    let mut large = header([2049, 2048, 1], Datatype::I16, true).to_vec();
    large.resize(352 + 2049 * 2048 * 2, 0);
    rejects(&large);
    rejects(&header([32767; 3], Datatype::F32, true));
}

#[test]
fn corruption_after_voxels_aborts_atomic_publish() {
    let f = Fixture::new();
    let mut bytes = tiny();
    bytes.resize(athena_storage::blob_store::CHUNK_BYTES + 1, 0xaa);
    let source = f.import(PROJECT, &bytes);
    let path = fs::read_dir(f.temp.path().join("source"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(&source.sha256)
        })
        .unwrap();
    let mut file = File::options().write(true).open(path).unwrap();
    file.seek(SeekFrom::End(-1)).unwrap();
    file.write_all(&[0]).unwrap();
    assert!(build(&f.store, PROJECT, &source, &f.dir).is_err());
    assert_eq!(fs::read_dir(f.dir).unwrap().count(), 0);
}

// Same unique f32 ramp and LPS sform as Moonshot 2. Generate one row at a time.
fn import_benchmark(store: &ScientificBlobStore) -> BlobRef {
    let mut file = tempfile::tempfile().unwrap();
    let mut h = header([N; 3], Datatype::F32, true);
    short(&mut h, 252, 1, true);
    short(&mut h, 254, 4, true);
    for (i, value) in [-1.25, 0., 0., 15.5, 0., -2.5, 0., 23., 0., 0., 4., -16.]
        .into_iter()
        .enumerate()
    {
        float(&mut h, 280 + 4 * i, value, true);
    }
    {
        let mut writer = BufWriter::new(&mut file);
        writer.write_all(&h).unwrap();
        let mut row = [0; N * 4];
        for line in 0..N * N {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = ((line * N + x) as f32 - 8_388_608.).to_le_bytes();
            }
            writer.write_all(&row).unwrap();
        }
        writer.flush().unwrap();
    }
    file.rewind().unwrap();
    let source = store
        .import(PROJECT, "application/x-nifti", file, &RUN)
        .unwrap();
    assert_eq!(source.size_bytes, (64 << 20) + 352);
    source
}

#[cfg(target_os = "linux")]
fn proc_kib(field: &str) -> u64 {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[cfg(target_os = "linux")]
fn check_rss(phase: &str, baseline: u64) {
    let peak = proc_kib("VmHWM:");
    let growth = peak.saturating_sub(baseline);
    println!(
        "{phase} RSS baseline {baseline} KiB, peak {peak} KiB, growth {growth} KiB ({:.6} MiB)",
        growth as f64 / 1024.
    );
    assert!(growth < 32 * 1024, "{phase} exceeded RSS budget");
}

fn measure_slices(volume: &mut BrickVolume) {
    assert_eq!(volume.header().orientation_code(), "LPS");
    let mut timings = [[Duration::ZERO; SAMPLES]; 3];
    let mut bricks = [[0; SAMPLES]; 3];
    let mut bytes = [[0; SAMPLES]; 3];
    let mut mismatches = 0;
    for rep in 0..SAMPLES {
        let index = (rep * 73) % N; // distinct, nonsequential and includes both endpoints
        for k in 0..3 {
            let axis = (k + rep) % 3;
            let start = Instant::now();
            let s = slice(volume, axis, index).unwrap();
            timings[axis][rep] = start.elapsed();
            bricks[axis][rep] = s.bricks_read;
            bytes[axis][rep] = s.bytes_read;
            assert_eq!((s.width, s.height), (N, N));
            mismatches += check(&s, axis, index, |[r, a, z]| {
                ((z * N + N - 1 - a) * N + N - 1 - r) as f32 - 8_388_608.
            });
        }
    }
    println!(
        "{} voxel comparisons, {mismatches} mismatches",
        3 * SAMPLES * N * N
    );
    for (axis, samples) in timings.iter_mut().enumerate() {
        samples.sort_unstable();
        let p50 = samples[(SAMPLES * 50).div_ceil(100) - 1];
        let p95 = samples[(SAMPLES * 95).div_ceil(100) - 1];
        println!("{} ({SAMPLES} slices): p50 {:.6} ms, p95 {:.6} ms, {}..={} bricks/slice, {}..={} payload bytes/slice",
            AXES[axis],p50.as_secs_f64()*1000.,p95.as_secs_f64()*1000.,
            bricks[axis].iter().min().unwrap(),bricks[axis].iter().max().unwrap(),
            bytes[axis].iter().min().unwrap(),bytes[axis].iter().max().unwrap());
    }
    assert_eq!(mismatches, 0);
    assert!(bricks.iter().flatten().all(|&count| count == 64));
    assert!(bytes.iter().flatten().all(|&len| len > 0 && len <= 8 << 20));
    for (axis, samples) in timings.iter().enumerate() {
        assert!(
            samples[(SAMPLES * 95).div_ceil(100) - 1] < Duration::from_millis(15),
            "{} exceeded 15 ms p95",
            AXES[axis]
        );
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn benchmark_64_mib() {
    const ROOT: &str = "ATHENA_BRICK_BENCH_ROOT";
    const PHASE: &str = "ATHENA_BRICK_BENCH_PHASE";
    const SHA: &str = "ATHENA_BRICK_BENCH_SHA";
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        let store = ScientificBlobStore::open(&root.join("source"), StoreQuota::default()).unwrap();
        let source = store
            .metadata(PROJECT, &std::env::var(SHA).unwrap())
            .unwrap();
        let dir = root.join("bricks");
        let receipt_path = root.join("receipt");
        match std::env::var(PHASE).unwrap().as_str() {
            "build" => {
                #[cfg(target_os = "linux")]
                let baseline = proc_kib("VmRSS:");
                let start = Instant::now();
                let receipt = build(&store, PROJECT, &source, &dir).unwrap();
                let elapsed = start.elapsed();
                println!(
                    "64 MiB f32, 256³, 512 bricks: build {:.6} ms, companion {} bytes",
                    elapsed.as_secs_f64() * 1000.,
                    fs::metadata(only_file(&dir)).unwrap().len()
                );
                #[cfg(target_os = "linux")]
                check_rss("Build", baseline);
                fs::write(receipt_path, receipt.manifest_sha256).unwrap();
            }
            "slice" => {
                let receipt = BrickRef {
                    manifest_sha256: fs::read(receipt_path).unwrap().try_into().unwrap(),
                };
                #[cfg(target_os = "linux")]
                let baseline = proc_kib("VmRSS:");
                let mut volume =
                    BrickVolume::open(&store, PROJECT, &source, &dir, &receipt).unwrap();
                measure_slices(&mut volume);
                #[cfg(target_os = "linux")]
                check_rss("Slice", baseline);
            }
            phase => panic!("unexpected benchmark phase {phase}"),
        }
        return;
    }

    // Separate processes give each phase its own peak and exclude the fixture
    // generator and concurrent tests. Slice timing includes I/O, verification,
    // decoding, canonical ordering and statistics on a warm filesystem cache.
    let f = Fixture::new();
    let source = import_benchmark(&f.store);
    for phase in ["build", "slice"] {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "benchmark_64_mib",
                    "--include-ignored",
                    "--nocapture"
                ])
                .env(ROOT, f.temp.path())
                .env(SHA, &source.sha256)
                .env(PHASE, phase)
                .status()
                .unwrap()
                .success(),
            "{phase} benchmark failed"
        );
    }
}
