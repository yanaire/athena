//! Version 1 envelope tiles for little-endian, frame-interleaved signals.
//! A header (magic, ASCII source SHA-256, format, channel count, LE u64 frame
//! count) precedes fixed records of (LE f32 min, LE f32 max) for every channel.
//! Level zero covers 256 frames. Each higher level merges adjacent pairs.
//! Pages of 128 consecutive records are written as soon as they fill, with
//! ties in increasing level order. EOF closes partial bins and pages likewise.
//! This layout permits single-pass ingestion directly into one quota-managed
//! companion and computes range offsets without loading a directory into RAM.
//! Positioned (v2) records additionally store each extremum's first absolute
//! frame as a little-endian u64. The v1 build and viewport APIs retain their layout.
use crate::blob_store::{blob_metadata, CHUNK_BYTES};
use crate::{BlobRef, Result, ScientificBlobStore};
use athena_core::EngineError;
use sha2::{Digest, Sha256};
use std::io::{self, Cursor, Read};
use std::ops::Range;
use std::sync::atomic::AtomicBool;

const MAGIC: &[u8; 8] = b"ATHENV01";
const POSITIONED_MAGIC: &[u8; 8] = b"ATHENV02";
const HEADER: usize = 82;
const LEAF: u64 = 256;
const PAGE: u64 = 128;
const MEDIA: &str = "application/vnd.athena.signal-envelope";

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_signal_tile",
        "Invalid signal shape, envelope header or viewport.",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleFormat {
    I16 = 1,
    F32 = 2,
}

impl SampleFormat {
    fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::F32 => 4,
        }
    }
}

#[derive(Clone, Copy)]
struct Layout {
    format: SampleFormat,
    channels: usize,
    frames: u64,
    positioned: bool,
}

impl Layout {
    fn from_source(
        size: u64,
        format: SampleFormat,
        channels: u8,
        positioned: bool,
    ) -> Result<Self> {
        if !(1..=64).contains(&channels) {
            return Err(invalid());
        }
        let stride = u64::from(channels) * format.bytes() as u64;
        if size == 0 || size > i64::MAX as u64 || !size.is_multiple_of(stride) {
            return Err(invalid());
        }
        Ok(Self {
            format,
            channels: channels.into(),
            frames: size / stride,
            positioned,
        })
    }
    fn leaves(self) -> u64 {
        self.frames.div_ceil(LEAF)
    }
    fn levels(self) -> u32 {
        self.leaves().next_power_of_two().ilog2() + 1
    }
    fn records(self, level: u32) -> u64 {
        self.leaves().div_ceil(1 << level)
    }
    fn width(self) -> u64 {
        self.channels as u64 * if self.positioned { 24 } else { 8 }
    }
    fn size(self) -> u64 {
        HEADER as u64 + (0..self.levels()).map(|k| self.records(k)).sum::<u64>() * self.width()
    }
    fn header(self, sha: &str) -> Vec<u8> {
        let mut out = (if self.positioned {
            POSITIONED_MAGIC
        } else {
            MAGIC
        })
        .to_vec();
        out.extend_from_slice(sha.as_bytes());
        out.extend([self.format as u8, self.channels as u8]);
        out.extend(self.frames.to_le_bytes());
        out
    }
    // Count records emitted by a level before (or at) this page's emission
    // event. The final event includes all partial pages.
    fn page_offset(self, level: u32, page: u64) -> u64 {
        let leaves = self.leaves();
        let event = ((page + 1) * (PAGE << level)).min(leaves);
        let before: u64 = (0..self.levels())
            .map(|k| {
                let t = if k < level { event } else { event - 1 };
                if t == leaves {
                    self.records(k)
                } else {
                    t / (PAGE << k) * PAGE
                }
            })
            .sum();
        HEADER as u64 + before * self.width()
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Bucket {
    pub min: f32,
    pub max: f32,
    pub min_at: u64,
    pub max_at: u64,
}
impl Bucket {
    const EMPTY: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
        min_at: 0,
        max_at: 0,
    };
    fn merge(&mut self, other: Self) {
        if other.min < self.min {
            self.min = other.min;
            self.min_at = other.min_at;
        }
        if other.max > self.max {
            self.max = other.max;
            self.max_at = other.max_at;
        }
    }
    fn encode(self, bytes: &mut Vec<u8>, positioned: bool) {
        bytes.extend(self.min.to_le_bytes());
        bytes.extend(self.max.to_le_bytes());
        if positioned {
            bytes.extend(self.min_at.to_le_bytes());
            bytes.extend(self.max_at.to_le_bytes());
        }
    }
    fn decode(bytes: &[u8]) -> Self {
        let mut bin = Self {
            min: f32::from_le_bytes(bytes[..4].try_into().unwrap()),
            max: f32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            ..Self::EMPTY
        };
        if bytes.len() == 24 {
            bin.min_at = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
            bin.max_at = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
        }
        bin
    }
}

fn fold<const N: usize>(
    data: &[u8],
    bins: &mut [Bucket],
    start: u64,
    decode: impl Fn([u8; N]) -> f32,
) -> Result<()> {
    for (i, frame) in data.chunks_exact(bins.len() * N).enumerate() {
        let at = start + i as u64;
        let (samples, _) = frame.as_chunks::<N>();
        for (&sample, bin) in samples.iter().zip(&mut *bins) {
            let v = decode(sample);
            if !v.is_finite() {
                return Err(invalid());
            }
            bin.merge(Bucket {
                min: v,
                max: v,
                min_at: at,
                max_at: at,
            });
        }
    }
    Ok(())
}
fn fold_samples(data: &[u8], bins: &mut [Bucket], format: SampleFormat, start: u64) -> Result<()> {
    match format {
        SampleFormat::I16 => fold(data, bins, start, |b| i16::from_le_bytes(b) as f32),
        SampleFormat::F32 => fold(data, bins, start, f32::from_le_bytes),
    }
}

struct Level {
    bins: Vec<Bucket>,
    page: Vec<u8>,
    records: u64,
}

// The importer pulls this reader under its normal reservation and applies its
// staging quota. Access to every source window is re-authorized by the store.
struct Builder<'a> {
    store: &'a ScientificBlobStore,
    project: &'a str,
    source: &'a str,
    cancel: &'a AtomicBool,
    layout: Layout,
    frame: u64,
    levels: Vec<Level>,
    output: Cursor<Vec<u8>>,
    hash: Sha256,
    error: Option<EngineError>,
}

impl Builder<'_> {
    fn finish_leaf(&mut self) {
        let last = self.frame == self.layout.frames;
        for k in 0..self.levels.len() {
            let (current, parents) = self.levels[k..].split_first_mut().unwrap();
            for (ch, bin) in current.bins.iter_mut().enumerate() {
                if let Some(parent) = parents.first_mut() {
                    parent.bins[ch].merge(*bin);
                }
                bin.encode(&mut current.page, self.layout.positioned);
                *bin = Bucket::EMPTY;
            }
            current.records += 1;
            if current.records.is_multiple_of(PAGE) || last {
                self.output.get_mut().append(&mut current.page);
            }
            if !last && !current.records.is_multiple_of(2) {
                break;
            }
        }
    }

    fn consume(&mut self) -> Result<()> {
        let stride = self.layout.channels * self.layout.format.bytes();
        let n = (self.layout.frames - self.frame).min((CHUNK_BYTES / stride) as u64);
        let raw = self.store.read_range_cancellable(
            self.project,
            self.source,
            self.frame * stride as u64,
            n as usize * stride,
            self.cancel,
        )?;
        self.hash.update(&raw);
        let mut data = raw.as_slice();
        while !data.is_empty() {
            let take = data.len().min((LEAF - self.frame % LEAF) as usize * stride);
            let (part, tail) = data.split_at(take);
            fold_samples(
                part,
                &mut self.levels[0].bins,
                self.layout.format,
                self.frame,
            )?;
            data = tail;
            self.frame += (take / stride) as u64;
            if self.frame.is_multiple_of(LEAF) || self.frame == self.layout.frames {
                self.finish_leaf();
            }
        }
        if self.frame == self.layout.frames
            && format!("{:x}", std::mem::take(&mut self.hash).finalize()) != self.source
        {
            return Err(EngineError::new(
                "blob_integrity",
                "Signal source digest mismatch.",
            ));
        }
        Ok(())
    }
}

impl Read for Builder<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.output.read(buf)?;
            if n != 0 || self.frame == self.layout.frames {
                return Ok(n);
            }
            self.output.set_position(0);
            self.output.get_mut().clear();
            if let Err(e) = self.consume() {
                self.error = Some(e);
                return Err(io::Error::other("Cannot build signal envelope."));
            }
        }
    }
}

/// Index one immutable source. The returned companion can be pinned with the
/// ordinary dataset registry. Retain its trusted digest alongside the source.
pub fn build(
    store: &ScientificBlobStore,
    project: &str,
    source_sha: &str,
    format: SampleFormat,
    channels: u8,
    cancel: &AtomicBool,
) -> Result<BlobRef> {
    let source = blob_metadata(&store.connect()?, project, source_sha)?;
    let layout = Layout::from_source(source.size_bytes, format, channels, false)?;
    build_into(store, store, project, source_sha, layout, cancel)
}

fn build_into(
    store: &ScientificBlobStore,
    tiles: &ScientificBlobStore,
    project: &str,
    source_sha: &str,
    layout: Layout,
    cancel: &AtomicBool,
) -> Result<BlobRef> {
    let mut builder = Builder {
        store,
        project,
        source: source_sha,
        cancel,
        layout,
        frame: 0,
        levels: (0..layout.levels())
            .map(|_| Level {
                bins: vec![Bucket::EMPTY; layout.channels],
                page: Vec::new(),
                records: 0,
            })
            .collect(),
        output: Cursor::new(layout.header(source_sha)),
        hash: Sha256::new(),
        error: None,
    };
    let blob = tiles.import(project, MEDIA, &mut builder, cancel);
    match builder.error {
        Some(e) => Err(e),
        None => blob,
    }
}

/// Return the exact channel extrema of a borrowed on-wire record.
pub fn extrema(record: &[u8]) -> impl Iterator<Item = (f32, f32)> + '_ {
    let (values, _) = record.as_chunks::<4>();
    let (pairs, _) = values.as_chunks::<2>();
    pairs
        .iter()
        .map(|&[min, max]| (f32::from_le_bytes(min), f32::from_le_bytes(max)))
}

pub struct Viewport<'a> {
    pub source_sha: &'a str,
    /// Digest returned by the trusted builder for this source and layout.
    pub tile_sha: &'a str,
    pub frames: Range<u64>,
    pub pixels: u32,
}

#[derive(Debug, Default)]
pub struct Transfer {
    /// Bytes returned by scientific store range calls, including the header.
    pub payload_bytes: u64,
    /// Payload file bytes read for chunk authentication, counting repeated reads.
    pub authenticated_bytes: u64,
}

struct Reader<'a> {
    tiles: &'a ScientificBlobStore,
    store: &'a ScientificBlobStore,
    project: &'a str,
    cancel: &'a AtomicBool,
    transfer: Transfer,
}
impl Reader<'_> {
    fn read(
        &mut self,
        store: &ScientificBlobStore,
        blob: &BlobRef,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>> {
        let data =
            store.read_range_cancellable(self.project, &blob.sha256, offset, len, self.cancel)?;
        self.transfer.payload_bytes += data.len() as u64;
        let chunk = CHUNK_BYTES as u64;
        self.transfer.authenticated_bytes += ((offset + len as u64).div_ceil(chunk) * chunk)
            .min(blob.size_bytes)
            - offset / chunk * chunk;
        Ok(data)
    }
    fn records(
        &mut self,
        tile: &BlobRef,
        layout: Layout,
        level: u32,
        indices: Range<u64>,
        mut visit: impl FnMut(u64, &[u8]),
    ) -> Result<()> {
        let mut i = indices.start;
        while i < indices.end {
            let len = (PAGE - i % PAGE).min(indices.end - i);
            let offset = layout.page_offset(level, i / PAGE) + (i % PAGE) * layout.width();
            let bytes = self.read(self.tiles, tile, offset, (len * layout.width()) as usize)?;
            for record in bytes.chunks_exact(layout.width() as usize) {
                visit(i, record);
                i += 1;
            }
        }
        Ok(())
    }

    // Decompose a clipped edge into aligned dyadic tiles and at most two
    // sub-leaf raw windows. No out-of-viewport peak can leak into the result.
    fn edge(
        &mut self,
        source: &BlobRef,
        tile: &BlobRef,
        layout: Layout,
        frames: Range<u64>,
    ) -> Result<Vec<u8>> {
        let mut bins = vec![Bucket::EMPTY; layout.channels];
        let mut start = frames.start;
        while start < frames.end {
            let remaining = frames.end - start;
            if !start.is_multiple_of(LEAF) || remaining < LEAF {
                let n = remaining.min(LEAF - start % LEAF);
                let stride = layout.channels * layout.format.bytes();
                let bytes = self.read(
                    self.store,
                    source,
                    start * stride as u64,
                    n as usize * stride,
                )?;
                fold_samples(&bytes, &mut bins, layout.format, start)?;
                start += n;
            } else {
                let leaf = start / LEAF;
                let k = (remaining / LEAF).ilog2().min(leaf.trailing_zeros());
                let i = leaf >> k;
                self.records(tile, layout, k, i..i + 1, |_, record| {
                    let width = if layout.positioned { 24 } else { 8 };
                    for (b, sample) in bins.iter_mut().zip(record.chunks_exact(width)) {
                        b.merge(Bucket::decode(sample));
                    }
                })?;
                start += LEAF << k;
            }
        }
        let mut record = Vec::with_capacity(layout.width() as usize);
        for b in bins {
            b.encode(&mut record, layout.positioned);
        }
        Ok(record)
    }
}

/// Visit at most `pixels` dyadic bins, clipped exactly to the requested frame
/// interval. The callback borrows little-endian records directly from verified
/// range buffers for full bins. Discard partial output if a later read fails.
pub fn viewport(
    store: &ScientificBlobStore,
    project: &str,
    view: Viewport<'_>,
    cancel: &AtomicBool,
    visit: impl FnMut(Range<u64>, &[u8]),
) -> Result<Transfer> {
    read_viewport(store, store, project, view, false, cancel, visit)
}

pub struct PositionedViewport<'a> {
    pub source_sha: &'a str,
    pub format: SampleFormat,
    pub channels: u8,
    pub frames: Range<u64>,
    pub pixels: u32,
}

/// Query the app's dedicated tile store, building this source/layout on first use.
pub fn positioned_viewport(
    store: &ScientificBlobStore,
    tiles: &ScientificBlobStore,
    project: &str,
    view: PositionedViewport<'_>,
    cancel: &AtomicBool,
    mut visit: impl FnMut(usize, Bucket),
) -> Result<Transfer> {
    let source = store.metadata(project, view.source_sha)?;
    let layout = Layout::from_source(source.size_bytes, view.format, view.channels, true)?;
    if view.pixels == 0 || view.frames.is_empty() || view.frames.end > layout.frames {
        return Err(invalid());
    }
    let key = format!("signal-v2-{}-{}", view.format as u8, view.channels);
    let digest = store.companion_receipt(project, view.source_sha, &key, || {
        Ok(
            build_into(store, tiles, project, view.source_sha, layout, cancel)?
                .sha256
                .into_bytes(),
        )
    })?;
    let query = Viewport {
        source_sha: view.source_sha,
        tile_sha: std::str::from_utf8(&digest).map_err(|_| invalid())?,
        frames: view.frames,
        pixels: view.pixels,
    };
    read_viewport(store, tiles, project, query, true, cancel, |_, record| {
        for (channel, bytes) in record.as_chunks::<24>().0.iter().enumerate() {
            visit(channel, Bucket::decode(bytes));
        }
    })
}

fn read_viewport(
    store: &ScientificBlobStore,
    tiles: &ScientificBlobStore,
    project: &str,
    view: Viewport<'_>,
    positioned: bool,
    cancel: &AtomicBool,
    mut visit: impl FnMut(Range<u64>, &[u8]),
) -> Result<Transfer> {
    let db = store.connect()?;
    let source = blob_metadata(&db, project, view.source_sha)?;
    let tile = tiles.metadata(project, view.tile_sha)?;
    let mut reader = Reader {
        store,
        tiles,
        project,
        cancel,
        transfer: Transfer::default(),
    };
    let h = reader.read(tiles, &tile, 0, HEADER)?;
    let format = match h[72] {
        1 => SampleFormat::I16,
        2 => SampleFormat::F32,
        _ => return Err(invalid()),
    };
    let layout = Layout::from_source(source.size_bytes, format, h[73], positioned)?;
    if h != layout.header(view.source_sha)
        || tile.size_bytes != layout.size()
        || view.pixels == 0
        || view.frames.is_empty()
        || view.frames.end > layout.frames
    {
        return Err(invalid());
    }
    let range = view.frames;
    let mut level = 0;
    let mut span = LEAF;
    while (range.end - 1) / span - range.start / span >= u64::from(view.pixels) {
        level += 1;
        span *= 2;
    }
    let mut first = range.start / span;
    let end = range.end.div_ceil(span);
    if !range.start.is_multiple_of(span) {
        let part = range.start..range.end.min((first + 1) * span);
        let record = reader.edge(&source, &tile, layout, part.clone())?;
        visit(part, &record);
        first += 1;
    }
    let clipped_end = first < end && range.end < layout.frames && !range.end.is_multiple_of(span);
    reader.records(
        &tile,
        layout,
        level,
        first..end - u64::from(clipped_end),
        |i, record| {
            visit(i * span..((i + 1) * span).min(layout.frames), record);
        },
    )?;
    if clipped_end {
        let part = (end - 1) * span..range.end;
        let record = reader.edge(&source, &tile, layout, part.clone())?;
        visit(part, &record);
    }
    Ok(reader.transfer)
}
