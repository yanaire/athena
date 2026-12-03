#![forbid(unsafe_code)]
#[path = "support/nifti.rs"]
mod support;

use athena_storage::{
    nifti_brick::{BrickRef, BrickVolume, Datatype},
    nifti_mpr::{oblique_mpr, MprSlice, ObliquePlane},
    ScientificBlobStore, StoreQuota,
};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use support::{float, header, import_benchmark, short, storage_ramp, Fixture, N, PROJECT};

fn pixel_at(origin: [f32; 3]) -> ObliquePlane {
    ObliquePlane {
        origin,
        u_axis: [1., 0., 0.],
        v_axis: [0., 1., 0.],
        width: 1,
        height: 1,
        step: 1.,
    }
}

#[test]
fn rejects_invalid_planes() {
    let f = Fixture::new();
    let mut bytes = header([1; 3], Datatype::I16, true).to_vec();
    bytes.extend(7_i16.to_le_bytes());
    let source = f.import(PROJECT, &bytes);
    let mut volume = f.open(&source, &f.build(&source));
    let p = pixel_at([0.; 3]);
    let mut reject = |plane| {
        assert_eq!(
            oblique_mpr(&mut volume, &plane).unwrap_err().code,
            "invalid_nifti",
            "{plane:?}"
        );
    };
    reject(ObliquePlane {
        v_axis: [1., 1., 0.],
        ..p
    });
    for axis in [[0.; 3], [0., f32::NAN, 1.], [1., 0., f32::INFINITY]] {
        reject(ObliquePlane { u_axis: axis, ..p });
        reject(ObliquePlane { v_axis: axis, ..p });
    }
    for coordinate in [f32::NAN, f32::NEG_INFINITY] {
        reject(ObliquePlane {
            origin: [0., 0., coordinate],
            ..p
        });
    }
    for dim in [0, 1025, usize::MAX] {
        reject(ObliquePlane { width: dim, ..p });
        reject(ObliquePlane { height: dim, ..p });
    }
    for step in [0., -0.5, f32::INFINITY, f32::NAN] {
        reject(ObliquePlane { step, ..p });
    }
}

#[test]
fn authenticates_only_bricks_in_the_interpolation_stencil() {
    let f = Fixture::new();
    let mut bytes = header([2, 2, 33], Datatype::F32, true).to_vec();
    for z in 0..33 {
        for y in 0..2 {
            for x in 0..2 {
                bytes.extend(storage_ramp([x, y, z]).to_le_bytes());
            }
        }
    }
    let source = f.import(PROJECT, &bytes);
    let mut volume = f.open(&source, &f.build(&source));
    let sample = |volume: &mut BrickVolume, z| oblique_mpr(volume, &pixel_at([0., 0., z]));
    let clean = sample(&mut volume, 31.5).unwrap();
    assert_eq!(clean.bricks_read, 2);
    assert_eq!(
        clean.values,
        [(storage_ramp([0, 0, 31]) + storage_ramp([0, 0, 32])) * 0.5]
    );

    // The last payload belongs to the single layer at z=32. Keep the manifest pinned.
    let path = fs::read_dir(&f.dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut payload = fs::read(&path).unwrap();
    *payload.last_mut().unwrap() ^= 1;
    fs::write(path, payload).unwrap();
    let untouched = sample(&mut volume, 30.).unwrap();
    assert_eq!(untouched.bricks_read, 1);
    assert_eq!(untouched.values, [storage_ramp([0, 0, 30])]);
    // At 31 the corrupted neighbor has zero weight but still belongs to the stencil.
    for z in [31., 31.5, 32.] {
        assert_eq!(sample(&mut volume, z).unwrap_err().code, "brick_integrity");
    }
}

#[test]
fn exact_trilinear_on_permuted_flipped_scaled_big_endian_i16() {
    let f = Fixture::new();
    let [nx, ny, nz] = [35, 34, 37];
    let mut bytes = header([nx, ny, nz], Datatype::I16, false).to_vec();
    short(&mut bytes, 254, 1, false);
    // Storage axes point posterior, superior and left respectively.
    for (i, value) in [0., 0., -4., 0., -1.25, 0., 0., 0., 0., 2.5, 0., 0.]
        .into_iter()
        .enumerate()
    {
        float(&mut bytes, 280 + 4 * i, value, false);
    }
    float(&mut bytes, 112, -1.5, false);
    float(&mut bytes, 116, 9., false);
    let raw = |i: f64, j: f64, k: f64| {
        let (x, y, z) = (i - 16., j - 16., k - 16.);
        x * y * z + x * y - 2. * y * z + 3. * x - 5. * y + 7. * z - 100.
    };
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                bytes.extend((raw(i as f64, j as f64, k as f64) as i16).to_be_bytes());
            }
        }
    }
    let source = f.import(PROJECT, &bytes);
    let mut volume = f.open(&source, &f.build(&source));
    let expected = |r, a, s| (-1.5 * raw(34. - a, s, 36. - r) + 9.) as f32;
    // Each axis has length 3, so the pixel increments are exact multiples of 1/4.
    // The center interpolates corners from eight different bricks.
    let plane = ObliquePlane {
        origin: [4.5, 2.5, 31.5],
        u_axis: [1., 2., 2.],
        v_axis: [2., 1., -2.],
        width: 13,
        height: 9,
        step: 0.75,
    };
    let slice = oblique_mpr(&mut volume, &plane).unwrap();
    assert_eq!(
        (slice.width, slice.height, slice.values.len()),
        (13, 9, 117)
    );
    assert_eq!(slice.bricks_read, 8);
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut outside = 0;
    for (i, &actual) in slice.values.iter().enumerate() {
        let du = ((i % 13) as f64 - 6.) * 0.25;
        let dv = ((i / 13) as f64 - 4.) * 0.25;
        let r = 4.5 + du + 2. * dv;
        let a = 2.5 + 2. * du + dv;
        let s = 31.5 + 2. * du - 2. * dv;
        if (0. ..=36.).contains(&r) && (0. ..=34.).contains(&a) && (0. ..=33.).contains(&s) {
            let value = expected(r, a, s);
            assert_eq!(actual, value, "pixel {i} at {r}, {a}, {s}");
            lo = lo.min(value);
            hi = hi.max(value);
        } else {
            assert!(actual.is_nan(), "pixel {i} at {r}, {a}, {s}");
            outside += 1;
        }
    }
    assert!(outside > 0 && outside < slice.values.len());
    assert_eq!((slice.finite_min, slice.finite_max), (Some(lo), Some(hi)));

    for (axis, last) in [36., 34., 33.].into_iter().enumerate() {
        for (edge, delta) in [(0., -0.25), (last, 0.25)] {
            let mut p = plane.origin;
            p[axis] = edge;
            let [r, a, s] = p.map(f64::from);
            assert_eq!(
                oblique_mpr(&mut volume, &pixel_at(p)).unwrap().values,
                [expected(r, a, s)]
            );
            p[axis] += delta;
            let slice = oblique_mpr(&mut volume, &pixel_at(p)).unwrap();
            assert!(slice.values[0].is_nan());
            assert_eq!((slice.finite_min, slice.finite_max), (None, None));
            assert_eq!((slice.bricks_read, slice.payload_bytes_read), (0, 0));
        }
    }
}

// Multi-affine in storage coordinates and exactly representable at every f32 voxel.
// Trilinear interpolation reproduces the continuous field before final f32 rounding.
fn field(storage: [f64; 3]) -> f64 {
    let [x, y, z] = storage.map(|v| v - 128.);
    0.5 * x - 0.25 * y + 0.125 * z + x * y * z / 32768.
}

fn rotated_plane(yaw: f64, pitch: f64, roll: f64, z: f32) -> ObliquePlane {
    // First two columns of Rz(yaw) Ry(pitch) Rx(roll).
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    ObliquePlane {
        origin: [127.5, 127.5, z],
        u_axis: [cy * cp, sy * cp, -sp].map(|v| v as f32),
        v_axis: [cy * sp * sr - sy * cr, sy * sp * sr + cy * cr, cp * sr].map(|v| v as f32),
        width: N,
        height: N,
        step: 1.,
    }
}

// Nearest-rank percentiles of wall-clock time for complete oblique_mpr calls.
fn latency_ms(timings: &mut [Duration]) -> (f64, f64) {
    timings.sort_unstable();
    let percentile =
        |p: usize| timings[(p * timings.len()).div_ceil(100) - 1].as_secs_f64() * 1000.;
    (percentile(50), percentile(95))
}

fn check_polynomial_planes(volume: &mut BrickVolume) {
    const PLANES: usize = 16;
    let mut timings = [Duration::ZERO; PLANES];
    let (mut bricks_read, mut payload_bytes_read) = (0, 0);
    let mut max_error = 0_f64;
    let mut mismatches = 0;
    let (mut finite, mut outside) = (0, 0);
    let unit = |axis: [f32; 3]| {
        let [x, y, z] = axis.map(f64::from);
        let length = x.hypot(y).hypot(z);
        [x / length, y / length, z / length]
    };
    let last = (N - 1) as f64;
    for (i, elapsed) in timings.iter_mut().enumerate() {
        let d = i as f64 - 8.;
        let plane = rotated_plane(
            45. + 3. * d,
            45. - 2. * d,
            45. + 1.5 * d,
            127.5 + 3. * d as f32,
        );
        let start = Instant::now();
        let slice = oblique_mpr(volume, &plane).unwrap();
        *elapsed = start.elapsed();
        bricks_read += slice.bricks_read;
        payload_bytes_read += slice.payload_bytes_read;
        assert_eq!(
            (slice.width, slice.height, slice.values.len()),
            (N, N, N * N)
        );
        let (u, v) = (unit(plane.u_axis), unit(plane.v_axis));
        for (i, &actual) in slice.values.iter().enumerate() {
            let col = (i % N) as f64 - last * 0.5;
            let row = (i / N) as f64 - last * 0.5;
            let ras = std::array::from_fn(|a| f64::from(plane.origin[a]) + col * u[a] + row * v[a]);
            if ras.iter().all(|p| (0. ..=last).contains(p)) {
                finite += 1;
                if actual.is_finite() {
                    let [r, a, s] = ras;
                    let reference = field([last - r, last - a, s]); // LPS storage
                    max_error = max_error.max((f64::from(actual) - reference).abs());
                } else {
                    mismatches += 1;
                }
            } else {
                outside += 1;
                mismatches += usize::from(!actual.is_nan());
            }
        }
    }
    let (p50, p95) = latency_ms(&mut timings);
    println!(
        "polynomial, {PLANES} distinct {N}×{N} planes, p50 {p50:.6} ms, p95 {p95:.6} ms, \
         total bricks_read {bricks_read}, total payload_bytes_read {payload_bytes_read}"
    );
    println!(
        "{PLANES} planes, {} pixels ({finite} finite, {outside} NaN), \
         {mismatches} classification mismatches, max absolute error {max_error:e}",
        finite + outside
    );
    assert_eq!(finite + outside, 1_048_576);
    assert!(finite > 0 && outside > 0);
    assert_eq!(mismatches, 0);
    assert!(max_error <= 1e-4);
}

fn measure_central_plane(volume: &mut BrickVolume, fixture: &str) -> f64 {
    const SAMPLES: usize = 40;
    let plane = rotated_plane(45., 45., 45., 127.5);
    // Warm the filesystem cache once. Each timed call still reads and hashes every brick.
    let MprSlice {
        bricks_read,
        payload_bytes_read,
        ..
    } = oblique_mpr(volume, &plane).unwrap();
    assert_eq!(bricks_read, 104);
    assert!(payload_bytes_read > 0);
    let mut timings = [Duration::ZERO; SAMPLES];
    for elapsed in &mut timings {
        let start = Instant::now();
        let slice = oblique_mpr(volume, &plane).unwrap();
        *elapsed = start.elapsed();
        assert_eq!(slice.values.len(), N * N);
        assert_eq!(slice.bricks_read, bricks_read);
        assert_eq!(slice.payload_bytes_read, payload_bytes_read);
    }
    let (p50, p95) = latency_ms(&mut timings);
    println!(
        "{fixture}, 45° yaw/pitch/roll, {N}×{N}, {SAMPLES} reslices, \
         p50 {p50:.6} ms, p95 {p95:.6} ms, bricks_read {bricks_read}/reslice, \
         payload_bytes_read {payload_bytes_read}/reslice"
    );
    p95
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn benchmark_64_mib() {
    const ROOT: &str = "ATHENA_MPR_BENCH_ROOT";
    const SHA: &str = "ATHENA_MPR_BENCH_SHA";
    const FIXTURE: &str = "ATHENA_MPR_BENCH_FIXTURE";
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        let fixture = std::env::var(FIXTURE).unwrap();
        let store = ScientificBlobStore::open(&root.join("source"), StoreQuota::default()).unwrap();
        let source = store
            .metadata(PROJECT, &std::env::var(SHA).unwrap())
            .unwrap();
        let receipt = BrickRef {
            manifest_sha256: fs::read(root.join("receipt")).unwrap().try_into().unwrap(),
        };
        #[cfg(target_os = "linux")]
        let baseline = support::proc_kib("VmRSS:");
        let mut volume =
            BrickVolume::open(&store, PROJECT, &source, &root.join("bricks"), &receipt).unwrap();
        let limit_ms = match fixture.as_str() {
            "polynomial" => {
                check_polynomial_planes(&mut volume);
                60.
            }
            "storage_ramp" => 15.,
            _ => panic!("unknown MPR benchmark fixture {fixture}"),
        };
        let p95 = measure_central_plane(&mut volume, &fixture);
        #[cfg(target_os = "linux")]
        {
            let peak = support::proc_kib("VmHWM:");
            let growth = peak.saturating_sub(baseline);
            println!("{fixture} RSS baseline {baseline} KiB, peak {peak} KiB, growth {growth} KiB");
            assert!(growth < 16 * 1024, "{fixture} RSS grew by {growth} KiB");
        }
        assert!(
            p95 < limit_ms,
            "{fixture} 45° p95 {p95:.6} ms must be < {limit_ms} ms"
        );
        return;
    }

    // A fresh child for each fixture isolates its RSS peak from generation and the other reslices.
    let run = |fixture: &str, sample: fn([usize; 3]) -> f32| {
        let f = Fixture::new();
        let source = import_benchmark(&f.store, sample);
        fs::write(
            f.temp.path().join("receipt"),
            f.build(&source).manifest_sha256,
        )
        .unwrap();
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "benchmark_64_mib",
                "--include-ignored",
                "--nocapture",
            ])
            .env(ROOT, f.temp.path())
            .env(SHA, &source.sha256)
            .env(FIXTURE, fixture)
            .status()
            .unwrap()
            .success()
    };
    let polynomial_ok = run("polynomial", |p| field(p.map(|v| v as f64)) as f32);
    let ramp_ok = run("storage_ramp", storage_ramp);
    assert!(polynomial_ok, "polynomial MPR benchmark subprocess failed");
    assert!(ramp_ok, "storage_ramp MPR benchmark subprocess failed");
}
