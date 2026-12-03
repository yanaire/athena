//! Bounded verification of a single binary or ASCII STL solid. Lengths are in
//! the model's units. Winding determines volume and stored normals are advisory.
#![forbid(unsafe_code)]

use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::{Entry, HashMap};
use std::io::Read;

#[derive(Clone, Copy, Debug)]
pub struct MeshLimits {
    pub max_triangles: usize,
    pub max_bytes: usize,
}

impl Default for MeshLimits {
    fn default() -> Self {
        Self {
            max_triangles: 1_000_000,
            max_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeshFormat {
    BinaryStl,
    AsciiStl,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeshReport {
    pub format: MeshFormat,
    pub sha256: String,
    pub triangle_count: u64,
    pub unique_vertex_count: u64,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
    pub extents: [f64; 3],
    pub surface_area: f64,
    pub signed_volume: f64,
    pub degenerate_triangles: u64,
    /// Number of directed incidences left after pairing opposite half-edges.
    pub boundary_edges: u64,
    /// Number of distinct undirected edges having a repeated direction.
    pub non_manifold_edges: u64,
    pub euler_characteristic: i64,
    pub watertight: bool,
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_stl", message)
}

fn limit(message: &'static str) -> EngineError {
    EngineError::new("stl_limit", message)
}

/// Verify the exact input, including its header, whitespace and attribute bytes
/// in the receipt. Coordinates in both encodings use STL's binary32 precision.
pub fn verify_stl_bytes(bytes: &[u8], limits: MeshLimits) -> Result<MeshReport, EngineError> {
    if bytes.len() > limits.max_bytes {
        return Err(limit("STL exceeds the byte limit."));
    }
    if let Some((header, facets)) = bytes.split_at_checked(84) {
        let count = u32::from_le_bytes(header[80..84].try_into().unwrap());
        if u64::from(count) * 50 == facets.len() as u64 {
            if count == 0 {
                return Err(invalid("STL contains no triangles."));
            }
            if count as usize > limits.max_triangles {
                return Err(limit("STL exceeds the triangle limit."));
            }
            let geometry = || parse_binary(facets, count as usize)?.report(MeshFormat::BinaryStl);
            // The digest has a serial dependency across blocks. Overlap it with
            // geometry for large files while borrowing the same immutable bytes.
            if bytes.len() >= 1024 * 1024 {
                return std::thread::scope(|scope| {
                    let worker =
                        std::thread::Builder::new().spawn_scoped(scope, || crate::digest(bytes));
                    let mut report = geometry()?;
                    report.sha256 = match worker {
                        Ok(worker) => worker.join().map_err(|_| {
                            EngineError::new("stl_receipt", "STL digest worker failed.")
                        })?,
                        Err(_) => crate::digest(bytes),
                    };
                    Ok(report)
                });
            }
            let mut report = geometry()?;
            report.sha256 = crate::digest(bytes);
            return Ok(report);
        }
    }
    let mut report = parse_ascii(bytes, limits.max_triangles)?.report(MeshFormat::AsciiStl)?;
    report.sha256 = crate::digest(bytes);
    Ok(report)
}

/// Read at most one byte beyond the limit, even for a reader without a known length.
pub fn verify_stl_reader(reader: impl Read, limits: MeshLimits) -> Result<MeshReport, EngineError> {
    let mut bytes = Vec::new();
    reader
        .take((limits.max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| EngineError::new("stl_io", "Could not read STL bytes."))?;
    verify_stl_bytes(&bytes, limits)
}

fn parse_binary(facets: &[u8], count: usize) -> Result<Mesh, EngineError> {
    let mut mesh = Mesh::new(count);
    for record in facets.as_chunks::<50>().0 {
        let words = record.as_chunks::<4>().0;
        let point = |i: usize| {
            [
                f32::from_le_bytes(words[i]),
                f32::from_le_bytes(words[i + 1]),
                f32::from_le_bytes(words[i + 2]),
            ]
        };
        if !point(0).into_iter().all(f32::is_finite) {
            return Err(invalid("STL normal must be finite."));
        }
        mesh.triangle([point(3), point(6), point(9)])?;
    }
    Ok(mesh)
}

fn solid_name<'a>(line: &'a str, keyword: &str) -> Result<&'a str, EngineError> {
    let (word, name) = line.trim_ascii().split_at(
        line.trim_ascii()
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(line.trim_ascii().len()),
    );
    if word != keyword {
        return Err(invalid("Expected an STL solid delimiter."));
    }
    Ok(name.trim_ascii())
}

fn expect(tokens: &mut std::str::SplitAsciiWhitespace<'_>, word: &str) -> Result<(), EngineError> {
    if tokens.next() != Some(word) {
        return Err(invalid("Malformed ASCII STL facet."));
    }
    Ok(())
}

fn triple(tokens: &mut std::str::SplitAsciiWhitespace<'_>) -> Result<[f32; 3], EngineError> {
    let mut point = [0.0; 3];
    for value in &mut point {
        *value = tokens
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|n| n.is_finite())
            .ok_or_else(|| invalid("Expected a finite STL number."))?;
    }
    Ok(point)
}

fn parse_ascii(bytes: &[u8], max_triangles: usize) -> Result<Mesh, EngineError> {
    if !bytes
        .iter()
        .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace())
    {
        return Err(invalid("Invalid binary length or non-ASCII STL data."));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("Invalid STL text."))?;
    let (opening, rest) = text
        .trim_ascii()
        .split_once(['\r', '\n'])
        .ok_or_else(|| invalid("Missing STL solid delimiters."))?;
    let (body, closing) = rest.rsplit_once(['\r', '\n']).unwrap_or(("", rest));
    let name = solid_name(opening, "solid")?;
    let end_name = solid_name(closing, "endsolid")?;
    if !end_name.is_empty() && end_name != name {
        return Err(invalid("STL solid names differ."));
    }

    let mut mesh = Mesh::new(0);
    let mut tokens = body.split_ascii_whitespace();
    while let Some(word) = tokens.next() {
        if word != "facet" {
            return Err(invalid("Expected an STL facet."));
        }
        if mesh.triangles >= max_triangles {
            return Err(limit("STL exceeds the triangle limit."));
        }
        expect(&mut tokens, "normal")?;
        triple(&mut tokens)?;
        expect(&mut tokens, "outer")?;
        expect(&mut tokens, "loop")?;
        let mut points = [[0.0; 3]; 3];
        for point in &mut points {
            expect(&mut tokens, "vertex")?;
            *point = triple(&mut tokens)?;
        }
        expect(&mut tokens, "endloop")?;
        expect(&mut tokens, "endfacet")?;
        mesh.triangle(points)?;
    }
    Ok(mesh)
}

/// Compensated sums retain small contributions across differently sized facets.
#[derive(Default)]
struct Sum {
    total: f64,
    correction: f64,
}

impl Sum {
    fn add(&mut self, value: f64) {
        let corrected = value - self.correction;
        let next = self.total + corrected;
        self.correction = (next - self.total) - corrected;
        self.total = next;
    }
}

struct Mesh {
    vertices: HashMap<[u32; 3], u32>,
    edges: Vec<u64>,
    triangles: usize,
    degenerate: u64,
    min: [f64; 3],
    max: [f64; 3],
    twice_area: Sum,
    six_volume: Sum,
}

impl Mesh {
    fn new(triangles: usize) -> Self {
        Self {
            vertices: HashMap::with_capacity(triangles / 2 + 2),
            edges: Vec::with_capacity(3 * triangles),
            triangles: 0,
            degenerate: 0,
            min: [f64::INFINITY; 3],
            max: [f64::NEG_INFINITY; 3],
            twice_area: Sum::default(),
            six_volume: Sum::default(),
        }
    }

    fn vertex(&mut self, point: [f32; 3]) -> Result<u32, EngineError> {
        if !point.into_iter().all(f32::is_finite) {
            return Err(invalid("STL vertex must be finite."));
        }
        let key = point.map(|x| if x == 0.0 { 0 } else { x.to_bits() });
        let next = self.vertices.len();
        match self.vertices.entry(key) {
            Entry::Occupied(found) => Ok(*found.get()),
            Entry::Vacant(slot) => {
                // Reserve u32::MAX so the oriented edge rank fits into a u64.
                if next >= u32::MAX as usize {
                    return Err(limit("STL exceeds the vertex index range."));
                }
                for (axis, bits) in key.into_iter().enumerate() {
                    let x = f64::from(f32::from_bits(bits));
                    self.min[axis] = self.min[axis].min(x);
                    self.max[axis] = self.max[axis].max(x);
                }
                slot.insert(next as u32);
                Ok(next as u32)
            }
        }
    }

    fn triangle(&mut self, points: [[f32; 3]; 3]) -> Result<(), EngineError> {
        let [a, b, c] = points;
        let ids = [self.vertex(a)?, self.vertex(b)?, self.vertex(c)?];
        self.edges.extend_from_slice(&[
            edge(ids[0], ids[1]),
            edge(ids[1], ids[2]),
            edge(ids[2], ids[0]),
        ]);
        let [a, b, c] = points.map(|p| p.map(f64::from));
        let ab: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
        let ac: [f64; 3] = std::array::from_fn(|i| c[i] - a[i]);
        let [x, y, z] = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let twice_area = (x * x + y * y + z * z).sqrt();
        self.twice_area.add(twice_area);
        // a · ((b - a) × (c - a)) = a · (b × c), also for open meshes.
        self.six_volume.add(a[0] * x + a[1] * y + a[2] * z);
        self.degenerate += u64::from(twice_area == 0.0);
        self.triangles += 1;
        Ok(())
    }

    fn report(mut self, format: MeshFormat) -> Result<MeshReport, EngineError> {
        if self.triangles == 0 {
            return Err(invalid("STL contains no triangles."));
        }
        let vertices = self.vertices.len();
        drop(self.vertices);
        self.edges.sort_unstable();
        let mut unique_edges = 0;
        let mut boundary = 0;
        let mut non_manifold = 0;
        for group in self.edges.chunk_by(|a, b| a >> 1 == b >> 1) {
            let forward = group.partition_point(|edge| edge & 1 == 0);
            let reverse = group.len() - forward;
            unique_edges += 1;
            boundary += forward.abs_diff(reverse) as u64;
            non_manifold += u64::from(forward > 1 || reverse > 1);
        }
        let signed_volume = self.six_volume.total / 6.0;
        Ok(MeshReport {
            format,
            sha256: String::new(),
            triangle_count: self.triangles as u64,
            unique_vertex_count: vertices as u64,
            bbox_min: self.min,
            bbox_max: self.max,
            extents: std::array::from_fn(|i| self.max[i] - self.min[i]),
            surface_area: self.twice_area.total * 0.5,
            signed_volume,
            degenerate_triangles: self.degenerate,
            boundary_edges: boundary,
            non_manifold_edges: non_manifold,
            euler_characteristic: vertices as i64 - unique_edges + self.triangles as i64,
            watertight: self.triangles >= 4
                && self.degenerate == 0
                && boundary == 0
                && non_manifold == 0
                && signed_volume > 0.0,
        })
    }
}

// For larger endpoint h, unordered pairs occupy h+1 consecutive ranks,
// starting at h*(h+1)/2. The low bit of the packed key records winding.
fn edge(a: u32, b: u32) -> u64 {
    let hi = u64::from(a.max(b));
    let lo = u64::from(a.min(b));
    hi * (hi + 1) + 2 * lo + u64::from(a > b)
}
