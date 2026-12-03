#![forbid(unsafe_code)]
#[path = "support/nifti.rs"]
mod support;

use athena_storage::{
    nifti_brick::{BrickRef, BrickVolume, Datatype},
    nifti_mip::{overview_4x, slab_mip, slab_mip_axial, slab_mip_coronal, slab_mip_sagittal, Axis},
    ScientificBlobStore, StoreQuota,
};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use support::*;

const AXES: [Axis; 3] = [Axis::Axial, Axis::Coronal, Axis::Sagittal];

fn world(axis: Axis, u: usize, v: usize, index: usize) -> [usize; 3] {
    match axis {
        Axis::Axial => [u, v, index],
        Axis::Coronal => [u, index, v],
        Axis::Sagittal => [index, u, v],
    }
}

fn shape(axis: Axis, [r, a, s]: [usize; 3]) -> [usize; 3] {
    match axis {
        Axis::Axial => [r, a, s],
        Axis::Coronal => [r, s, a],
        Axis::Sagittal => [a, s, r],
    }
}

fn oracle(values: impl Iterator<Item = f32>) -> f32 {
    values
        .filter(|v| v.is_finite())
        .reduce(f32::max)
        .unwrap_or(f32::NAN)
}

fn equal(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn check_small(volume: &mut BrickVolume, dims: [usize; 3], sample: impl Fn([usize; 3]) -> f32) {
    let overview = overview_4x(volume).unwrap();
    let coarse = dims.map(|n| n.div_ceil(4));
    assert_eq!(overview.dims, coarse);
    assert_eq!(
        overview.bricks_read,
        dims.map(|n| n.div_ceil(32)).iter().product::<usize>()
    );
    for axis in AXES {
        let [w, h, d] = shape(axis, dims);
        for (start, n) in [
            (0, 1),
            (d - 1, 1),
            (d.saturating_sub(8), d.min(8)),
            (1, (d - 1).min(64)),
        ] {
            let mip = match axis {
                Axis::Axial => slab_mip_axial(volume, start, n),
                Axis::Coronal => slab_mip_coronal(volume, start, n),
                Axis::Sagittal => slab_mip_sagittal(volume, start, n),
            }
            .unwrap();
            assert_eq!(
                (mip.axis, mip.start, mip.thickness, mip.width, mip.height),
                (axis, start, n, w, h)
            );
            assert!(mip.payload_bytes_read > 0);
            let mut expected_range: Option<[f32; 2]> = None;
            assert_eq!(mip.values.len(), w * h);
            for (i, &p) in mip.values.iter().enumerate() {
                let expected =
                    oracle((start..start + n).map(|k| sample(world(axis, i % w, i / w, k))));
                assert!(equal(p, expected), "{axis:?} at {i}: {p} vs {expected}");
                if expected.is_finite() {
                    let r = expected_range.get_or_insert([expected; 2]);
                    r[0] = r[0].min(expected);
                    r[1] = r[1].max(expected);
                }
            }
            assert_eq!(mip.finite_min, expected_range.map(|r| r[0]));
            assert_eq!(mip.finite_max, expected_range.map(|r| r[1]));
        }
        let [w, h, d] = shape(axis, coarse);
        for k in 0..d {
            let s = overview.slice(axis, k).unwrap();
            assert_eq!(
                (s.width, s.height, s.bricks_read, s.bytes_read),
                (w, h, 0, 0)
            );
            assert_eq!(s.pixels.len(), w * h);
            for (i, &p) in s.pixels.iter().enumerate() {
                let [x, y, z] = world(axis, i % w, i / w, k).map(|v| v * 4);
                let expected = oracle(
                    (z..(z + 4).min(dims[2]))
                        .flat_map(|s| {
                            (y..(y + 4).min(dims[1])).flat_map(move |a| {
                                (x..(x + 4).min(dims[0])).map(move |r| [r, a, s])
                            })
                        })
                        .map(&sample),
                );
                assert!(
                    equal(p, expected),
                    "{axis:?} overview at {i},{k}: {p} vs {expected}"
                );
            }
        }
        assert!(overview.slice(axis, d).is_err());
    }
}

#[test]
fn nonfinite_partial_cells_and_three_layer_slabs() {
    let f = Fixture::new();
    let dims = [37, 35, 66];
    let sample = |[x, y, z]: [usize; 3]| {
        if z == 0 || (x < 4 && y < 4) || (x + y + z).is_multiple_of(13) {
            [f32::NAN, f32::INFINITY, f32::NEG_INFINITY][(x + 2 * y + z) % 3]
        } else {
            ((x * 211 + y * 97 + z * 757) % 997) as f32 - 1000.
        }
    };
    let mut bytes = header(dims, Datatype::F32, true).to_vec();
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                bytes.extend(sample([x, y, z]).to_le_bytes());
            }
        }
    }
    let blob = f.import(PROJECT, &bytes);
    let mut volume = f.open(&blob, &f.build(&blob));
    check_small(&mut volume, dims, sample);
    assert_eq!(slab_mip_axial(&mut volume, 1, 64).unwrap().bricks_read, 12);
    for axis in AXES {
        let d = shape(axis, dims)[2];
        for (start, t) in [
            (0, 0),
            (0, 65),
            (d, 1),
            (d - 1, 2),
            (usize::MAX, 2),
            (1, usize::MAX),
        ] {
            assert!(slab_mip(&mut volume, axis, start, t).is_err());
        }
    }
}

#[test]
fn permuted_flipped_big_endian_scaled_i16() {
    let f = Fixture::new();
    // Wide slabs span 36 bricks, including a split along a flipped, partial axis.
    let [nx, ny, nz] = [65, 67, 97];
    let mut bytes = header([nx, ny, nz], Datatype::I16, false).to_vec();
    short(&mut bytes, 254, 1, false);
    // Storage i,j,k point toward P,S,L. Both reversed axes have partial cells.
    for (i, v) in [0., 0., -1., 0., -1., 0., 0., 0., 0., 1., 0., 0.]
        .into_iter()
        .enumerate()
    {
        float(&mut bytes, 280 + 4 * i, v, false);
    }
    float(&mut bytes, 112, -1.5, false);
    float(&mut bytes, 116, 9., false);
    for i in 0..nx * ny * nz {
        bytes.extend((i as i16).to_be_bytes());
    }
    let blob = f.import(PROJECT, &bytes);
    let mut volume = f.open(&blob, &f.build(&blob));
    check_small(&mut volume, [nz, nx, ny], |[r, a, s]| {
        (((nz - 1 - r) * ny * nx + s * nx + nx - 1 - a) as i16 as f32) * -1.5 + 9.
    });
}

#[test]
fn only_intersected_bricks_are_authenticated() {
    let f = Fixture::new();
    let mut bytes = header([3, 2, 33], Datatype::I16, true).to_vec();
    bytes.resize(352 + 3 * 2 * 33 * 2, 0);
    let blob = f.import(PROJECT, &bytes);
    let mut volume = f.open(&blob, &f.build(&blob));
    let file = fs::read_dir(&f.dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut bytes = fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(file, bytes).unwrap();
    assert_eq!(slab_mip_axial(&mut volume, 0, 32).unwrap().bricks_read, 1);
    assert_eq!(
        slab_mip_axial(&mut volume, 31, 2).unwrap_err().code,
        "brick_integrity"
    );
    assert_eq!(
        overview_4x(&mut volume).unwrap_err().code,
        "brick_integrity"
    );
}

// Moonshot 3 LPS fixture, expressed independently in increasing RAS coordinates.
fn ramp([x, y, z]: [usize; 3]) -> f32 {
    ((z * N + N - 1 - y) * N + N - 1 - x) as f32 - 8_388_608.
}

fn measure_slabs(volume: &mut BrickVolume) {
    // Eight aligned starts and eight distinct starts crossing an interior boundary.
    let starts = [
        0, 25, 128, 153, 64, 89, 192, 217, 32, 57, 160, 185, 96, 121, 224, 23,
    ];
    let mut timings = [[Duration::ZERO; 16]; 3];
    let mut mismatches = [0usize; 3];
    for (i, start) in starts.into_iter().enumerate() {
        for (a, axis) in AXES.into_iter().enumerate() {
            let begin = Instant::now();
            let s = slab_mip(volume, axis, start, 16).unwrap();
            timings[a][i] = begin.elapsed();
            assert_eq!((s.width, s.height, s.values.len()), (N, N, N * N));
            assert_eq!(s.bricks_read, if start % 32 == 0 { 64 } else { 128 });
            assert!(
                s.payload_bytes_read > 0
                    && s.payload_bytes_read <= s.bricks_read * 32usize.pow(3) * 4
            );
            for (j, &p) in s.values.iter().enumerate() {
                let expected =
                    oracle((start..start + 16).map(|k| ramp(world(axis, j % N, j / N, k))));
                mismatches[a] += usize::from(!equal(p, expected));
            }
        }
    }
    for (a, axis) in AXES.into_iter().enumerate() {
        timings[a].sort_unstable();
        // Nearest-rank p95 of 16 samples is the largest observation.
        println!(
            "{axis:?}: 16 slabs, p95 {:?}, {} / {} mismatches",
            timings[a][15],
            mismatches[a],
            16 * N * N
        );
    }
    assert_eq!(mismatches, [0; 3]);
    assert!(timings
        .iter()
        .all(|samples| samples[15] < Duration::from_millis(15)));
}

fn measure_overview(volume: &mut BrickVolume) {
    let begin = Instant::now();
    let overview = overview_4x(volume).unwrap();
    let build = begin.elapsed();
    assert_eq!(overview.dims, [64; 3]);
    assert_eq!(overview.values.len(), 64usize.pow(3));
    assert_eq!(overview.bricks_read, 512);
    let mut mismatches = 0;
    for (i, &p) in overview.values.iter().enumerate() {
        let (x, y, z) = (i % 64, i / 64 % 64, i / 4096);
        // Source ramp decreases toward R and A, increases toward S.
        mismatches += usize::from(!equal(p, ramp([4 * x, 4 * y, 4 * z + 3])));
    }
    let mut max_query = Duration::ZERO;
    for index in 0..64 {
        let begin = Instant::now();
        let slices = AXES.map(|axis| overview.slice(axis, index).unwrap());
        max_query = max_query.max(begin.elapsed());
        for (axis, slice) in AXES.into_iter().zip(slices) {
            for (i, p) in slice.pixels.into_iter().enumerate() {
                let [x, y, z] = world(axis, i % 64, i / 64, index);
                assert_eq!(p, ramp([4 * x, 4 * y, 4 * z + 3]));
            }
        }
    }
    println!("overview: build {build:?}, {} bricks, {} payload bytes, {mismatches} / {} mismatches, maximum 3-axis query {max_query:?}",overview.bricks_read,overview.payload_bytes_read,overview.values.len());
    assert_eq!(mismatches, 0);
    assert!(build < Duration::from_millis(120));
    assert!(max_query < Duration::from_millis(1));
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn benchmark_64_mib() {
    const ROOT: &str = "ATHENA_MIP_BENCH_ROOT";
    const SHA: &str = "ATHENA_MIP_BENCH_SHA";
    const PHASE: &str = "ATHENA_MIP_BENCH_PHASE";
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        let store = ScientificBlobStore::open(&root.join("source"), StoreQuota::default()).unwrap();
        let blob = store
            .metadata(PROJECT, &std::env::var(SHA).unwrap())
            .unwrap();
        let receipt = BrickRef {
            manifest_sha256: fs::read(root.join("receipt")).unwrap().try_into().unwrap(),
        };
        #[cfg(target_os = "linux")]
        let baseline = proc_kib("VmRSS:");
        let mut volume =
            BrickVolume::open(&store, PROJECT, &blob, &root.join("bricks"), &receipt).unwrap();
        let phase = std::env::var(PHASE).unwrap();
        match phase.as_str() {
            "slabs" => measure_slabs(&mut volume),
            "overview" => measure_overview(&mut volume),
            _ => panic!("unknown phase {phase}"),
        }
        #[cfg(target_os = "linux")]
        {
            let peak = proc_kib("VmHWM:");
            let growth = peak.saturating_sub(baseline);
            println!("{phase} RSS baseline {baseline} KiB, peak {peak} KiB, growth {growth} KiB");
            assert!(growth < 16 * 1024);
        }
        return;
    }
    // Independent process peaks exclude fixture preparation and other tests.
    let f = Fixture::new();
    let blob = import_benchmark(&f.store, storage_ramp);
    fs::write(
        f.temp.path().join("receipt"),
        f.build(&blob).manifest_sha256,
    )
    .unwrap();
    let mut passed = true;
    for phase in ["slabs", "overview"] {
        passed &= Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "benchmark_64_mib",
                "--include-ignored",
                "--nocapture",
            ])
            .env(ROOT, f.temp.path())
            .env(SHA, &blob.sha256)
            .env(PHASE, phase)
            .status()
            .unwrap()
            .success();
    }
    assert!(passed, "benchmark phase failed");
}
