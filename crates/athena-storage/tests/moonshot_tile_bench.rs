#![forbid(unsafe_code)]
use athena_storage::{
    signal_tile::{self, extrema, SampleFormat, Viewport},
    BlobRef, ScientificBlobStore, StoreQuota,
};
#[cfg(target_os = "linux")]
use std::fs;
use std::{
    io::{self, Read, Write},
    ops::Range,
    process::Command,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const CHANNELS: usize = 8;
const BYTES: u64 = 128 << 20;
const PIXELS: u32 = 2048;
static RUN: AtomicBool = AtomicBool::new(false);
type Envelope = [(f32, f32); CHANNELS];
type Plot = Vec<(Range<u64>, Envelope)>;

fn fresh(quota: StoreQuota) -> (tempfile::TempDir, ScientificBlobStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ScientificBlobStore::open(&dir.path().join("private"), quota).unwrap();
    (dir, store)
}

struct Signal {
    format: SampleFormat,
    sample: u64,
}
impl Read for Signal {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = match self.format {
            SampleFormat::F32 => 4,
            SampleFormat::I16 => 2,
        };
        let bytes = (BYTES - self.sample * size as u64).min(buf.len() as u64) as usize;
        for b in buf[..bytes].chunks_exact_mut(size) {
            let ch = (self.sample % CHANNELS as u64) as i32;
            let t = (self.sample / CHANNELS as u64) as i32;
            // Channel-specific triangle carrier, deterministic noise and sparse
            // bipolar impulses, with amplitudes that vary across time and leads.
            let phase = (t * (ch + 1) + 31 * ch) % 997;
            let noise = ((self.sample.wrapping_mul(0x9e3779b97f4a7c15) >> 56) as i32) - 128;
            let mut v = (2 * phase - 997).abs() * 3 - 1495 + noise;
            let pulse = (t + 37 * ch) % 1597;
            if pulse == 0 {
                v += 18000 + t % 6000;
            } else if pulse == 1 {
                v -= 18000 + t % 6000;
            }
            match self.format {
                SampleFormat::I16 => b.copy_from_slice(&(v as i16).to_le_bytes()),
                SampleFormat::F32 => b.copy_from_slice(&(v as f32 / 1024.).to_le_bytes()),
            }
            self.sample += 1;
        }
        Ok(bytes)
    }
}

// The raw full-blob baseline uses the store's single-open streaming SHA-256
// path. Each input sample contributes directly to its ground-truth pixel.
struct RawScan {
    format: SampleFormat,
    bin_frames: u64,
    frame: u64,
    plot: Plot,
}
impl RawScan {
    fn scan<const N: usize>(&mut self, mut bytes: &[u8], decode: impl Fn([u8; N]) -> f32) {
        while !bytes.is_empty() {
            let within = self.frame % self.bin_frames;
            if within == 0 {
                self.plot.push((
                    self.frame..self.frame + self.bin_frames,
                    [(f32::INFINITY, f32::NEG_INFINITY); CHANNELS],
                ));
            }
            let n = (self.bin_frames - within).min((bytes.len() / (N * CHANNELS)) as u64);
            let (part, tail) = bytes.split_at(n as usize * N * CHANNELS);
            let bins = &mut self.plot.last_mut().unwrap().1;
            for frame in part.chunks_exact(N * CHANNELS) {
                let (samples, _) = frame.as_chunks::<N>();
                for ((lo, hi), &sample) in bins.iter_mut().zip(samples) {
                    let v = decode(sample);
                    *lo = lo.min(v);
                    *hi = hi.max(v);
                }
            }
            self.frame += n;
            bytes = tail;
        }
    }
}
impl Write for RawScan {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.format {
            SampleFormat::I16 => self.scan(buf, |b| i16::from_le_bytes(b) as f32),
            SampleFormat::F32 => self.scan(buf, f32::from_le_bytes),
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn resident(field: &str) -> u64 {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find(|l| l.starts_with(field))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

fn median(values: &mut [Duration]) -> Duration {
    values.sort_unstable();
    values[values.len() / 2]
}

fn measure(format: SampleFormat) {
    let (_dir, store) = fresh(StoreQuota::default());
    let source = store
        .import(
            "lab",
            "application/octet-stream",
            Signal { format, sample: 0 },
            &RUN,
        )
        .unwrap();
    assert_eq!(source.size_bytes, BYTES);
    let frames = BYTES
        / (CHANNELS as u64
            * match format {
                SampleFormat::I16 => 2,
                SampleFormat::F32 => 4,
            });
    #[cfg(target_os = "linux")]
    let initial = resident("VmRSS:");
    let tile =
        signal_tile::build(&store, "lab", &source.sha256, format, CHANNELS as u8, &RUN).unwrap();
    #[cfg(target_os = "linux")]
    {
        let peak = resident("VmHWM:");
        let growth = peak.saturating_sub(initial);
        println!("{format:?} build RSS initial {initial} KiB, process peak {peak} KiB, growth <= {growth} KiB");
        assert!(growth < 32 * 1024);
    }
    store.verify("lab", &tile.sha256, &RUN).unwrap();
    let raw = || {
        let mut scan = RawScan {
            format,
            frame: 0,
            bin_frames: frames / u64::from(PIXELS),
            plot: Vec::with_capacity(PIXELS as usize),
        };
        let now = Instant::now();
        store
            .backup("lab", &source.sha256, &mut scan, &RUN)
            .unwrap();
        let elapsed = now.elapsed();
        assert_eq!(scan.frame, frames);
        (scan.plot, elapsed)
    };
    let tiled = || {
        let mut plot = Plot::with_capacity(PIXELS as usize);
        let now = Instant::now();
        let traffic = signal_tile::viewport(
            &store,
            "lab",
            Viewport {
                source_sha: &source.sha256,
                tile_sha: &tile.sha256,
                frames: 0..frames,
                pixels: PIXELS,
            },
            &RUN,
            |range, bytes| {
                let mut record = [(0., 0.); CHANNELS];
                for (bin, pair) in record.iter_mut().zip(extrema(bytes)) {
                    *bin = pair;
                }
                plot.push((range, record));
            },
        )
        .unwrap();
        (plot, now.elapsed(), traffic)
    };
    let truth = raw().0;
    let (warm, _, traffic) = tiled();
    assert_eq!(warm, truth);
    assert_eq!(warm.len(), PIXELS as usize);
    let mut raw_times = Vec::new();
    let mut tile_times = Vec::new();
    for rep in 0..7 {
        let (a, b) = if rep % 2 == 0 {
            (raw(), tiled())
        } else {
            let b = tiled();
            (raw(), b)
        };
        assert_eq!(a.0, b.0);
        raw_times.push(a.1);
        tile_times.push(b.1);
    }
    let raw = median(&mut raw_times);
    let fast = median(&mut tile_times);
    println!("{format:?}, {frames} frames x 8, {PIXELS} bins: median of 7 raw {raw:?}, tiles {fast:?}, {:.2}x; bytes {BYTES} -> {} ({:.2}x); authenticated {} ({:.2}x); {} extrema matched; companion {} bytes",
        raw.as_secs_f64()/fast.as_secs_f64(),traffic.payload_bytes,BYTES as f64/traffic.payload_bytes as f64,traffic.authenticated_bytes,BYTES as f64/traffic.authenticated_bytes as f64,2*CHANNELS*PIXELS as usize,tile.size_bytes);
    assert!(
        raw >= fast * 3
            && BYTES >= traffic.payload_bytes * 10
            && BYTES >= traffic.authenticated_bytes * 10
    );
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "run in --release for full 128 MiB / 1 GiB benchmark"
)]
fn full_recording() {
    // Separate fresh processes isolate each RSS high-water measurement from
    // the test harness's other fixtures and from the previous format.
    const MODE: &str = "ATHENA_MSHOT_TILE_CHILD";
    match std::env::var(MODE).as_deref() {
        Ok("i16") => measure(SampleFormat::I16),
        Ok("f32") => measure(SampleFormat::F32),
        _ => {
            for name in ["i16", "f32"] {
                assert!(Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "full_recording",
                        "--include-ignored",
                        "--nocapture"
                    ])
                    .env(MODE, name)
                    .status()
                    .unwrap()
                    .success());
            }
        }
    }
}

#[test]
fn clipped_partial_pages_and_project_isolation() {
    let (_dir, store) = fresh(StoreQuota::default());
    // Non-power-of-two leaf count, incomplete last page and a three-channel
    // stride that does not divide the store chunk size.
    let frames = 100_019_u64;
    let sample = |t: u64, ch: u64| (((t + ch * 173) * 7919 % 65521) as i32 - 32760) as i16;
    let data: Vec<u8> = (0..frames)
        .flat_map(|t| (0..3).flat_map(move |ch| sample(t, ch).to_le_bytes()))
        .collect();
    let put = |project: &str, d: &[u8]| store.import(project, "raw", d, &RUN).unwrap();
    let source = put("a", &data);
    let tile = signal_tile::build(&store, "a", &source.sha256, SampleFormat::I16, 3, &RUN).unwrap();
    let query = |project: &str,
                 source: &BlobRef,
                 tile: &BlobRef,
                 range: Range<u64>,
                 pixels,
                 cancel: &AtomicBool| {
        let mut next = range.start;
        let mut bins = 0;
        let result = signal_tile::viewport(
            &store,
            project,
            Viewport {
                source_sha: &source.sha256,
                tile_sha: &tile.sha256,
                frames: range.clone(),
                pixels,
            },
            cancel,
            |r, bytes| {
                assert_eq!(next, r.start);
                next = r.end;
                bins += 1;
                for (ch, (lo, hi)) in extrema(bytes).enumerate() {
                    let expected = r
                        .clone()
                        .map(|t| sample(t, ch as u64))
                        .fold((i16::MAX, i16::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
                    assert_eq!((lo, hi), (expected.0 as f32, expected.1 as f32));
                }
            },
        );
        if result.is_ok() {
            assert_eq!(next, range.end);
            assert!(bins <= pixels);
        }
        result
    };
    for range in [
        0..frames,
        13..frames,
        1..99991,
        256..40000,
        411..412,
        256..511,
        32767..66049,
    ] {
        for pixels in [1, 3, 19, 8192] {
            query("a", &source, &tile, range.clone(), pixels, &RUN).unwrap();
        }
    }
    // Even an authorized copy of the raw signal confers no tile access.
    put("b", &data);
    assert_eq!(
        query("b", &source, &tile, 0..frames, 1, &RUN)
            .unwrap_err()
            .code,
        "blob_not_found"
    );
    let other = put("a", &vec![0; data.len()]);
    assert!(query("a", &other, &tile, 0..frames, 1, &RUN).is_err());
    assert!(query("a", &source, &tile, 0..frames, 0, &RUN).is_err());
    assert!(query("a", &source, &tile, 0..frames + 1, 1, &RUN).is_err());
    assert_eq!(
        query("a", &source, &tile, 0..frames, 1, &AtomicBool::new(true))
            .unwrap_err()
            .code,
        "blob_cancelled"
    );
}

#[test]
fn rejected_builds_do_not_publish_companions() {
    let (_dir, store) = fresh(StoreQuota {
        per_project_bytes: Some(32),
        store_bytes: None,
    });
    let source = store.import("a", "raw", &[0; 32][..], &RUN).unwrap();
    assert_eq!(
        signal_tile::build(&store, "a", &source.sha256, SampleFormat::I16, 1, &RUN)
            .unwrap_err()
            .code,
        "blob_quota"
    );
    assert!(signal_tile::build(&store, "a", &source.sha256, SampleFormat::I16, 3, &RUN).is_err());
    let bad = store
        .import("b", "raw", &f32::NAN.to_le_bytes()[..], &RUN)
        .unwrap();
    // A separate store with room to stage the header reaches sample validation.
    let (_dir, room) = fresh(StoreQuota::default());
    room.import("b", "raw", &f32::NAN.to_le_bytes()[..], &RUN)
        .unwrap();
    assert_eq!(
        signal_tile::build(&room, "b", &bad.sha256, SampleFormat::F32, 1, &RUN)
            .unwrap_err()
            .code,
        "invalid_signal_tile"
    );
    assert_eq!(room.collect_garbage("b").unwrap(), 1);
}
