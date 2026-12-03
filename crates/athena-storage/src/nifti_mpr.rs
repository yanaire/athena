//! Trilinear reslicing in the brick volume's canonical RAS voxel coordinates.
#![forbid(unsafe_code)]

use crate::{
    nifti_brick::{BrickVolume, BytePlanes, Header, EDGE},
    Result,
};
use athena_core::EngineError;
use std::array::from_fn;

#[derive(Clone, Copy, Debug)]
pub struct ObliquePlane {
    /// RAS voxel coordinates at the image center (between pixels for even sizes).
    pub origin: [f32; 3],
    /// Direction of increasing column. Both axes are normalized before sampling.
    pub u_axis: [f32; 3],
    /// Direction of increasing row. The absolute normalized dot product must be <= 1e-5.
    pub v_axis: [f32; 3],
    /// Number of columns, 1..=1024.
    pub width: usize,
    /// Number of rows, 1..=1024.
    pub height: usize,
    /// Distance in voxels between adjacent pixel centers along either axis.
    pub step: f32,
}

#[derive(Debug)]
pub struct MprSlice {
    pub width: usize,
    pub height: usize,
    /// Physical distance between adjacent column and row sample centers.
    pub spacing: [f32; 2],
    /// Row-major calibrated intensities. Invalid samples are NaN.
    pub values: Vec<f32>,
    pub finite_min: Option<f32>,
    pub finite_max: Option<f32>,
    pub bricks_read: usize,
    /// Actual authenticated payload bytes, excluding the manifest read on open.
    pub payload_bytes_read: u64,
}

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_nifti", message)
}

fn unit(axis: [f32; 3]) -> Result<[f64; 3]> {
    let axis = axis.map(f64::from);
    let norm = axis.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm == 0. {
        return Err(invalid("MPR axes must be finite and nonzero."));
    }
    Ok(axis.map(|v| v / norm))
}

// A zero shell makes a brick contribute zero for corners owned by its
// neighbors. Adding those neighbors' evaluations reconstructs the whole cell.
const PITCH: usize = EDGE + 2;
const STRIDE: [usize; 3] = [1, PITCH, PITCH * PITCH];

struct AxisCell {
    // Contributions to the padded linear index, in canonical corner order.
    offsets: [usize; 2],
    // Inclusive storage brick range, in file order even on flipped axes.
    bricks: [u16; 2],
}

struct Raster {
    width: usize,
    spacing: [f32; 2],
    half_width: f64,
    column: [f64; 3],
    rows: Vec<[f64; 3]>,
    last: [f64; 3],
    cells: [Vec<AxisCell>; 3],
    grid: [usize; 3],
}

impl Raster {
    fn new(plane: &ObliquePlane, h: &Header) -> Result<Self> {
        if !(1..=1024).contains(&plane.width) || !(1..=1024).contains(&plane.height) {
            return Err(invalid("MPR dimensions must each be in 1..=1024."));
        }
        if !plane.origin.iter().all(|x| x.is_finite())
            || !plane.step.is_finite()
            || plane.step <= 0.
        {
            return Err(invalid(
                "MPR requires a finite origin and a positive finite step.",
            ));
        }
        let u = unit(plane.u_axis)?;
        let v = unit(plane.v_axis)?;
        if u.iter().zip(v).map(|(a, b)| a * b).sum::<f64>().abs() > 1e-5 {
            return Err(invalid("MPR axes must be orthogonal."));
        }

        // Permute the plane once. The cell tables apply each storage flip
        // *after* choosing floor and its upper neighbor in increasing RAS.
        let axes = h.storage_axes([0, 1, 2]);
        let storage_order = |ras: [f64; 3]| {
            let mut p = [0.; 3];
            for (axis, value) in axes.into_iter().zip(ras) {
                p[axis] = value;
            }
            p
        };
        let step = f64::from(plane.step);
        let ras_spacing = h.ras_spacing().map(f64::from);
        let spacing = [u, v].map(|dir| {
            let sum = dir
                .into_iter()
                .zip(ras_spacing)
                .map(|(d, s)| (d * s).powi(2))
                .sum::<f64>();
            (sum.sqrt() * step) as f32
        });
        let origin = storage_order(plane.origin.map(f64::from));
        let column = storage_order(u.map(|x| x * step));
        let down = storage_order(v.map(|x| x * step));
        let half_height = (plane.height - 1) as f64 * 0.5;
        let rows = (0..plane.height)
            .map(|y| from_fn(|a| origin[a] + (y as f64 - half_height) * down[a]))
            .collect();
        let cells = from_fn(|axis| {
            let last = h.dims[axis] - 1;
            (0..=last)
                .map(|i| {
                    let pair = [i, (i + 1).min(last)].map(|j| h.display_index(axis, j));
                    let [a, b] = pair.map(|j| (j / EDGE) as u16);
                    AxisCell {
                        offsets: pair.map(|j| (j + 1) * STRIDE[axis]),
                        bricks: [a.min(b), a.max(b)],
                    }
                })
                .collect()
        });
        Ok(Self {
            width: plane.width,
            spacing,
            half_width: (plane.width - 1) as f64 * 0.5,
            column,
            rows,
            cells,
            last: h.dims.map(|d| (d - 1) as f64),
            grid: h.dims.map(|d| d.div_ceil(EDGE)),
        })
    }

    fn point(&self, row: [f64; 3], x: usize) -> [f64; 3] {
        let dx = x as f64 - self.half_width;
        from_fn(|a| row[a] + dx * self.column[a])
    }

    fn footprint(&self, p: [f64; 3]) -> Option<[[u16; 2]; 3]> {
        if (0..3).any(|a| p[a] < 0. || p[a] > self.last[a]) {
            return None;
        }
        Some(from_fn(|a| self.cells[a][p[a] as usize].bricks))
    }

    fn plan(&self, sums: &mut [f64]) -> Vec<BrickWork> {
        let [nx, ny, nz] = self.grid;
        let mut spans = vec![Vec::new(); nx * ny * nz];
        for (y, &row) in self.rows.iter().enumerate() {
            let mut start = 0;
            let mut previous = None;
            // Flush adjacent pixels with the same brick footprint as a run.
            // The sentinel at width closes the final in-bounds run.
            for x in 0..=self.width {
                let next = if x == self.width {
                    None
                } else {
                    self.footprint(self.point(row, x))
                };
                if next == previous {
                    continue;
                }
                if let Some([[x0, x1], [y0, y1], [z0, z1]]) = previous {
                    let run = Span {
                        row: y as u16,
                        start: start as u16,
                        end: x as u16,
                    };
                    for bz in z0..=z1 {
                        for by in y0..=y1 {
                            let base = (usize::from(bz) * ny + usize::from(by)) * nx;
                            for bx in x0..=x1 {
                                spans[base + usize::from(bx)].push(run);
                            }
                        }
                    }
                    sums[y * self.width + start..y * self.width + x].fill(0.);
                }
                previous = next;
                start = x;
            }
        }
        spans
            .into_iter()
            .enumerate()
            .filter(|(_, runs)| !runs.is_empty())
            .map(|(i, spans)| BrickWork {
                brick: [i % nx, i / nx % ny, i / (nx * ny)],
                spans,
            })
            .collect()
    }

    fn interpolate(&self, p: [f64; 3], brick_offset: usize, data: &[f32]) -> f64 {
        // The planner emitted this pixel only for bricks within one voxel
        // of all eight corners. The padded indices are therefore in bounds.
        let floor = p.map(|v| v as u16);
        let [[x0, x1], ys, zs] = from_fn(|a| self.cells[a][usize::from(floor[a])].offsets);
        let [tx, ty, tz]: [f64; 3] = from_fn(|a| p[a] - f64::from(floor[a]));
        let layers = zs.map(|z| {
            let rows = ys.map(|y| {
                let a = f64::from(data[x0 + y + z - brick_offset]);
                let b = f64::from(data[x1 + y + z - brick_offset]);
                (1. - tx) * a + tx * b
            });
            (1. - ty) * rows[0] + ty * rows[1]
        });
        (1. - tz) * layers[0] + tz * layers[1]
    }

    fn accumulate(
        &self,
        volume: &BrickVolume,
        work: &[BrickWork],
        sums: &mut [f64],
    ) -> Result<u64> {
        let mut buffers = volume.brick_buffers();
        let mut data = vec![0.; PITCH.pow(3)];
        let mut bytes = 0;
        for job in work {
            let (extent, planes, len) = volume.read_brick(job.brick, &mut buffers)?;
            decode(volume.header(), extent, planes, &mut data);
            let offset = (job.brick[0] + PITCH * (job.brick[1] + PITCH * job.brick[2])) * EDGE;
            for span in &job.spans {
                let y = usize::from(span.row);
                let row = self.rows[y];
                let start = usize::from(span.start);
                let end = usize::from(span.end);
                for (x, sum) in
                    (start..end).zip(&mut sums[y * self.width + start..y * self.width + end])
                {
                    *sum += self.interpolate(self.point(row, x), offset, &data);
                }
            }
            bytes += len as u64;
        }
        Ok(bytes)
    }
}

#[derive(Clone, Copy)]
struct Span {
    row: u16,
    start: u16,
    end: u16,
}

struct BrickWork {
    brick: [usize; 3],
    spans: Vec<Span>,
}

fn decode(h: &Header, [nx, ny, nz]: [usize; 3], planes: BytePlanes<'_>, data: &mut [f32]) {
    for z in 0..nz {
        for y in 0..ny {
            let start = ((z + 1) * PITCH + y + 1) * PITCH + 1;
            let dst = &mut data[start..start + nx];
            planes.read_row((z * ny + y) * nx, dst);
            if h.slope != 1. || h.intercept != 0. {
                for v in dst {
                    *v = h.calibrate(*v);
                }
            }
        }
    }
}

/// Reslice at `origin + step * ((x - (width-1)/2) * unit(u) + (y - (height-1)/2) * unit(v))`.
/// Integer RAS coordinates denote voxel centers. Samples outside the closed volume
/// bounds are NaN. In each dimension the stencil is floor and floor+1, clamped
/// at the last center. Any nonfinite calibrated corner yields NaN, even at zero
/// weight. Coordinates and interpolation use f64 until the final f32 rounding.
///
/// Each intersected payload (including the one-voxel halo) is authenticated
/// once per call. Each worker holds a single padded brick and reusable I/O buffers.
pub fn oblique_mpr(volume: &BrickVolume, plane: &ObliquePlane) -> Result<MprSlice> {
    let raster = Raster::new(plane, volume.header())?;
    let mut sums = vec![f64::NAN; plane.width * plane.height];
    let work = raster.plan(&mut sums);
    let bricks_read = work.len();
    let payload_bytes_read =
        if bricks_read >= 8 && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1) {
            let (first, second) = work.split_at(bricks_read / 2);
            let mut other = vec![0.; sums.len()];
            let bytes = std::thread::scope(|scope| -> Result<u64> {
                let worker = std::thread::Builder::new()
                    .spawn_scoped(scope, || raster.accumulate(volume, second, &mut other));
                let Ok(worker) = worker else {
                    return raster.accumulate(volume, &work, &mut sums);
                };
                let first_bytes = raster.accumulate(volume, first, &mut sums);
                let second_bytes = worker.join().unwrap();
                Ok(first_bytes? + second_bytes?)
            })?;
            for (sum, partial) in sums.iter_mut().zip(other) {
                *sum += partial;
            }
            bytes
        } else if bricks_read > 0 {
            raster.accumulate(volume, &work, &mut sums)?
        } else {
            0
        };
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    let values = sums
        .into_iter()
        .map(|sum| {
            let v = sum as f32;
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
                v
            } else {
                f32::NAN
            }
        })
        .collect();
    Ok(MprSlice {
        width: plane.width,
        height: plane.height,
        spacing: raster.spacing,
        values,
        finite_min: (lo <= hi).then_some(lo),
        finite_max: (lo <= hi).then_some(hi),
        bricks_read,
        payload_bytes_read,
    })
}
