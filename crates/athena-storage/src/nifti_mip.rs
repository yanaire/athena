//! Finite maximum projections and 4× max pooling in increasing RAS coordinates.
#![forbid(unsafe_code)]

use crate::{
    nifti_brick::{BrickVolume, BytePlanes, Header, Slice, EDGE},
    Result,
};
use athena_core::EngineError;
use std::ops::Range;

pub const OVERVIEW_FACTOR: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Axial,
    Coronal,
    Sagittal,
}

impl Axis {
    /// Horizontal, vertical, and projection axes in RAS order.
    pub fn plane(self) -> [usize; 3] {
        match self {
            Self::Axial => [0, 1, 2],
            Self::Coronal => [0, 2, 1],
            Self::Sagittal => [1, 2, 0],
        }
    }
}

#[derive(Debug)]
pub struct MipSlice {
    pub axis: Axis,
    pub start: usize,
    pub thickness: usize,
    pub width: usize,
    pub height: usize,
    /// Row-major calibrated maxima. NaN where all samples were nonfinite.
    pub values: Vec<f32>,
    pub finite_min: Option<f32>,
    pub finite_max: Option<f32>,
    pub bricks_read: usize,
    /// Authenticated payload only, excluding the manifest.
    pub payload_bytes_read: usize,
}

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_nifti", message)
}

// The reductions replace all nonfinite inputs with -∞ (an empty cell).
fn peak(a: f32, b: f32) -> f32 {
    if b > a {
        b
    } else {
        a
    }
}

fn finish(values: &mut [f32]) -> Option<[f32; 2]> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for v in values {
        if *v == f32::NEG_INFINITY {
            *v = f32::NAN;
        } else {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
    }
    (lo <= hi).then_some([lo, hi])
}

// Decode only the selected rows. Each row runs in increasing anatomical
// direction along storage axis 0, even for permuted and flipped affines.
fn visit_rows(
    h: &Header,
    origin: [usize; 3],
    extent: [usize; 3],
    planes: BytePlanes<'_>,
    [xs, ys, zs]: [Range<usize>; 3],
    mut visit: impl FnMut([usize; 3], &[f32]),
) {
    let x = h.display_index(
        0,
        origin[0] + if h.positive[0] { xs.start } else { xs.end - 1 },
    );
    let mut row = [0.; EDGE];
    let row = &mut row[..xs.len()];
    for k in zs {
        let z = h.display_index(2, origin[2] + k);
        for j in ys.clone() {
            let base = (k * extent[1] + j) * extent[0] + xs.start;
            planes.read_row(base, row);
            for dst in row.iter_mut() {
                let v = h.calibrate(*dst);
                *dst = if v.is_finite() { v } else { f32::NEG_INFINITY };
            }
            if !h.positive[0] {
                row.reverse();
            }
            visit([x, h.display_index(1, origin[1] + j), z], row);
        }
    }
}

// Reduce each brick in contiguous storage order. Only the reduced plane needs
// the permutation and flips into display coordinates.
struct SlabBrick<'a> {
    header: &'a Header,
    axes: [usize; 3],
    origin: [usize; 3],
    extent: [usize; 3],
    slab: Range<usize>,
    first_row: usize,
}

impl SlabBrick<'_> {
    fn project<const N: usize>(
        &self,
        lanes: [&[u8]; N],
        decode: impl Fn([u8; N]) -> f32,
        values: &mut [f32],
    ) {
        let h = self.header;
        if h.slope == 1. && h.intercept == 0. {
            self.reduce(lanes, decode, values);
        } else {
            self.reduce(lanes, |bytes| decode(bytes) * h.slope + h.intercept, values);
        }
    }

    fn reduce<const N: usize>(
        &self,
        lanes: [&[u8]; N],
        decode: impl Fn([u8; N]) -> f32,
        values: &mut [f32],
    ) {
        let [u, _, fixed] = self.axes;
        let [nx, ny, nz] = self.extent;
        let mut tile = [f32::NEG_INFINITY; EDGE * EDGE];
        let merge = |best, bytes| {
            let sample = decode(bytes);
            if sample.is_finite() {
                peak(best, sample)
            } else {
                best
            }
        };
        let accumulate = |dst: &mut [f32], base: usize| {
            let src = lanes.map(|p| &p[base..base + dst.len()]);
            for (i, best) in dst.iter_mut().enumerate() {
                *best = merge(*best, src.map(|p| p[i]));
            }
        };
        let (fast, slow) = match fixed {
            0 => {
                for (row, best) in tile[..ny * nz].iter_mut().enumerate() {
                    let base = row * nx;
                    let src = lanes.map(|p| &p[base + self.slab.start..base + self.slab.end]);
                    let sample = |best, i: usize| merge(best, src.map(|p| p[i]));
                    // Preserve the first maximum for ties between signed zeros.
                    let xs = 0..self.slab.len();
                    *best = if self.header.positive[0] {
                        xs.fold(*best, sample)
                    } else {
                        xs.rev().fold(*best, sample)
                    };
                }
                (1, 2)
            }
            1 => {
                for (z, row) in tile[..nx * nz].chunks_exact_mut(nx).enumerate() {
                    for y in self.slab.clone() {
                        accumulate(row, (z * ny + y) * nx);
                    }
                }
                (0, 2)
            }
            _ => {
                for z in self.slab.clone() {
                    accumulate(&mut tile[..nx * ny], z * nx * ny);
                }
                (0, 1)
            }
        };
        let width = self.header.dims[u];
        for j in 0..self.extent[slow] {
            let y = self.header.display_index(slow, self.origin[slow] + j);
            for i in 0..self.extent[fast] {
                let x = self.header.display_index(fast, self.origin[fast] + i);
                let offset = if u == fast {
                    (y - self.first_row) * width + x
                } else {
                    (x - self.first_row) * width + y
                };
                let best = &mut values[offset];
                *best = peak(*best, tile[j * self.extent[fast] + i]);
            }
        }
    }
}

/// Project the half-open slab starting at `start` in increasing anatomical
/// order. Thickness must be 1..=64 and the entire slab must fit.
pub fn slab_mip(
    volume: &BrickVolume,
    axis: Axis,
    start: usize,
    thickness: usize,
) -> Result<MipSlice> {
    let h = volume.header();
    let [u, v, fixed] = h.storage_axes(axis.plane());
    let depth = h.dims[fixed];
    if !(1..=64).contains(&thickness) || thickness > depth.saturating_sub(start) {
        return Err(invalid("Slab outside volume or thickness outside 1..=64."));
    }
    let first = if h.positive[fixed] {
        start
    } else {
        depth - start - thickness
    };
    let end = first + thickness;
    let (width, height) = (h.dims[u], h.dims[v]);
    let mut values = vec![f32::NEG_INFINITY; width * height];
    let mut ranges = h.dims.map(|n| 0..n.div_ceil(EDGE));
    ranges[fixed] = first / EDGE..end.div_ceil(EDGE);
    let project = |bands: Range<usize>, first_row: usize, output: &mut [f32]| {
        let mut ranges = ranges.clone();
        ranges[v] = bands;
        volume.visit_bricks(ranges, |h, origin, extent, planes| {
            let brick = SlabBrick {
                header: h,
                axes: [u, v, fixed],
                origin,
                extent,
                slab: first.saturating_sub(origin[fixed])..(end - origin[fixed]).min(extent[fixed]),
                first_row,
            };
            match planes {
                BytePlanes::I16(lanes) => {
                    brick.project(lanes, |b| i16::from_le_bytes(b) as f32, output)
                }
                BytePlanes::F32(lanes) => brick.project(lanes, f32::from_le_bytes, output),
            }
        })
    };
    // Split large queries on a vertical brick boundary. Each half owns its
    // output rows and authenticates each of its intersected bricks exactly once.
    let bands = ranges[v].end;
    let mid = bands / 2;
    let (bricks_read, payload_bytes_read) = if mid > 0
        && ranges.iter().map(Range::len).product::<usize>() >= 32
        && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1)
    {
        let split = mid * EDGE;
        let (top, bottom, first_bottom) = if h.positive[v] {
            (0..mid, mid..bands, split)
        } else {
            (mid..bands, 0..mid, height - split)
        };
        let (upper, lower) = values.split_at_mut(first_bottom * width);
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .spawn_scoped(scope, || project(top, 0, upper))
                .ok()?;
            let bottom_result = project(bottom, first_bottom, lower);
            let top_result = worker.join().unwrap();
            Some((top_result, bottom_result))
        })
        .map_or_else(
            || project(0..bands, 0, &mut values),
            |(top, bottom)| {
                let (top_bricks, top_bytes) = top?;
                let (bottom_bricks, bottom_bytes) = bottom?;
                Ok((top_bricks + bottom_bricks, top_bytes + bottom_bytes))
            },
        )?
    } else {
        project(0..bands, 0, &mut values)?
    };
    let range = finish(&mut values);
    Ok(MipSlice {
        axis,
        start,
        thickness,
        width,
        height,
        values,
        finite_min: range.map(|r| r[0]),
        finite_max: range.map(|r| r[1]),
        bricks_read,
        payload_bytes_read,
    })
}

pub fn slab_mip_axial(volume: &BrickVolume, start: usize, thickness: usize) -> Result<MipSlice> {
    slab_mip(volume, Axis::Axial, start, thickness)
}
pub fn slab_mip_coronal(volume: &BrickVolume, start: usize, thickness: usize) -> Result<MipSlice> {
    slab_mip(volume, Axis::Coronal, start, thickness)
}
pub fn slab_mip_sagittal(volume: &BrickVolume, start: usize, thickness: usize) -> Result<MipSlice> {
    slab_mip(volume, Axis::Sagittal, start, thickness)
}

#[derive(Debug)]
pub struct OverviewVolume {
    /// Dimensions in R, A, S order, rounded up to include partial cells.
    pub dims: [usize; 3],
    /// Row-major (R fastest) calibrated maxima. Empty cells contain NaN.
    pub values: Vec<f32>,
    pub bricks_read: usize,
    pub payload_bytes_read: usize,
}

/// Pool 4×4×4 cells anchored at RAS index zero, including partial edge cells.
pub fn overview_4x(volume: &BrickVolume) -> Result<OverviewVolume> {
    let h = volume.header();
    let axes = h.storage_axes([0, 1, 2]);
    let dims = axes.map(|a| h.dims[a].div_ceil(OVERVIEW_FACTOR));
    let mut stride = [0; 3];
    for (axis, step) in axes.into_iter().zip([1, dims[0], dims[0] * dims[1]]) {
        stride[axis] = step;
    }
    let mut values = vec![f32::NEG_INFINITY; dims.iter().product()];
    let ranges = h.dims.map(|n| 0..n.div_ceil(EDGE));
    let (bricks_read, payload_bytes_read) =
        volume.visit_bricks(ranges, |h, origin, extent, planes| {
            visit_rows(
                h,
                origin,
                extent,
                planes,
                extent.map(|n| 0..n),
                |[x, y, z], row| {
                    let mut offset = (x / OVERVIEW_FACTOR) * stride[0]
                        + (y / OVERVIEW_FACTOR) * stride[1]
                        + (z / OVERVIEW_FACTOR) * stride[2];
                    // Reversed partial edge bricks can begin in the middle of a RAS cell.
                    let prefix = (x.next_multiple_of(OVERVIEW_FACTOR) - x).min(row.len());
                    let mut pool = |samples: &[f32]| {
                        values[offset] = samples.iter().copied().fold(values[offset], peak);
                        offset += stride[0];
                    };
                    if prefix != 0 {
                        pool(&row[..prefix]);
                    }
                    let (groups, tail) = row[prefix..].as_chunks::<OVERVIEW_FACTOR>();
                    for group in groups {
                        pool(group);
                    }
                    if !tail.is_empty() {
                        pool(tail);
                    }
                },
            );
        })?;
    for v in &mut values {
        if *v == f32::NEG_INFINITY {
            *v = f32::NAN;
        }
    }
    Ok(OverviewVolume {
        dims,
        values,
        bricks_read,
        payload_bytes_read,
    })
}

impl OverviewVolume {
    /// Extract one row-major plane from the resident overview at a coarse index.
    pub fn slice(&self, axis: Axis, index: usize) -> Result<Slice> {
        let [u, v, fixed] = axis.plane();
        if index >= self.dims[fixed] {
            return Err(invalid("Overview slice index out of bounds."));
        }
        let (width, height) = (self.dims[u], self.dims[v]);
        let stride = [1, self.dims[0], self.dims[0] * self.dims[1]];
        let mut pixels = Vec::with_capacity(width * height);
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for y in 0..height {
            let base = index * stride[fixed] + y * stride[v];
            for x in 0..width {
                let p = self.values[base + x * stride[u]];
                pixels.push(p);
                if p.is_finite() {
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        Ok(Slice {
            width,
            height,
            pixels,
            range: (lo <= hi).then_some([lo, hi]),
            bricks_read: 0,
            bytes_read: 0,
        })
    }
}
