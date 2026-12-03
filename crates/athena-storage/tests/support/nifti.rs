use athena_storage::{
    nifti_brick::{build, BrickRef, BrickVolume, Datatype},
    BlobRef, ScientificBlobStore, StoreQuota,
};
use std::{
    io::{BufWriter, Seek, Write},
    path::PathBuf,
    sync::atomic::AtomicBool,
};

pub const PROJECT: &str = "atlas";
pub const N: usize = 256;
static RUN: AtomicBool = AtomicBool::new(false);

pub fn short(h: &mut [u8], at: usize, value: i16, le: bool) {
    h[at..at + 2].copy_from_slice(&if le {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    });
}
pub fn float(h: &mut [u8], at: usize, value: f32, le: bool) {
    h[at..at + 4].copy_from_slice(&if le {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    });
}
pub fn header(dims: [usize; 3], dtype: Datatype, le: bool) -> [u8; 352] {
    let mut h = [0; 352];
    h[..4].copy_from_slice(&if le {
        348i32.to_le_bytes()
    } else {
        348i32.to_be_bytes()
    });
    for (i, d) in [3, dims[0], dims[1], dims[2], 1, 1, 1, 1]
        .into_iter()
        .enumerate()
    {
        short(&mut h, 40 + 2 * i, d as i16, le);
    }
    let (datatype, bitpix) = match dtype {
        Datatype::F32 => (16, 32),
        Datatype::I16 => (4, 16),
    };
    short(&mut h, 70, datatype, le);
    short(&mut h, 72, bitpix, le);
    for (i, v) in [1., 1.25, 2.5, 4.].into_iter().enumerate() {
        float(&mut h, 76 + 4 * i, v, le);
    }
    float(&mut h, 108, 352., le);
    h[344..348].copy_from_slice(b"n+1\0");
    h
}

pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub store: ScientificBlobStore,
    pub dir: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store =
            ScientificBlobStore::open(&temp.path().join("source"), StoreQuota::default()).unwrap();
        let dir = temp.path().join("bricks");
        Self { temp, store, dir }
    }

    pub fn import(&self, project: &str, bytes: &[u8]) -> BlobRef {
        self.store
            .import(project, "application/x-nifti", bytes, &RUN)
            .unwrap()
    }

    pub fn build(&self, source: &BlobRef) -> BrickRef {
        build(&self.store, PROJECT, source, &self.dir).unwrap()
    }

    pub fn open(&self, source: &BlobRef, receipt: &BrickRef) -> BrickVolume {
        BrickVolume::open(&self.store, PROJECT, source, &self.dir, receipt).unwrap()
    }
}

pub fn storage_ramp([x, y, z]: [usize; 3]) -> f32 {
    ((z * N + y) * N + x) as f32 - 8_388_608.
}

// Same LPS sform as Moonshot 2. Generate one storage row at a time.
pub fn import_benchmark(
    store: &ScientificBlobStore,
    sample: impl Fn([usize; 3]) -> f32,
) -> BlobRef {
    let mut file = tempfile::tempfile().unwrap();
    let mut h = header([N; 3], Datatype::F32, true);
    short(&mut h, 252, 1, true);
    short(&mut h, 254, 4, true);
    for (i, value) in [-1.25, 0., 0., 15.5, 0., -2.5, 0., 23., 0., 0., 4., -16.]
        .into_iter()
        .enumerate()
    {
        float(&mut h, 280 + 4 * i, value, true);
    }
    {
        let mut writer = BufWriter::new(&mut file);
        writer.write_all(&h).unwrap();
        let mut row = [0; N * 4];
        for line in 0..N * N {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = sample([x, line % N, line / N]).to_le_bytes();
            }
            writer.write_all(&row).unwrap();
        }
        writer.flush().unwrap();
    }
    file.rewind().unwrap();
    let source = store
        .import(PROJECT, "application/x-nifti", file, &RUN)
        .unwrap();
    assert_eq!(source.size_bytes, (64 << 20) + 352);
    source
}

#[cfg(target_os = "linux")]
pub fn proc_kib(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}
