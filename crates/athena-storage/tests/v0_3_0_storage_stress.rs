#![forbid(unsafe_code)]

use athena_storage::{
    blob_store::CHUNK_BYTES,
    fts_index::{EvidenceClaim, EvidenceIndex, EvidencePaper},
    nifti_brick::{BrickVolume, Datatype, Slice},
    nifti_mip::{overview_4x, slab_mip, Axis},
    publication::MAX_PUBLICATION_BYTES,
    signal_tile::{self, PositionedViewport, SampleFormat, Viewport},
    DesktopStore, ScientificBlobStore, StoreQuota,
};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{atomic::AtomicBool, Barrier},
    thread,
};

// The same header writer also supplies the larger benchmark fixtures.
#[allow(dead_code)]
#[path = "support/nifti.rs"]
mod nifti;

const PROJECTS: [&str; 2] = ["Atlas", "atlas"];
static RUN: AtomicBool = AtomicBool::new(false);

fn together<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let start = Barrier::new(count);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..count)
            .map(|i| {
                let (start, work) = (&start, &work);
                scope.spawn(move || {
                    start.wait();
                    work(i)
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    })
}

struct Fragments<'a> {
    remaining: &'a [u8],
    interrupt: bool,
}

impl Read for Fragments<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if std::mem::take(&mut self.interrupt) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let len = buf.len().min(4093);
        self.remaining.read(&mut buf[..len])
    }
}

#[test]
fn streaming_writers_append_distinct_project_local_dataset_versions() {
    let temp = tempfile::tempdir().unwrap();
    let store =
        ScientificBlobStore::open(&temp.path().join("blobs"), StoreQuota::default()).unwrap();
    let entries = together(4, |i| {
        let project = PROJECTS[i % 2];
        let bytes: Vec<_> = (0..CHUNK_BYTES + 53)
            .map(|p| (p % 251) as u8 + i as u8)
            .collect();
        let input = Fragments {
            remaining: &bytes,
            interrupt: true,
        };
        let blob = store
            .import(project, "application/octet-stream", input, &RUN)
            .unwrap();
        assert_eq!(blob.sha256, format!("{:x}", Sha256::digest(&bytes)));
        let offset = CHUNK_BYTES - 11;
        assert_eq!(
            store
                .read_range(project, &blob.sha256, offset as u64, 37)
                .unwrap(),
            bytes[offset..offset + 37]
        );
        let entry = store
            .registry()
            .register(project, "samples", &blob.sha256)
            .unwrap();
        assert_eq!(entry.blob, blob);
        entry
    });

    for (p, project) in PROJECTS.into_iter().enumerate() {
        let mut local: Vec<_> = entries.iter().skip(p).step_by(2).collect();
        local.sort_by_key(|entry| entry.version);
        for (version, entry) in (1..=2).zip(local) {
            assert_eq!(entry.version, version);
            assert_eq!(entry.blob.project_id, project);
            assert_eq!(
                store.registry().get(project, "samples", version).unwrap(),
                *entry
            );
            let foreign = PROJECTS[1 - p];
            assert_eq!(
                store
                    .read_range(foreign, &entry.blob.sha256, 0, 1)
                    .unwrap_err()
                    .code,
                "blob_not_found"
            );
            assert_eq!(
                store
                    .registry()
                    .register(foreign, "samples", &entry.blob.sha256)
                    .unwrap_err()
                    .code,
                "blob_not_found"
            );
        }
    }
}

#[test]
fn contending_imports_cannot_overbook_project_or_store_quota() {
    let temp = tempfile::tempdir().unwrap();
    const SIZE: usize = CHUNK_BYTES + 1;
    let store = ScientificBlobStore::open(
        &temp.path().join("blobs"),
        StoreQuota {
            per_project_bytes: Some(SIZE as u64),
            store_bytes: Some(2 * SIZE as u64),
        },
    )
    .unwrap();
    // The over-limit byte arrives after a full chunk has been staged.
    assert_eq!(
        store
            .import("a", "text/plain", &vec![0; SIZE + 1][..], &RUN)
            .unwrap_err()
            .code,
        "blob_quota"
    );
    for projects in [["a", "a"], ["b", "c"]] {
        let results = together(2, |i| {
            let bytes = vec![i as u8 + 1; SIZE];
            let sha = format!("{:x}", Sha256::digest(&bytes));
            let result = store.import(projects[i], "text/plain", bytes.as_slice(), &RUN);
            (sha, result)
        });
        let mut committed = 0;
        for (project, (sha, result)) in projects.into_iter().zip(results) {
            match result {
                Ok(blob) => {
                    assert_eq!(blob.sha256, sha);
                    assert_eq!(
                        store
                            .read_range(project, &sha, CHUNK_BYTES as u64, 1)
                            .unwrap()
                            .len(),
                        1
                    );
                    committed += 1;
                }
                Err(e) => {
                    assert_eq!(e.code, "blob_quota");
                    assert_eq!(
                        store.metadata(project, &sha).unwrap_err().code,
                        "blob_not_found"
                    );
                }
            }
        }
        assert_eq!(committed, 1);
    }
    assert_eq!(store.project_bytes("a").unwrap(), SIZE as u64);
    assert_eq!(
        store.project_bytes("b").unwrap() + store.project_bytes("c").unwrap(),
        SIZE as u64
    );
}

#[test]
fn signal_pyramids_require_both_the_source_and_the_tile_in_the_project() {
    let temp = tempfile::tempdir().unwrap();
    let store =
        ScientificBlobStore::open(&temp.path().join("signals"), StoreQuota::default()).unwrap();
    let [reader, owner] = PROJECTS;
    let samples: Vec<_> = (0i16..512).flat_map(i16::to_le_bytes).collect();
    let source = store
        .import(owner, "application/octet-stream", samples.as_slice(), &RUN)
        .unwrap();
    let tile =
        signal_tile::build(&store, owner, &source.sha256, SampleFormat::I16, 1, &RUN).unwrap();
    let view = || Viewport {
        source_sha: &source.sha256,
        tile_sha: &tile.sha256,
        frames: 0..512,
        pixels: 1,
    };
    let mut peaks = Vec::new();
    signal_tile::viewport(&store, owner, view(), &RUN, |_, bytes| {
        peaks.extend(signal_tile::extrema(bytes))
    })
    .unwrap();
    assert_eq!(peaks, [(0., 511.)]);

    let positioned = || PositionedViewport {
        source_sha: &source.sha256,
        format: SampleFormat::I16,
        channels: 1,
        frames: 0..512,
        pixels: 1,
    };
    let mut positions = Vec::new();
    signal_tile::positioned_viewport(&store, &store, owner, positioned(), &RUN, |ch, b| {
        positions.push((ch, b.min_at, b.max_at))
    })
    .unwrap();
    assert_eq!(positions, [(0, 0, 511)]);
    assert_eq!(
        signal_tile::positioned_viewport(
            &store,
            &store,
            reader,
            positioned(),
            &RUN,
            |_, _| panic!("foreign bucket")
        )
        .unwrap_err()
        .code,
        "blob_not_found"
    );

    // Even an authorized copy of identical source bytes does not grant the other project's tile.
    let copy = store
        .import(reader, "application/octet-stream", samples.as_slice(), &RUN)
        .unwrap();
    assert_eq!(copy.sha256, source.sha256);
    assert_eq!(
        signal_tile::viewport(&store, reader, view(), &RUN, |_, _| panic!(
            "foreign envelope"
        ))
        .unwrap_err()
        .code,
        "blob_not_found"
    );
}

const DIMS: [usize; 3] = [35, 34, 33];

fn voxel(x: usize, y: usize, z: usize) -> f32 {
    (x + DIMS[0] * (y + DIMS[1] * z)) as f32
}

fn check_pixels(pixels: &[f32], w: usize, h: usize, expected: impl Fn(usize, usize) -> f32) {
    assert_eq!(pixels.len(), w * h);
    for (i, &pixel) in pixels.iter().enumerate() {
        assert_eq!(
            pixel.to_bits(),
            expected(i % w, i / w).to_bits(),
            "pixel {i}"
        );
    }
}

fn check_slice(slice: Slice, w: usize, h: usize, expected: impl Fn(usize, usize) -> f32) {
    assert_eq!((slice.width, slice.height, slice.bricks_read), (w, h, 4));
    assert_eq!(slice.range, Some([expected(0, 0), expected(w - 1, h - 1)]));
    check_pixels(&slice.pixels, w, h, expected);
}

#[test]
fn shared_brick_reads_match_every_voxel_and_detect_one_changed_payload_byte() {
    let [reader, owner] = PROJECTS;
    let f = nifti::Fixture::new();
    let [nx, ny, nz] = DIMS;
    let mut bytes = nifti::header(DIMS, Datatype::F32, true).to_vec();
    for i in 0..nx * ny * nz {
        bytes.extend((i as f32).to_le_bytes());
    }
    let source = f.import(owner, &bytes);
    let (volume, receipt) =
        BrickVolume::open_or_build(&f.store, owner, &source, &f.dir, None).unwrap();
    let file = fs::read_dir(&f.dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        matches!(BrickVolume::open(&f.store, reader, &source, &f.dir, &receipt), Err(e) if e.code == "brick_integrity")
    );
    let own_source = f.import(reader, &bytes);
    let (own_volume, own_receipt) =
        BrickVolume::open_or_build(&f.store, reader, &own_source, &f.dir, None).unwrap();
    assert_ne!(own_receipt, receipt);
    assert!(
        matches!(BrickVolume::open(&f.store, reader, &own_source, &f.dir, &receipt), Err(e) if e.code == "brick_integrity")
    );

    together(4, |worker| {
        for round in 0..4 {
            let k = [0, 31, 32, 1][(worker + round) % 4];
            check_slice(volume.slice_axial(k).unwrap(), nx, ny, |x, y| {
                voxel(x, y, k)
            });
            check_slice(volume.slice_coronal(k).unwrap(), nx, nz, |x, z| {
                voxel(x, k, z)
            });
            check_slice(volume.slice_sagittal(k).unwrap(), ny, nz, |y, z| {
                voxel(k, y, z)
            });
            let mip = slab_mip(&volume, Axis::Axial, k.min(31), 2).unwrap();
            assert_eq!((mip.width, mip.height), (nx, ny));
            check_pixels(&mip.values, nx, ny, |x, y| voxel(x, y, k.min(31) + 1));
            let overview = overview_4x(&volume).unwrap();
            let [w, h, d] = DIMS.map(|n| n.div_ceil(4));
            assert_eq!(overview.dims, [w, h, d]);
            assert_eq!(overview.bricks_read, 8);
            check_pixels(&overview.values, w, h * d, |x, yz| {
                voxel(
                    (4 * x + 3).min(nx - 1),
                    (4 * (yz % h) + 3).min(ny - 1),
                    (4 * (yz / h) + 3).min(nz - 1),
                )
            });
        }
    });

    // The last byte belongs to the partial (+x,+y,+z) corner brick. Keep the manifest pinned.
    let mut payload = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(file)
        .unwrap();
    payload.seek(SeekFrom::End(-1)).unwrap();
    let mut byte = [0];
    payload.read_exact(&mut byte).unwrap();
    payload.seek(SeekFrom::End(-1)).unwrap();
    payload.write_all(&[byte[0] ^ 1]).unwrap();
    drop(payload);
    together(4, |_| {
        check_slice(volume.slice_axial(31).unwrap(), nx, ny, |x, y| {
            voxel(x, y, 31)
        });
        for error in [
            volume.slice_axial(32).unwrap_err(),
            volume.slice_coronal(32).unwrap_err(),
            volume.slice_sagittal(32).unwrap_err(),
            slab_mip(&volume, Axis::Axial, 31, 2).unwrap_err(),
            overview_4x(&volume).unwrap_err(),
        ] {
            assert_eq!(error.code, "brick_integrity");
        }
    });
    check_slice(own_volume.slice_axial(32).unwrap(), nx, ny, |x, y| {
        voxel(x, y, 32)
    });
}

fn paper(marker: &str, number: usize, revision: &str) -> EvidencePaper {
    let title = format!("{marker} paper{number} {revision}");
    let claim = |key: &str, body: &str| {
        let text = format!("{title} {body}");
        EvidenceClaim {
            key: key.into(),
            locator: format!("{marker}/{number}/{key}"),
            source_sha256: Sha256::digest(text.as_bytes()).into(),
            text,
        }
    };
    EvidencePaper {
        citation: format!("cite{number}"),
        claims: vec![
            claim("strong", "signal signal signal foo OR NEAR 0 bar"),
            claim("weak", "signal other words foo and far 1 bar"),
        ],
        title,
        abstract_text: String::new(),
    }
}

#[test]
fn concurrent_fts_replacements_rank_literal_queries_and_roll_back_the_entire_batch() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("evidence");
    let markers = ["quartz", "topaz"];
    // Establish both owners before multiple connections write the same corpus.
    for project in PROJECTS {
        EvidenceIndex::open(&dir, project).unwrap();
    }
    together(4, |worker| {
        let p = worker % 2;
        let number = worker / 2;
        let mut index = EvidenceIndex::open(&dir, PROJECTS[p]).unwrap();
        for revision in ["draft", "final"] {
            let paper = paper(markers[p], number, revision);
            index.upsert(std::slice::from_ref(&paper)).unwrap();
            let hits = index.search(&format!("paper{number} signal"), 10).unwrap();
            assert_eq!(hits.len(), 2);
            assert!(hits[0].rank.is_finite() && hits[0].rank < hits[1].rank);
            for (hit, claim) in hits.iter().zip(&paper.claims) {
                assert_eq!(hit.citation, paper.citation);
                assert_eq!(hit.title, paper.title);
                assert_eq!(hit.claim.key, claim.key);
                assert_eq!(hit.claim.text, claim.text);
                assert_eq!(hit.claim.locator, claim.locator);
                assert_eq!(hit.claim.source_sha256, claim.source_sha256);
            }
            assert!(index.search(markers[1 - p], 10).unwrap().is_empty());
        }
    });

    for (p, project) in PROJECTS.into_iter().enumerate() {
        let mut index = EvidenceIndex::open(&dir, project).unwrap();
        let ranked = |db: &EvidenceIndex| {
            db.search("signal", 10)
                .unwrap()
                .into_iter()
                .map(|h| {
                    (
                        h.citation,
                        h.title,
                        h.claim.key,
                        h.claim.locator,
                        h.claim.text,
                        h.claim.source_sha256,
                        h.rank.to_bits(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let before = ranked(&index);
        assert_eq!(before.len(), 4);
        let first = paper(markers[p], 0, "uncommitted");
        let mut bad = paper(markers[p], 1, "uncommitted");
        bad.claims.push(bad.claims[0].clone());
        assert_eq!(
            index.upsert(&[first, bad]).unwrap_err().code,
            "storage_error"
        );
        assert_eq!(ranked(&index), before);
        for q in ["draft", "uncommitted", markers[1 - p]] {
            assert!(index.search(q, 10).unwrap().is_empty(), "{q}");
        }
        for (q, expected) in [("foo OR * NEAR/0 (bar)", 2), ("\"foo\"\0(bar)!", 4)] {
            let hits = index.search(q, 10).unwrap();
            assert_eq!(hits.len(), expected, "{q:?}");
            assert!(hits.iter().all(|h| h.title.starts_with(markers[p])));
            if expected == 2 {
                assert!(hits.iter().all(|h| h.claim.key == "strong"));
            }
        }
        for q in ["\"\"", "\0 !*()"] {
            assert_eq!(
                index.search(q, 10).unwrap_err().code,
                "invalid_evidence_index"
            );
        }
    }

    // Substitute the other project's complete, valid SQLite file at the authorized path.
    let [a, b] =
        PROJECTS.map(|project| dir.join(format!("evidence-{:x}.sqlite", Sha256::digest(project))));
    fs::write(a, fs::read(b).unwrap()).unwrap();
    assert!(
        matches!(EvidenceIndex::open(&dir, PROJECTS[0]), Err(e) if e.code == "invalid_evidence_index")
    );
}

#[test]
fn companion_payloads_preserve_desktop_schema_one_and_the_eight_mib_boundary() {
    const LIMIT: usize = 8 * 1024 * 1024;
    assert_eq!(MAX_PUBLICATION_BYTES, LIMIT);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("desktop/native.db");
    let desktop = DesktopStore::open(&path, None).unwrap();
    desktop.create_project("lab", "Lab").unwrap();
    let blobs =
        ScientificBlobStore::open(&temp.path().join("blobs"), StoreQuota::default()).unwrap();
    let data = vec![42; LIMIT + 1];
    let big = blobs
        .import("lab", "text/plain", data.as_slice(), &RUN)
        .unwrap();
    assert_eq!(big.size_bytes, (LIMIT + 1) as u64);
    assert_eq!(
        blobs
            .read_range("lab", &big.sha256, LIMIT as u64, 1)
            .unwrap(),
        [42]
    );
    let receipt = desktop
        .publish("lab", "sample.txt", "text/plain", None, &data[..LIMIT])
        .unwrap();
    assert_eq!(
        desktop
            .publish("lab", "sample.txt", "text/plain", None, &data)
            .unwrap_err()
            .code,
        "invalid_publication"
    );
    assert_eq!(
        desktop.publications_page("lab", None).unwrap().editions,
        std::slice::from_ref(&receipt)
    );
    drop(desktop);
    let desktop = DesktopStore::open_existing(&path).unwrap();
    let (saved, bytes) = desktop.publication("lab", "sample.txt", 1).unwrap();
    assert_eq!(saved, receipt);
    assert_eq!(bytes, data[..LIMIT]);
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    // Even a row with a matching digest must respect the size limit when read.
    assert_eq!(
        db.execute(
            "UPDATE native_publications SET bytes=?1, digest=?2",
            rusqlite::params![data, big.sha256]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        desktop
            .publication("lab", "sample.txt", 1)
            .unwrap_err()
            .code,
        "integrity_error"
    );
}
