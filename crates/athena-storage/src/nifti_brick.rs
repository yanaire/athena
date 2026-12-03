//! Private, authenticated 32³ bricks for a scalar, single-file NIfTI-1 source.
//! Planes use increasing RAS axes (nearest native plane for oblique scans).
//! Intensities retain source scaling. Only finite pixels enter the window range.
use crate::{blob_store::CHUNK_BYTES, files, BlobRef, Result, ScientificBlobStore};
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub(crate) const EDGE: usize = 32;
const MAGIC: &[u8; 8] = b"ATHBRICK";
const VERSION: u16 = 1;
// Magic, version, edge, project hash, ASCII source SHA-256, original NIfTI header.
const PREFIX_LEN: usize = 8 + 2 + 2 + 32 + 64 + 348;
// A little-endian u32 payload length followed by its SHA-256, in XYZ storage order.
const ENTRY_LEN: usize = 4 + 32;
const MAX_BRICKS: usize = 65_536;
const MAX_SLAB_BYTES: usize = 16 << 20;
const MAX_PLANE_PIXELS: usize = 4 << 20;

fn io_error(e: io::Error) -> EngineError {
    EngineError::new("brick_io", format!("NIfTI brick I/O failed: {e}"))
}

fn integrity() -> EngineError {
    EngineError::new("brick_integrity", "NIfTI brick integrity check failed.")
}

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_nifti", message)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Datatype {
    I16,
    F32,
}
impl Datatype {
    fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::F32 => 4,
        }
    }
}

pub type Affine = [[f64; 4]; 4];
const IDENTITY: Affine = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

#[derive(Clone, Debug)]
pub struct Header {
    pub dims: [usize; 3],
    pub datatype: Datatype,
    pub spacing: [f32; 3],
    pub qform_code: i16,
    pub sform_code: i16,
    pub qform: Option<Affine>,
    pub sform: Option<Affine>,
    pub voxel_offset: u64,
    pub little_endian: bool,
    /// Effective intensity scaling. A zero header slope means identity.
    pub slope: f32,
    pub intercept: f32,
    // World axis of each voxel axis, and sign of its direction cosine.
    axes: [usize; 3],
    pub(crate) positive: [bool; 3],
}

impl Header {
    /// Parse the 348-byte header, independent of its container.
    pub fn parse(bytes: &[u8; 348]) -> Result<Self> {
        let size = bytes[..4].try_into().unwrap();
        let little_endian = match (i32::from_le_bytes(size), i32::from_be_bytes(size)) {
            (348, _) => true,
            (_, 348) => false,
            _ => return Err(invalid("Expected a NIfTI-1 header of 348 bytes.")),
        };
        if &bytes[344..] != b"n+1\0" {
            return Err(invalid("Expected single-file NIfTI-1 magic."));
        }
        let short = |i: usize| {
            let a = bytes[i..i + 2].try_into().unwrap();
            if little_endian {
                i16::from_le_bytes(a)
            } else {
                i16::from_be_bytes(a)
            }
        };
        let float = |i: usize| {
            let a = bytes[i..i + 4].try_into().unwrap();
            if little_endian {
                f32::from_le_bytes(a)
            } else {
                f32::from_be_bytes(a)
            }
        };
        let rank = short(40);
        let shape = [short(42), short(44), short(46)];
        if !(3..=7).contains(&rank)
            || shape.iter().any(|&d| d < 1)
            || (4..=rank as usize).any(|d| short(40 + 2 * d) != 1)
        {
            return Err(invalid("Expected one three-dimensional volume."));
        }
        let datatype = match (short(70), short(72)) {
            (4, 16) => Datatype::I16,
            (16, 32) => Datatype::F32,
            _ => return Err(invalid("Expected i16 or f32 and matching bitpix.")),
        };
        let spacing = [float(80), float(84), float(88)];
        let offset = float(108);
        if spacing.iter().any(|v| !v.is_finite() || *v <= 0.)
            || !(352. ..i64::MAX as f32).contains(&offset)
            || offset.fract() != 0.
        {
            return Err(invalid("Invalid voxel spacing or data offset."));
        }
        let (slope, intercept) = if float(112) == 0. {
            (1., 0.)
        } else {
            (float(112), float(116))
        };
        if !slope.is_finite() || !intercept.is_finite() {
            return Err(invalid("Invalid intensity scaling."));
        }
        let qform_code = short(252);
        let sform_code = short(254);
        if qform_code < 0 || sform_code < 0 {
            return Err(invalid("Invalid transform code."));
        }
        let qform = if qform_code > 0 {
            let qfac = float(76);
            if ![-1., 0., 1.].contains(&qfac) {
                return Err(invalid("Invalid quaternion handedness."));
            }
            let xyz = [float(256), float(260), float(264)].map(f64::from);
            let translation = [float(268), float(272), float(276)].map(f64::from);
            Some(quaternion_affine(xyz, translation, spacing, qfac)?)
        } else {
            None
        };
        let mut fallback = IDENTITY;
        for i in 0..3 {
            fallback[i][i] = f64::from(spacing[i]);
        }
        let sform = (sform_code > 0).then(|| {
            let mut matrix = IDENTITY;
            for (i, v) in matrix[..3].iter_mut().flatten().enumerate() {
                *v = f64::from(float(280 + 4 * i));
            }
            matrix
        });
        let (axes, positive) = orientation(sform.or(qform).unwrap_or(fallback))?;
        Ok(Self {
            dims: shape.map(|d| d as usize),
            datatype,
            spacing,
            qform_code,
            sform_code,
            qform,
            sform,
            voxel_offset: offset as u64,
            little_endian,
            slope,
            intercept,
            axes,
            positive,
        })
    }

    /// Orientation of increasing storage indices i, j, k. Prefer sform, then
    /// qform, then the positive diagonal spacing convention.
    pub fn orientation_code(&self) -> String {
        (0..3)
            .map(|i| {
                if self.positive[i] {
                    ['R', 'A', 'S'][self.axes[i]]
                } else {
                    ['L', 'P', 'I'][self.axes[i]]
                }
            })
            .collect()
    }

    /// Dimensions in the RAS axis order used by the orthogonal slice APIs.
    pub fn ras_dims(&self) -> [usize; 3] {
        self.storage_axes([0, 1, 2]).map(|i| self.dims[i])
    }

    /// Physical voxel sizes in the same RAS order as `ras_dims`.
    pub fn ras_spacing(&self) -> [f32; 3] {
        self.storage_axes([0, 1, 2]).map(|i| {
            let s = self.spacing[i];
            if s.is_finite() && s > 0. {
                s
            } else {
                1.
            }
        })
    }

    pub(crate) fn storage_axes(&self, world: [usize; 3]) -> [usize; 3] {
        world.map(|axis| self.axes.iter().position(|&a| a == axis).unwrap())
    }

    pub(crate) fn display_index(&self, axis: usize, i: usize) -> usize {
        if self.positive[axis] {
            i
        } else {
            self.dims[axis] - 1 - i
        }
    }

    fn required_len(&self) -> u64 {
        self.voxel_offset
            + self.dims.map(|n| n as u64).iter().product::<u64>() * self.datatype.bytes() as u64
    }

    fn byte_planes<'a>(&self, data: &'a [u8], voxels: usize) -> BytePlanes<'a> {
        // Order the lanes once, so both single samples and bulk rows use the
        // same little-endian conversion regardless of the source byte order.
        let lane = |n: usize| &data[n * voxels..(n + 1) * voxels];
        match (self.datatype, self.little_endian) {
            (Datatype::I16, true) => BytePlanes::I16([lane(0), lane(1)]),
            (Datatype::I16, false) => BytePlanes::I16([lane(1), lane(0)]),
            (Datatype::F32, true) => BytePlanes::F32([lane(0), lane(1), lane(2), lane(3)]),
            (Datatype::F32, false) => BytePlanes::F32([lane(3), lane(2), lane(1), lane(0)]),
        }
    }

    pub(crate) fn calibrate(&self, value: f32) -> f32 {
        if self.slope == 1. && self.intercept == 0. {
            value
        } else {
            value * self.slope + self.intercept
        }
    }
}

pub(crate) enum BytePlanes<'a> {
    I16([&'a [u8]; 2]),
    F32([&'a [u8]; 4]),
}

impl BytePlanes<'_> {
    fn sample(&self, i: usize) -> f32 {
        match self {
            Self::I16(lanes) => i16::from_le_bytes(lanes.map(|p| p[i])) as f32,
            Self::F32(lanes) => f32::from_le_bytes(lanes.map(|p| p[i])),
        }
    }

    /// Gather a contiguous row from byte-shuffled storage. Checking bounds for
    /// each lane once allows the inner loop to vectorize.
    pub(crate) fn read_row(&self, base: usize, row: &mut [f32]) {
        let end = base + row.len();
        match self {
            Self::I16(lanes) => {
                let [a, b] = lanes.map(|p| &p[base..end]);
                for (i, dst) in row.iter_mut().enumerate() {
                    *dst = i16::from_le_bytes([a[i], b[i]]) as f32;
                }
            }
            Self::F32(lanes) => {
                let [a, b, c, d] = lanes.map(|p| &p[base..end]);
                for (i, dst) in row.iter_mut().enumerate() {
                    *dst = f32::from_le_bytes([a[i], b[i], c[i], d[i]]);
                }
            }
        }
    }
}

fn quaternion_affine(
    [mut b, mut c, mut d]: [f64; 3],
    translation: [f64; 3],
    spacing: [f32; 3],
    qfac: f32,
) -> Result<Affine> {
    let norm = b * b + c * c + d * d;
    if !norm.is_finite() || norm > 1.000_001 || translation.iter().any(|x| !x.is_finite()) {
        return Err(invalid("Invalid quaternion or translation."));
    }
    let a = if 1. - norm < 1e-7 {
        let n = norm.sqrt();
        b /= n;
        c /= n;
        d /= n;
        0.
    } else {
        (1. - norm).sqrt()
    };
    let rotation = [
        [
            a * a + b * b - c * c - d * d,
            2. * (b * c - a * d),
            2. * (b * d + a * c),
        ],
        [
            2. * (b * c + a * d),
            a * a + c * c - b * b - d * d,
            2. * (c * d - a * b),
        ],
        [
            2. * (b * d - a * c),
            2. * (c * d + a * b),
            a * a + d * d - c * c - b * b,
        ],
    ];
    let mut scale = spacing.map(f64::from);
    if qfac < 0. {
        scale[2] = -scale[2];
    }
    let mut matrix = IDENTITY;
    for i in 0..3 {
        for (j, &s) in scale.iter().enumerate() {
            matrix[i][j] = rotation[i][j] * s;
        }
        matrix[i][3] = translation[i];
    }
    Ok(matrix)
}

fn orientation(m: Affine) -> Result<([usize; 3], [bool; 3])> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if m.iter().flatten().any(|v| !v.is_finite()) || det == 0. {
        return Err(invalid("Invalid spatial affine."));
    }
    let norms: [f64; 3] = std::array::from_fn(|i| m[0][i].hypot(m[1][i]).hypot(m[2][i]));
    let mut best = [0, 1, 2];
    let mut score = f64::NEG_INFINITY;
    for (axes, parity) in [
        ([0, 1, 2], 1.),
        ([1, 2, 0], 1.),
        ([2, 0, 1], 1.),
        ([0, 2, 1], -1.),
        ([1, 0, 2], -1.),
        ([2, 1, 0], -1.),
    ] {
        let cosines: [f64; 3] = std::array::from_fn(|i| m[axes[i]][i] / norms[i]);
        let sum: f64 = cosines.iter().map(|c| c.abs()).sum();
        if (parity * cosines.iter().product::<f64>()).signum() == det.signum() && sum > score {
            score = sum;
            best = axes;
        }
    }
    Ok((best, std::array::from_fn(|i| m[best[i]][i] >= 0.)))
}

/// Trusted receipt to retain with the source BlobRef. It authenticates the complete
/// header and ordered digest table, including the project and source identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrickRef {
    pub manifest_sha256: [u8; 32],
}

#[derive(Debug)]
pub struct Slice {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<f32>,
    /// Inclusive calibrated minimum and maximum, or None if no pixel is finite.
    pub range: Option<[f32; 2]>,
    pub bricks_read: usize,
    /// Actual authenticated payload bytes read (excluding the manifest read on open).
    pub bytes_read: usize,
}

fn check_source(store: &ScientificBlobStore, project: &str, source: &BlobRef) -> Result<()> {
    if project != source.project_id || store.metadata(project, &source.sha256)? != *source {
        return Err(integrity());
    }
    Ok(())
}

// Sequential adapter for the store's project-scoped, authenticated range API.
// Read ahead at most one chunk. Finish checks the complete source SHA, including
// any extensions before the voxels and trailing data after the last slab.
struct SourceReader<'a> {
    store: &'a ScientificBlobStore,
    source: &'a BlobRef,
    next: u64,
    buffered: io::Cursor<Vec<u8>>,
    hash: Sha256,
}

impl ScientificBlobStore {
    fn open_reader<'a>(&'a self, project: &str, source: &'a BlobRef) -> Result<SourceReader<'a>> {
        check_source(self, project, source)?;
        Ok(SourceReader {
            store: self,
            source,
            next: 0,
            buffered: io::Cursor::default(),
            hash: Sha256::new(),
        })
    }
}

impl Read for SourceReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !buf.is_empty() && self.buffered.position() == self.buffered.get_ref().len() as u64 {
            let len = (self.source.size_bytes - self.next).min(CHUNK_BYTES as u64) as usize;
            if len == 0 {
                return Ok(0);
            }
            let chunk = self
                .store
                .read_range(&self.source.project_id, &self.source.sha256, self.next, len)
                .map_err(io::Error::other)?;
            self.hash.update(&chunk);
            self.next += len as u64;
            self.buffered = io::Cursor::new(chunk);
        }
        self.buffered.read(buf)
    }
}

impl SourceReader<'_> {
    fn finish(mut self) -> Result<()> {
        io::copy(&mut self, &mut io::sink()).map_err(io_error)?;
        if format!("{:x}", self.hash.finalize()) != self.source.sha256 {
            return Err(integrity());
        }
        Ok(())
    }
}

struct Layout {
    dims: [usize; 3],
    grid: [usize; 3],
    elem: usize,
}

impl Layout {
    fn new(h: &Header) -> Result<Self> {
        let [x, y, z] = h.dims;
        let elem = h.datatype.bytes();
        let grid = h.dims.map(|d| d.div_ceil(EDGE));
        // NIfTI-1 dimensions are positive i16s. Check products in u64 before
        // converting to native allocation sizes, including on 32-bit targets.
        if grid.map(|n| n as u64).iter().product::<u64>() > MAX_BRICKS as u64
            || x as u64 * y as u64 * z.min(EDGE) as u64 * elem as u64 > MAX_SLAB_BYTES as u64
            || (x * y).max(x * z).max(y * z) > MAX_PLANE_PIXELS
        {
            return Err(invalid("Brick, slab or plane limit exceeded."));
        }
        Ok(Self {
            dims: h.dims,
            grid,
            elem,
        })
    }

    fn count(&self) -> usize {
        self.grid.iter().product()
    }

    fn extent(&self, brick: [usize; 3]) -> [usize; 3] {
        std::array::from_fn(|i| EDGE.min(self.dims[i] - EDGE * brick[i]))
    }

    fn ordinal(&self, [x, y, z]: [usize; 3]) -> usize {
        (z * self.grid[1] + y) * self.grid[0] + x
    }
}

fn directory(dir: &Path, create: bool, windows_acl_helper: Option<&Path>) -> Result<PathBuf> {
    files::private_directory(
        &std::path::absolute(dir).map_err(io_error)?,
        create,
        windows_acl_helper,
    )
}

fn filename(source: &BlobRef) -> String {
    format!(
        "brick-{:x}-{}.nb1",
        Sha256::digest(source.project_id.as_bytes()),
        source.sha256
    )
}

fn prefix(source: &BlobRef, header: &[u8; 348]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(PREFIX_LEN);
    bytes.extend(MAGIC);
    bytes.extend(VERSION.to_le_bytes());
    bytes.extend((EDGE as u16).to_le_bytes());
    bytes.extend(Sha256::digest(source.project_id.as_bytes()));
    bytes.extend(source.sha256.as_bytes());
    bytes.extend(header);
    bytes
}

// Byte shuffle separates exponent and mantissa bytes for lossless dictionary
// coding. A dictionary indexes consecutive 32-byte strings. Use the literal
// byte planes for incompressible or unaligned bricks. Both forms are bounded
// by the exact voxel extent, including at the volume edges.
fn pack(planes: &[u8]) -> Vec<u8> {
    let (blocks, tail) = planes.as_chunks::<32>();
    if !tail.is_empty() || blocks.is_empty() {
        return planes.to_vec();
    }
    let mut ids = HashMap::new();
    let mut dictionary = Vec::<u8>::new();
    let mut indices = Vec::with_capacity(blocks.len() * 2);
    for block in blocks {
        let id = ids.entry(block).or_insert_with(|| {
            let id = (dictionary.len() / 32) as u16; // at most 4096 per f32 brick
            dictionary.extend(block);
            id
        });
        if blocks.len() * 2 + dictionary.len() >= planes.len() {
            return planes.to_vec();
        }
        indices.extend(id.to_le_bytes());
    }
    indices.extend(dictionary);
    indices
}

fn unpack<'a>(encoded: &'a [u8], size: usize, scratch: &'a mut Vec<u8>) -> Result<&'a [u8]> {
    if encoded.len() == size {
        return Ok(encoded);
    }
    let index_len = size / 32 * 2;
    if !size.is_multiple_of(32) || encoded.len() <= index_len {
        return Err(integrity());
    }
    let (indices, dictionary) = encoded.split_at(index_len);
    let (blocks, tail) = dictionary.as_chunks::<32>();
    if !tail.is_empty() {
        return Err(integrity());
    }
    scratch.resize(size, 0);
    for (dst, &index) in scratch
        .as_chunks_mut::<32>()
        .0
        .iter_mut()
        .zip(indices.as_chunks::<2>().0)
    {
        *dst = *blocks
            .get(u16::from_le_bytes(index) as usize)
            .ok_or_else(integrity)?;
    }
    Ok(scratch)
}

fn byte_planes(slab: &[u8], layout: &Layout, brick: [usize; 3], out: &mut Vec<u8>) {
    let [nx, ny, _] = layout.dims;
    let [dx, dy, dz] = layout.extent(brick);
    let [x, y, _] = brick.map(|v| v * EDGE);
    let elem = layout.elem;
    out.clear();
    for lane in 0..elem {
        for k in 0..dz {
            for j in y..y + dy {
                let start = ((k * ny + j) * nx + x) * elem;
                let row = &slab[start..start + dx * elem];
                out.extend(row[lane..].iter().step_by(elem));
            }
        }
    }
}

/// Build and atomically publish a companion. The directory must be local and
/// application-owned. Retrying an identical build verifies the existing file.
pub fn build(
    store: &ScientificBlobStore,
    project: &str,
    source: &BlobRef,
    dir: &Path,
) -> Result<BrickRef> {
    build_with_helper(store, project, source, dir, None)
}

pub fn build_with_helper(
    store: &ScientificBlobStore,
    project: &str,
    source: &BlobRef,
    dir: &Path,
    windows_acl_helper: Option<&Path>,
) -> Result<BrickRef> {
    let mut source_reader = store.open_reader(project, source)?;
    let mut input = BufReader::new(&mut source_reader);
    let gzip = input
        .fill_buf()
        .map_err(io_error)?
        .starts_with(&[0x1f, 0x8b]);
    let mut decoder;
    let reader: &mut dyn Read = if gzip {
        decoder = flate2::bufread::MultiGzDecoder::new(input);
        &mut decoder
    } else {
        &mut input
    };
    let mut raw = [0; 348];
    reader.read_exact(&mut raw).map_err(io_error)?;
    let h = Header::parse(&raw)?;
    if !gzip && h.required_len() > source.size_bytes {
        return Err(invalid("Truncated volume."));
    }
    let layout = Layout::new(&h)?;
    let skip = h.voxel_offset - raw.len() as u64;
    if io::copy(&mut reader.take(skip), &mut io::sink()).map_err(io_error)? != skip {
        return Err(invalid("Truncated NIfTI voxel offset."));
    }

    let dir = directory(dir, true, windows_acl_helper)?;
    let path = dir.join(filename(source));
    let mut stage = tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
    files::protect_temporary(stage.path(), windows_acl_helper)?;
    let mut manifest = prefix(source, &raw);
    let manifest_len = PREFIX_LEN + layout.count() * ENTRY_LEN;
    manifest.reserve_exact(manifest_len - manifest.len());
    stage
        .seek(SeekFrom::Start(manifest_len as u64))
        .map_err(io_error)?;
    let [nx, ny, nz] = h.dims;
    let plane_bytes = nx * ny * layout.elem;
    let mut slab = vec![0; plane_bytes * EDGE.min(nz)];
    let mut planes = Vec::with_capacity(EDGE.pow(3) * layout.elem);
    for z in 0..layout.grid[2] {
        let used = EDGE.min(nz - z * EDGE) * plane_bytes;
        reader.read_exact(&mut slab[..used]).map_err(io_error)?;
        for y in 0..layout.grid[1] {
            for x in 0..layout.grid[0] {
                byte_planes(&slab[..used], &layout, [x, y, z], &mut planes);
                let encoded = pack(&planes);
                manifest.extend((encoded.len() as u32).to_le_bytes());
                manifest.extend(Sha256::digest(&encoded));
                stage.write_all(&encoded).map_err(io_error)?;
            }
        }
    }
    // Read through the gzip trailer (including its CRC) before publishing a
    // companion pinned to the SHA-256 of the original, possibly compressed file.
    if gzip {
        io::copy(reader, &mut io::sink()).map_err(io_error)?;
    }
    source_reader.finish()?;
    stage
        .rewind()
        .and_then(|_| stage.write_all(&manifest))
        .and_then(|_| stage.as_file().sync_all())
        .map_err(io_error)?;
    let receipt = BrickRef {
        manifest_sha256: Sha256::digest(&manifest).into(),
    };
    match stage.persist_noclobber(&path) {
        Ok(_) => {
            #[cfg(unix)]
            File::open(&dir)
                .and_then(|f| f.sync_all())
                .map_err(io_error)?;
        }
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            let existing = BrickVolume::open_with_helper(
                store,
                project,
                source,
                &dir,
                &receipt,
                windows_acl_helper,
            )?;
            let mut buf = Vec::new();
            for entry in &existing.entries {
                existing.read_entry(entry, &mut buf)?;
            }
        }
        Err(e) => return Err(io_error(e.error)),
    }
    Ok(receipt)
}

struct Entry {
    offset: u64,
    len: usize,
    digest: [u8; 32],
}

pub(crate) struct BrickBuffers {
    encoded: Vec<u8>,
    unpacked: Vec<u8>,
}

pub struct BrickVolume {
    file: File,
    #[cfg(not(unix))]
    cursor: std::sync::Mutex<()>,
    header: Header,
    layout: Layout,
    entries: Vec<Entry>,
}

impl BrickVolume {
    fn read_entry(&self, entry: &Entry, buf: &mut Vec<u8>) -> Result<()> {
        buf.resize(entry.len, 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            self.file
                .read_exact_at(buf, entry.offset)
                .map_err(io_error)?;
        }
        #[cfg(not(unix))]
        {
            // Serialize the seek/read pair on platforms using the shared
            // file cursor. Hashing and decoding use each reader's own buffer.
            let _guard = self.cursor.lock().unwrap_or_else(|e| e.into_inner());
            let mut file = &self.file;
            file.seek(SeekFrom::Start(entry.offset))
                .and_then(|_| file.read_exact(buf))
                .map_err(io_error)?;
        }
        if Sha256::digest(&*buf)[..] != entry.digest {
            return Err(integrity());
        }
        Ok(())
    }

    /// Pin the validated manifest in memory. Each slice re-reads and verifies the
    /// entire payload of every intersected brick against these immutable digests.
    pub fn open(
        store: &ScientificBlobStore,
        project: &str,
        source: &BlobRef,
        dir: &Path,
        receipt: &BrickRef,
    ) -> Result<Self> {
        Self::open_with_helper(store, project, source, dir, receipt, None)
    }

    /// Open the companion in the application's brick directory, building it on first use.
    pub fn open_or_build(
        store: &ScientificBlobStore,
        project: &str,
        source: &BlobRef,
        dir: &Path,
        windows_acl_helper: Option<&Path>,
    ) -> Result<(Self, BrickRef)> {
        let digest = store.companion_receipt(project, &source.sha256, "nifti-bricks-v1", || {
            Ok(
                build_with_helper(store, project, source, dir, windows_acl_helper)?
                    .manifest_sha256
                    .to_vec(),
            )
        })?;
        let receipt = BrickRef {
            manifest_sha256: digest.try_into().map_err(|_| integrity())?,
        };
        let volume =
            Self::open_with_helper(store, project, source, dir, &receipt, windows_acl_helper)?;
        Ok((volume, receipt))
    }

    pub fn open_with_helper(
        store: &ScientificBlobStore,
        project: &str,
        source: &BlobRef,
        dir: &Path,
        receipt: &BrickRef,
        windows_acl_helper: Option<&Path>,
    ) -> Result<Self> {
        check_source(store, project, source)?;
        let path = directory(dir, false, windows_acl_helper)?.join(filename(source));
        files::validate_file(&path, windows_acl_helper)?;
        let mut options = File::options();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let mut file = options.open(path).map_err(io_error)?;
        let mut head = [0; PREFIX_LEN];
        file.read_exact(&mut head).map_err(io_error)?;
        let raw = head[PREFIX_LEN - 348..].try_into().unwrap();
        if head[..] != prefix(source, raw) {
            return Err(integrity());
        }
        let header = Header::parse(raw)?;
        let layout = Layout::new(&header)?;
        let mut table = vec![0; layout.count() * ENTRY_LEN];
        file.read_exact(&mut table).map_err(io_error)?;
        if Sha256::new()
            .chain_update(head)
            .chain_update(&table)
            .finalize()[..]
            != receipt.manifest_sha256
        {
            return Err(integrity());
        }
        let mut offset = (PREFIX_LEN + table.len()) as u64;
        let mut entries = Vec::with_capacity(layout.count());
        for (i, record) in table.as_chunks::<ENTRY_LEN>().0.iter().enumerate() {
            let brick = [
                i % layout.grid[0],
                i / layout.grid[0] % layout.grid[1],
                i / (layout.grid[0] * layout.grid[1]),
            ];
            let len = u32::from_le_bytes(record[..4].try_into().unwrap()) as usize;
            if len == 0 || len > layout.extent(brick).iter().product::<usize>() * layout.elem {
                return Err(integrity());
            }
            entries.push(Entry {
                offset,
                len,
                digest: record[4..].try_into().unwrap(),
            });
            offset += len as u64;
        }
        if file.metadata().map_err(io_error)?.len() != offset {
            return Err(integrity());
        }
        Ok(Self {
            file,
            #[cfg(not(unix))]
            cursor: std::sync::Mutex::new(()),
            header,
            layout,
            entries,
        })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub(crate) fn brick_buffers(&self) -> BrickBuffers {
        let capacity = self.layout.extent([0; 3]).iter().product::<usize>() * self.layout.elem;
        BrickBuffers {
            encoded: Vec::with_capacity(capacity),
            unpacked: Vec::with_capacity(capacity),
        }
    }

    /// Authenticate the complete payload before exposing any of its byte planes.
    pub(crate) fn read_brick<'a>(
        &self,
        brick: [usize; 3],
        buffers: &'a mut BrickBuffers,
    ) -> Result<([usize; 3], BytePlanes<'a>, usize)> {
        let entry = &self.entries[self.layout.ordinal(brick)];
        self.read_entry(entry, &mut buffers.encoded)?;
        let extent = self.layout.extent(brick);
        let voxels = extent.iter().product::<usize>();
        let data = unpack(
            &buffers.encoded,
            voxels * self.layout.elem,
            &mut buffers.unpacked,
        )?;
        Ok((extent, self.header.byte_planes(data, voxels), entry.len))
    }

    /// Visit authenticated, unpacked byte planes in file order. Both I/O buffers
    /// are sized once and reused even when a partial brick precedes a full one.
    pub(crate) fn visit_bricks(
        &self,
        ranges: [std::ops::Range<usize>; 3],
        mut visit: impl FnMut(&Header, [usize; 3], [usize; 3], BytePlanes<'_>),
    ) -> Result<(usize, usize)> {
        let mut buffers = self.brick_buffers();
        let mut bricks_read = 0;
        let mut bytes_read = 0;
        let [xs, ys, zs] = ranges;
        for z in zs {
            for y in ys.clone() {
                for x in xs.clone() {
                    let brick = [x, y, z];
                    let (extent, planes, len) = self.read_brick(brick, &mut buffers)?;
                    visit(&self.header, brick.map(|b| b * EDGE), extent, planes);
                    bricks_read += 1;
                    bytes_read += len;
                }
            }
        }
        Ok((bricks_read, bytes_read))
    }

    /// R across, A down, index toward S.
    pub fn slice_axial(&self, z: usize) -> Result<Slice> {
        self.slice([0, 1, 2], z)
    }
    /// R across, S down, index toward A.
    pub fn slice_coronal(&self, y: usize) -> Result<Slice> {
        self.slice([0, 2, 1], y)
    }
    /// A across, S down, index toward R.
    pub fn slice_sagittal(&self, x: usize) -> Result<Slice> {
        self.slice([1, 2, 0], x)
    }

    fn slice(&self, axes: [usize; 3], index: usize) -> Result<Slice> {
        let h = &self.header;
        let [u, v, fixed] = h.storage_axes(axes);
        if index >= h.dims[fixed] {
            return Err(invalid("Slice index out of bounds."));
        }
        let fixed_index = h.display_index(fixed, index);
        let (width, height) = (h.dims[u], h.dims[v]);
        let mut pixels = vec![0.; width * height];
        let mut ranges = self.layout.grid.map(|n| 0..n);
        ranges[fixed] = fixed_index / EDGE..fixed_index / EDGE + 1;
        let (bricks_read, bytes_read) =
            self.visit_bricks(ranges, |h, origin, extent, planes| {
                let stride = [1, extent[0], extent[0] * extent[1]];
                for j in 0..extent[v] {
                    let base = (fixed_index % EDGE) * stride[fixed] + j * stride[v];
                    let row = h.display_index(v, origin[v] + j) * width;
                    for i in 0..extent[u] {
                        pixels[row + h.display_index(u, origin[u] + i)] =
                            h.calibrate(planes.sample(base + i * stride[u]));
                    }
                }
            })?;
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for &p in &pixels {
            if p.is_finite() {
                min = min.min(p);
                max = max.max(p);
            }
        }
        Ok(Slice {
            width,
            height,
            pixels,
            range: (min <= max).then_some([min, max]),
            bricks_read,
            bytes_read,
        })
    }
}
