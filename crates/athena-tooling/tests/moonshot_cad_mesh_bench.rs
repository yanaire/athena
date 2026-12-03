#![forbid(unsafe_code)]

use athena_tooling::cad_mesh::{
    verify_stl_bytes, verify_stl_reader, MeshFormat, MeshLimits, MeshReport,
};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::io::{self, Cursor, Read};
use std::time::{Duration, Instant};

type Point = [f32; 3];
type Triangle = [Point; 3];

// Generate each face directly from integer grid indices so adjacent faces have
// identical seam vertices. The cyclic tangent axes give outward winding at max.
fn box_facets(steps: [u32; 3], origin: Point, size: Point, mut emit: impl FnMut(Triangle)) {
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for high in [false, true] {
            let point = |i, j| {
                let mut index = [0; 3];
                index[axis] = if high { steps[axis] } else { 0 };
                index[u] = i;
                index[v] = j;
                std::array::from_fn(|d| origin[d] + size[d] * (index[d] as f32 / steps[d] as f32))
            };
            for j in 0..steps[v] {
                for i in 0..steps[u] {
                    let a = point(i, j);
                    let b = point(i + 1, j);
                    let c = point(i + 1, j + 1);
                    let d = point(i, j + 1);
                    if high {
                        emit([a, b, c]);
                        emit([a, c, d]);
                    } else {
                        emit([a, c, b]);
                        emit([a, d, c]);
                    }
                }
            }
        }
    }
}

fn cube() -> Vec<Triangle> {
    let mut faces = Vec::new();
    box_facets([1; 3], [0.0; 3], [1.0; 3], |t| faces.push(t));
    faces
}

fn header(count: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(84 + 50 * count as usize);
    bytes.resize(80, 0);
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes
}

fn facet(bytes: &mut Vec<u8>, points: Triangle) {
    bytes.extend_from_slice(&[0; 12]);
    for n in points.into_iter().flatten() {
        bytes.extend_from_slice(&n.to_le_bytes());
    }
    bytes.extend_from_slice(&[0; 2]);
}

fn binary(faces: &[Triangle]) -> Vec<u8> {
    let mut bytes = header(faces.len().try_into().unwrap());
    for face in faces {
        facet(&mut bytes, *face);
    }
    bytes
}

fn ascii(faces: &[Triangle]) -> String {
    let mut text = String::from("  solid unit cube\r\n");
    for face in faces {
        text.push_str("\tfacet normal 0 0 0\r\n  outer loop\r\n");
        for [x, y, z] in face {
            writeln!(text, "    vertex {x:e} {y:e} {z:e}\r").unwrap();
        }
        text.push_str("  endloop\r\n endfacet\r\n");
    }
    text.push_str("endsolid unit cube\r\n");
    text
}

fn verify(bytes: &[u8]) -> MeshReport {
    verify_stl_bytes(bytes, MeshLimits::default()).unwrap()
}

fn report(faces: &[Triangle]) -> MeshReport {
    verify(&binary(faces))
}

#[test]
fn cube_has_exact_geometry_in_both_encodings_and_distinct_receipts() {
    let faces = cube();
    let bytes = binary(&faces);
    let text = ascii(&faces);
    let bin = verify(&bytes);
    let asc = verify(text.as_bytes());
    assert_eq!(bin.format, MeshFormat::BinaryStl);
    assert_eq!(asc.format, MeshFormat::AsciiStl);
    assert_eq!(bin.sha256, format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(asc.sha256, format!("{:x}", Sha256::digest(text.as_bytes())));
    assert_ne!(bin.sha256, asc.sha256);
    assert_eq!(
        asc,
        MeshReport {
            format: asc.format,
            sha256: asc.sha256.clone(),
            ..bin.clone()
        }
    );
    assert_eq!(asc.signed_volume.to_bits(), bin.signed_volume.to_bits());
    assert_eq!(asc.surface_area.to_bits(), bin.surface_area.to_bits());
    assert_eq!(bin.triangle_count, 12);
    assert_eq!(bin.unique_vertex_count, 8);
    assert_eq!(bin.bbox_min.map(f64::to_bits), [0; 3]);
    assert_eq!(bin.bbox_max, [1.0; 3]);
    assert_eq!(bin.extents, [1.0; 3]);
    assert_eq!(bin.surface_area, 6.0);
    assert_eq!(bin.signed_volume, 1.0);
    assert_eq!(bin.degenerate_triangles, 0);
    assert_eq!(bin.boundary_edges, 0);
    assert_eq!(bin.non_manifold_edges, 0);
    assert_eq!(bin.euler_characteristic, 2);
    assert!(bin.watertight);
    let saved = serde_json::to_vec(&bin).unwrap();
    assert_eq!(serde_json::from_slice::<MeshReport>(&saved).unwrap(), bin);
}

#[test]
fn removing_reversing_and_duplicating_faces_are_distinguishable() {
    let mut faces = cube();
    let missing = report(&faces[1..]);
    assert_eq!(missing.boundary_edges, 3);
    assert_eq!(missing.non_manifold_edges, 0);
    assert_eq!(missing.euler_characteristic, 1);
    assert!(!missing.watertight);

    faces[0].swap(1, 2);
    let flipped = report(&faces);
    assert_eq!(flipped.non_manifold_edges, 3);
    assert_eq!(flipped.boundary_edges, 6);
    assert_eq!(flipped.euler_characteristic, 2);
    assert!(!flipped.watertight);

    faces[0].swap(1, 2);
    faces.push(faces[0]);
    let triply_shared = report(&faces);
    assert_eq!(triply_shared.non_manifold_edges, 3);
    assert_eq!(triply_shared.boundary_edges, 3);
    assert!(!triply_shared.watertight);

    faces.pop();
    faces.extend_from_within(..);
    let doubled = report(&faces);
    assert_eq!(doubled.boundary_edges, 0);
    assert_eq!(doubled.non_manifold_edges, 18);
    assert!(!doubled.watertight);
}

#[test]
fn volume_respects_translation_winding_and_open_surfaces() {
    let (o, x, y, z) = ([0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
    let only = report(&[[x, y, z]]);
    assert_eq!(only.signed_volume, 1.0 / 6.0);
    assert_eq!(only.boundary_edges, 3);
    assert!(!only.watertight);

    let mut faces = [[x, y, z], [o, y, x], [o, x, z], [o, z, y]];
    for face in &mut faces {
        for p in face {
            for (c, offset) in p.iter_mut().zip([1e6, -1e6, 3e6]) {
                *c += offset;
            }
        }
    }
    let tetra = report(&faces);
    assert_eq!(tetra.surface_area, (3.0 + 3.0_f64.sqrt()) * 0.5);
    assert_eq!(tetra.signed_volume, 1.0 / 6.0);
    assert_eq!(tetra.euler_characteristic, 2);
    assert!(tetra.watertight);
    for face in &mut faces {
        face.swap(0, 1);
    }
    let inward = report(&faces);
    assert_eq!(inward.signed_volume, -1.0 / 6.0);
    assert_eq!(inward.boundary_edges, 0);
    assert_eq!(inward.non_manifold_edges, 0);
    assert!(!inward.watertight);
}

#[test]
fn exact_vertices_normalize_signed_zero_and_preserve_subnormals() {
    let mut faces = cube();
    for v in faces[0].iter_mut().flatten() {
        if *v == 0.0 {
            *v = -0.0;
        }
    }
    let zeros = report(&faces);
    assert_eq!(zeros.unique_vertex_count, 8);
    assert_eq!(zeros.bbox_min.map(f64::to_bits), [0; 3]);
    assert!(zeros.watertight);
    faces[0][0][0] = f32::from_bits(1);
    let seam = report(&faces);
    assert_eq!(seam.unique_vertex_count, 9);
    assert_eq!(seam.boundary_edges, 4);
    assert!(!seam.watertight);

    let tiny = f32::from_bits(1);
    let small = report(&[[[0.; 3], [tiny, 0., 0.], [0., tiny, 0.]]]);
    assert_eq!(small.degenerate_triangles, 0);
    assert_eq!(small.surface_area, 0.5 * f64::from(tiny).powi(2));
}

#[test]
fn collapsed_and_collinear_facets_are_counted() {
    let mut faces = cube();
    faces.push([[0.; 3]; 3]);
    faces.push([[1.; 3], [2.; 3], [3.; 3]]);
    let r = report(&faces);
    assert_eq!(r.degenerate_triangles, 2);
    assert_eq!(r.surface_area, 6.0);
    assert!(!r.watertight);
}

#[test]
fn binary_size_precedes_solid_prefix_and_receipt_covers_metadata() {
    let mut bytes = binary(&cube());
    let original = verify(&bytes);
    bytes[..6].copy_from_slice(b"solid ");
    bytes[84..88].copy_from_slice(&(-12.5_f32).to_le_bytes());
    bytes[132..134].copy_from_slice(&0xbeef_u16.to_le_bytes());
    let changed = verify(&bytes);
    assert_ne!(original.sha256, changed.sha256);
    assert_eq!(changed.sha256, format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(
        changed,
        MeshReport {
            sha256: changed.sha256.clone(),
            ..original
        }
    );
    for len in [0, 5, 80, 83, 84, bytes.len() - 1] {
        assert_eq!(
            verify_stl_bytes(&bytes[..len], MeshLimits::default())
                .unwrap_err()
                .code,
            "invalid_stl"
        );
    }
    bytes.push(0);
    assert_eq!(
        verify_stl_bytes(&bytes, MeshLimits::default())
            .unwrap_err()
            .code,
        "invalid_stl"
    );
    let mut forged = header(0);
    assert_eq!(
        verify_stl_bytes(&forged, MeshLimits::default())
            .unwrap_err()
            .code,
        "invalid_stl"
    );
    forged[80..84].fill(0xff);
    assert_eq!(
        verify_stl_bytes(&forged, MeshLimits::default())
            .unwrap_err()
            .code,
        "invalid_stl"
    );
}

#[test]
fn rejects_nonfinite_numbers_and_malformed_ascii_grammar() {
    let sample = ascii(&cube()[..1]);
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for offset in [84, 96, 112, 128] {
            let mut bytes = binary(&cube()[..1]);
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(
                verify_stl_bytes(&bytes, MeshLimits::default())
                    .unwrap_err()
                    .code,
                "invalid_stl"
            );
        }
    }
    for text in [
        String::from("solid\nendsolid"),
        sample.replace("facet normal", "facet"),
        sample.replace("outer loop", "inner loop"),
        sample.replacen("vertex", "point", 1),
        sample.replace("endloop", "vertex 0 1 0 endloop"),
        sample.replace("endfacet", ""),
        sample.replace("endsolid unit cube", "endsolid other"),
        sample.replace("endsolid", "solid"),
        sample.replace("normal 0", "normal NaN"),
        sample.replacen("vertex 0e0", "vertex 1e999", 1),
        sample.replacen("vertex 0e0", "vertex inf", 1),
        sample.replace("facet normal", "facet\0normal"),
        sample.replace("unit cube", "cübë"),
        format!("{sample}junk"),
        format!("{sample}{sample}"),
    ] {
        assert_eq!(
            verify_stl_bytes(text.as_bytes(), MeshLimits::default())
                .unwrap_err()
                .code,
            "invalid_stl",
            "{text}"
        );
    }
    let unnamed_end = sample.replace("endsolid unit cube", "endsolid");
    assert_eq!(verify(unnamed_end.as_bytes()).triangle_count, 1);
}

#[test]
fn byte_triangle_and_reader_limits_are_inclusive_and_bounded() {
    for bytes in [binary(&cube()), ascii(&cube()).into_bytes()] {
        let limits = MeshLimits {
            max_bytes: bytes.len(),
            max_triangles: 12,
        };
        let r = verify_stl_bytes(&bytes, limits).unwrap();
        assert_eq!(verify_stl_reader(Cursor::new(&bytes), limits).unwrap(), r);
        assert_eq!(
            verify_stl_bytes(
                &bytes,
                MeshLimits {
                    max_triangles: 11,
                    ..limits
                }
            )
            .unwrap_err()
            .code,
            "stl_limit"
        );
        assert_eq!(
            verify_stl_bytes(
                &bytes,
                MeshLimits {
                    max_bytes: bytes.len() - 1,
                    ..limits
                }
            )
            .unwrap_err()
            .code,
            "stl_limit"
        );
        let mut reader = Cursor::new(&bytes);
        assert_eq!(
            verify_stl_reader(
                &mut reader,
                MeshLimits {
                    max_bytes: 8,
                    ..limits
                }
            )
            .unwrap_err()
            .code,
            "stl_limit"
        );
        assert_eq!(reader.position(), 9);
    }
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("read error"))
        }
    }
    assert_eq!(
        verify_stl_reader(Broken, MeshLimits::default())
            .unwrap_err()
            .code,
        "stl_io"
    );
}

#[cfg(target_os = "linux")]
fn proc_kib(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .unwrap()
        .split_ascii_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
#[ignore = "run with --release -- --ignored for timing and RSS budgets"]
fn watertight_200k_release_budget() {
    const TRIANGLES: u32 = 200_000;
    // Cross-checked by generating the same binary32 fixture with Python's hashlib.
    const EXPECTED_SHA256: &str =
        "49787b3f7521681f0851183cebff9f01e01f431c88a591f8c3713e4868a35077";
    let mut bytes = header(TRIANGLES);
    box_facets([100, 100, 200], [3.25, -4.5, 1.125], [5., 7., 11.], |t| {
        facet(&mut bytes, t)
    });
    assert_eq!(bytes.len(), 84 + 50 * TRIANGLES as usize);
    // Only the input is resident at baseline. VmHWM also captures allocations
    // that the verifier has freed by the time it returns.
    #[cfg(target_os = "linux")]
    let baseline_kib = proc_kib("VmRSS:");

    let mut sha256_only = [Duration::ZERO; 10];
    let mut total = [Duration::ZERO; 10];
    let mut relative_error = 0.0;
    let mut euler = 0;
    for (hash_sample, total_sample) in sha256_only.iter_mut().zip(&mut total) {
        let start = Instant::now();
        let receipt = format!("{:x}", Sha256::digest(std::hint::black_box(&bytes)));
        *hash_sample = start.elapsed();

        let start = Instant::now();
        let r = verify_stl_bytes(std::hint::black_box(&bytes), MeshLimits::default()).unwrap();
        *total_sample = start.elapsed();
        relative_error = ((r.signed_volume - 385.0) / 385.0).abs();
        euler = r.euler_characteristic;
        assert_eq!(receipt, EXPECTED_SHA256);
        assert_eq!(r.sha256, receipt);
        assert_eq!(r.format, MeshFormat::BinaryStl);
        assert_eq!(r.triangle_count, u64::from(TRIANGLES));
        assert_eq!(r.unique_vertex_count, 100_002);
        assert_eq!(r.bbox_min, [3.25, -4.5, 1.125]);
        assert_eq!(r.bbox_max, [8.25, 2.5, 12.125]);
        assert_eq!(r.extents, [5., 7., 11.]);
        assert!((r.surface_area - 334.0).abs() < 1e-10);
        assert!(relative_error < 1e-4);
        assert_eq!(euler, 2);
        assert_eq!(
            (
                r.degenerate_triangles,
                r.boundary_edges,
                r.non_manifold_edges
            ),
            (0, 0, 0)
        );
        assert!(r.watertight);
    }
    // Nearest-rank percentiles over all ten samples of each operation.
    total.sort_unstable();
    sha256_only.sort_unstable();
    let (total_p50, total_p95) = (total[4], total[9]);
    let (sha256_only_p50, sha256_only_p95) = (sha256_only[4], sha256_only[9]);
    // Geometry overlaps the digest. This difference measures added wall time
    // over a typical standalone digest, including scheduling and run-to-run variation.
    let geometry_overhead_p95 = total_p95.saturating_sub(sha256_only_p50);
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    println!(
        "triangles={TRIANGLES} bytes={} runs=10 total_p50_ms={:.6} total_p95_ms={:.6} \
         sha256_only_p50_ms={:.6} sha256_only_p95_ms={:.6} geometry_plus_overhead_p95_ms={:.6} \
         volume_relative_error={relative_error:e} euler={euler}",
        bytes.len(),
        ms(total_p50),
        ms(total_p95),
        ms(sha256_only_p50),
        ms(sha256_only_p95),
        ms(geometry_overhead_p95),
    );
    #[cfg(target_os = "linux")]
    {
        let growth_kib = proc_kib("VmHWM:").saturating_sub(baseline_kib);
        println!(
            "rss_growth_mib={:.6} ({growth_kib} KiB)",
            growth_kib as f64 / 1024.0
        );
        assert!(growth_kib <= 32 * 1024, "peak RSS growth exceeded 32 MiB");
    }
    assert!(
        geometry_overhead_p95 < Duration::from_millis(25),
        "geometry plus overhead {geometry_overhead_p95:?} reached the 25 ms budget"
    );
    assert!(
        total_p95 < Duration::from_millis(250),
        "total p95 {total_p95:?} reached the 250 ms budget"
    );
}
