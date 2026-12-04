//! Measures closed, consistently oriented triangle surfaces from the reopened STL bytes.
#![forbid(unsafe_code)]

use std::collections::HashMap;

type Point = [f64; 3];
type Triangle = [Point; 3];
type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Mesh {
    pub triangle_count: usize,
    pub unique_vertex_count: usize,
    pub edge_count: usize,
    pub bbox_min: Point,
    pub bbox_max: Point,
    pub extents: Point,
    pub surface_area: f64,
    pub signed_volume: f64,
}

fn subtract(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross([x, y, z]: Point, [u, v, w]: Point) -> Point {
    [y * w - z * v, z * u - x * w, x * v - y * u]
}

fn parse_ascii(bytes: &[u8], limit: usize) -> Result<Vec<Triangle>> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Invalid ASCII STL encoding.")?;
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    if lines.next().and_then(|l| l.split_ascii_whitespace().next()) != Some("solid")
        || lines
            .next_back()
            .and_then(|l| l.split_ascii_whitespace().next())
            != Some("endsolid")
    {
        return Err("Missing ASCII STL solid delimiters.");
    }
    let mut tokens = lines.flat_map(str::split_ascii_whitespace).peekable();
    fn expect<'a>(tokens: &mut impl Iterator<Item = &'a str>, word: &str) -> Result<()> {
        if tokens.next() == Some(word) {
            Ok(())
        } else {
            Err("Malformed ASCII STL facet.")
        }
    }
    fn point<'a>(tokens: &mut impl Iterator<Item = &'a str>) -> Result<Point> {
        let mut p = [0.; 3];
        for v in &mut p {
            *v = tokens
                .next()
                .and_then(|t| t.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .ok_or("Invalid ASCII STL coordinate.")?;
        }
        Ok(p)
    }

    let mut faces = Vec::new();
    while tokens.peek().is_some() {
        if faces.len() >= limit {
            return Err("STL exceeds triangle budget.");
        }
        expect(&mut tokens, "facet")?;
        expect(&mut tokens, "normal")?;
        point(&mut tokens)?;
        expect(&mut tokens, "outer")?;
        expect(&mut tokens, "loop")?;
        let mut face = [[0.; 3]; 3];
        for p in &mut face {
            expect(&mut tokens, "vertex")?;
            *p = point(&mut tokens)?;
        }
        expect(&mut tokens, "endloop")?;
        expect(&mut tokens, "endfacet")?;
        faces.push(face);
    }
    Ok(faces)
}

fn triangles(bytes: &[u8], limit: usize) -> Result<Vec<Triangle>> {
    // A binary STL may also start with "solid". Its exact record length resolves this case.
    if let Some((header, records)) = bytes.split_at_checked(84) {
        let count = u32::from_le_bytes(header[80..84].try_into().unwrap()) as usize;
        let (records, trailing) = records.as_chunks::<50>();
        if records.len() == count && trailing.is_empty() {
            if count > limit {
                return Err("STL exceeds triangle budget.");
            }
            let mut faces = Vec::with_capacity(count);
            for record in records {
                let raw = |i: usize| {
                    f32::from_le_bytes(record[i * 4..i * 4 + 4].try_into().unwrap()) as f64
                };
                if !(0..12).all(|i| raw(i).is_finite()) {
                    return Err("Non-finite binary STL coordinate.");
                }
                faces.push(std::array::from_fn(|v| {
                    std::array::from_fn(|i| raw(3 + v * 3 + i))
                }));
            }
            return Ok(faces);
        }
    }
    parse_ascii(bytes, limit)
}

pub(super) fn verify(bytes: &[u8], limit: usize) -> Result<Mesh> {
    let faces = triangles(bytes, limit)?;
    let origin = faces.first().ok_or("Empty STL.")?[0];
    let mut min = origin;
    let mut max = origin;
    let mut vertex_ids = HashMap::new();
    // At each vertex, an oriented triangle connects its two neighbors in the vertex link.
    let mut links: Vec<HashMap<usize, usize>> = Vec::new();
    let mut double_area = 0.;
    let mut six_volume = 0.;
    for &[a, b, c] in &faces {
        let normal = cross(subtract(b, a), subtract(c, a));
        let area = normal[0].hypot(normal[1]).hypot(normal[2]);
        if area == 0. || !area.is_finite() {
            return Err("Degenerate STL triangle.");
        }
        double_area += area;
        six_volume += subtract(a, origin)
            .iter()
            .zip(normal)
            .map(|(x, n)| x * n)
            .sum::<f64>();

        let ids = [a, b, c].map(|p| {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
            let key = p.map(|x| if x == 0. { 0 } else { x.to_bits() });
            *vertex_ids.entry(key).or_insert_with(|| {
                links.push(HashMap::new());
                links.len() - 1
            })
        });
        for i in 0..3 {
            if links[ids[i]]
                .insert(ids[(i + 1) % 3], ids[(i + 2) % 3])
                .is_some()
            {
                return Err("Repeated or inconsistently wound STL edge.");
            }
        }
    }
    let unique_vertex_count = links.len();
    let mut degree_sum = 0;
    for mut neighbors in links {
        degree_sum += neighbors.len();
        // Exactly one simple cycle implies two opposite incidences per edge and
        // excludes disjoint fans meeting only at a vertex (a pinched surface).
        if neighbors.len() < 3 {
            return Err("Invalid STL vertex link.");
        }
        let start = *neighbors.keys().next().unwrap();
        let mut cursor = start;
        while let Some(next) = neighbors.remove(&cursor) {
            cursor = next;
        }
        if cursor != start || !neighbors.is_empty() {
            return Err("Open or non-manifold STL vertex link.");
        }
    }
    let extents = subtract(max, min);
    if !double_area.is_finite() || !six_volume.is_finite() || !extents.iter().all(|x| x.is_finite())
    {
        return Err("STL measurement overflow.");
    }
    Ok(Mesh {
        triangle_count: faces.len(),
        unique_vertex_count,
        edge_count: degree_sum / 2,
        bbox_min: min,
        bbox_max: max,
        extents,
        surface_area: double_area / 2.,
        signed_volume: six_volume / 6.,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    fn tetrahedron() -> [Triangle; 4] {
        let a = [10., -5., 1.];
        let b = [12., -5., 1.];
        let c = [10., -2., 1.];
        let d = [10., -5., 5.];
        [[a, c, b], [a, b, d], [a, d, c], [b, c, d]]
    }

    fn ascii(faces: &[Triangle]) -> Vec<u8> {
        let mut text = String::from("solid test fixture\n");
        for face in faces {
            text.push_str("facet normal 0 0 0\nouter loop\n");
            for [x, y, z] in face {
                writeln!(text, "vertex {x} {y} {z}").unwrap();
            }
            text.push_str("endloop\nendfacet\n");
        }
        text.push_str("endsolid test fixture\n");
        text.into_bytes()
    }

    fn binary(faces: &[Triangle]) -> Vec<u8> {
        let mut bytes = vec![0; 80];
        bytes[..5].copy_from_slice(b"solid");
        bytes.extend((faces.len() as u32).to_le_bytes());
        for face in faces {
            bytes.extend([0; 12]);
            for &x in face.iter().flatten() {
                bytes.extend((x as f32).to_le_bytes());
            }
            bytes.extend([0; 2]);
        }
        bytes
    }

    #[test]
    fn measures_both_encodings_and_preserves_winding_sign() {
        let faces = tetrahedron();
        for bytes in [ascii(&faces), binary(&faces)] {
            let m = verify(&bytes, 4).unwrap();
            assert_eq!(
                (m.triangle_count, m.unique_vertex_count, m.edge_count),
                (4, 4, 6)
            );
            assert_eq!(m.bbox_min, [10., -5., 1.]);
            assert_eq!(m.bbox_max, [12., -2., 5.]);
            assert_eq!(m.extents, [2., 3., 4.]);
            assert_eq!(m.signed_volume, 4.);
            assert!(verify(&bytes, 3).is_err());
        }
        let reversed = faces.map(|[a, b, c]| [a, c, b]);
        assert_eq!(verify(&ascii(&reversed), 4).unwrap().signed_volume, -4.);
    }

    #[test]
    fn rejects_open_degenerate_and_nonmanifold_surfaces() {
        let mut faces = tetrahedron();
        assert!(verify(&ascii(&faces[1..]), 4).is_err());
        let mut duplicate = faces.to_vec();
        duplicate.push(faces[0]);
        assert!(verify(&ascii(&duplicate), 5).is_err());
        // Two closed tetrahedra share only their first vertex.
        let origin = faces[0][0];
        let mut pinched = faces.to_vec();
        pinched.extend(faces.map(|f| f.map(|p| std::array::from_fn(|i| 2. * origin[i] - p[i]))));
        assert!(verify(&ascii(&pinched), 8).is_err());
        faces[0].swap(1, 2);
        assert!(verify(&ascii(&faces), 4).is_err());
        faces[0][1] = faces[0][0];
        assert!(verify(&ascii(&faces), 4).is_err());
    }

    #[test]
    fn rejects_invalid_records_and_nonfinite_coordinates() {
        let mut faces = tetrahedron();
        let mut bytes = binary(&faces);
        bytes.pop();
        assert!(verify(&bytes, 4).is_err());
        let malformed = String::from_utf8(ascii(&faces))
            .unwrap()
            .replacen("endfacet", "", 1);
        assert!(verify(malformed.as_bytes(), 4).is_err());
        faces[0][0][2] = f64::NAN;
        for bytes in [ascii(&faces), binary(&faces)] {
            assert!(verify(&bytes, 4).is_err());
        }
    }
}
