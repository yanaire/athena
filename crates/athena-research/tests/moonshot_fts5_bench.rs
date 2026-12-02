#![forbid(unsafe_code)]
use athena_research::fts_index::{EvidenceClaim, EvidenceIndex, EvidencePaper};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const SUBJECTS: [&str; 8] = [
    "terrain", "forest", "river", "coast", "glacier", "prairie", "delta", "lake",
];
const METHODS: [&str; 5] = ["radar", "survey", "spectral", "optical", "acoustic"];
const N: usize = 10_000;

fn paper(i: usize) -> EvidencePaper {
    let subject = SUBJECTS[i % SUBJECTS.len()];
    let method = METHODS[i / SUBJECTS.len() % METHODS.len()];
    let citation = format!("10.1234/atlas.{i}");
    let claims = ["baseline", "followup"].map(|key| {
        let text = format!("{method} measurements establish the {key} estimate for site {i}.");
        let locator = format!("table {i}, row {key}");
        let source_sha256 = Sha256::digest(format!("{citation}\n{locator}\n{text}")).into();
        EvidenceClaim {
            key: key.into(),
            text,
            locator,
            source_sha256,
        }
    });
    EvidencePaper {
        citation,
        title: format!("{subject} mapping in transect {i}"),
        abstract_text: format!(
            "Regional observations from cohort{} using calibrated instruments.",
            i % 100
        ),
        claims: claims.into(),
    }
}

#[test]
fn ranked_search_and_incremental_provenance() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    let mut index = EvidenceIndex::open(&root, "atlas").unwrap();
    let papers: Vec<_> = (0..N).map(paper).collect();
    let start = Instant::now();
    index.upsert(&papers).unwrap();
    let build = start.elapsed();
    drop(index);
    let mut index = EvidenceIndex::open(&root, "atlas").unwrap();
    let mut other = EvidenceIndex::open(&root, "Atlas").unwrap();
    let mut foreign = paper(0);
    foreign.claims[0].text = "foreignonly optical evidence".into();
    foreign.claims.truncate(1);
    other.upsert(&[foreign]).unwrap();
    assert!(index.search("foreignonly optical", 10).unwrap().is_empty());
    assert!(other.search("baseline radar", 10).unwrap().is_empty());

    // Read every joined posting through public search, without a unique-ID lookup.
    let mut checked = 0;
    let mut seen = vec![[false; 2]; N];
    for cohort in 0..100 {
        let hits = index
            .search(&format!("regional cohort{cohort}"), 250)
            .unwrap();
        assert_eq!(hits.len(), 200);
        for hit in hits {
            let i: usize = hit
                .citation
                .strip_prefix("10.1234/atlas.")
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(i % 100, cohort);
            let which = match hit.claim.key.as_str() {
                "baseline" => 0,
                "followup" => 1,
                other => panic!("{other}"),
            };
            assert!(!std::mem::replace(&mut seen[i][which], true));
            let expected = &papers[i].claims[which];
            assert_eq!(hit.title, papers[i].title);
            assert_eq!(hit.claim.text, expected.text);
            assert_eq!(hit.claim.locator, expected.locator);
            assert_eq!(hit.claim.source_sha256, expected.source_sha256);
            checked += 1;
        }
    }
    assert_eq!(checked, 2 * N);

    // Interleave queries matching 250, 500 and 2,000..2,500 claim rows.
    // Include SQL ranking, provenance join, and owned result materialization.
    let mut samples = Vec::new();
    for i in 0..240 {
        let subject = SUBJECTS[i % SUBJECTS.len()];
        let method = METHODS[i / SUBJECTS.len() % METHODS.len()];
        let query = match i % 4 {
            0 => format!("{subject} {method} baseline"),
            1 => format!("{subject} {method}"),
            2 => format!("{method} followup"),
            _ => format!("{subject} mapping"),
        };
        let start = Instant::now();
        let hits = index.search(&query, 20).unwrap();
        samples.push(start.elapsed());
        assert_eq!(hits.len(), 20);
        assert!(hits.windows(2).all(|pair| pair[0].rank <= pair[1].rank));
    }
    samples.sort_unstable();
    let percentile = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
    let (p50, p95) = (percentile(50), percentile(95));

    let mut added = paper(N);
    added.claims[0].text = "newtoken differential mapping".into();
    let mut updated = paper(0);
    updated.claims.truncate(1);
    updated.claims[0].text = "revised differential mapping revised".into();
    updated.claims[0].source_sha256 = Sha256::digest(b"replacement evidence").into();
    let batch = [updated.clone(), added];
    let start = Instant::now();
    index.upsert(&batch).unwrap();
    let incremental = start.elapsed();
    // Replay and reopen. Neither creates a duplicate or resurrects old postings.
    index.upsert(&batch).unwrap();
    drop(index);
    let mut index = EvidenceIndex::open(&root, "atlas").unwrap();
    let hits = index.search("revised differential", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].claim.source_sha256, updated.claims[0].source_sha256);
    assert_eq!(index.search("newtoken differential", 10).unwrap().len(), 1);
    assert_eq!(index.search("cohort0 followup", 250).unwrap().len(), 100);
    assert!(index
        .search("cohort0 followup", 250)
        .unwrap()
        .iter()
        .all(|h| h.citation != updated.citation));
    assert_eq!(other.search("foreignonly optical", 10).unwrap().len(), 1);

    // A duplicate claim key fails after writes have started. Both tables roll back.
    updated.claims.push(updated.claims[0].clone());
    assert!(index.upsert(&[updated]).is_err());
    assert_eq!(index.search("revised differential", 10).unwrap().len(), 1);

    println!("FTS5: {N} papers, {checked} verified claim digests, 0 foreign hits; build {build:?}; 240 warm top-20 queries p50 {p50:?}, p95 {p95:?}; one insert + one replacement {incremental:?}");
    if !cfg!(debug_assertions) {
        assert!(p95 < Duration::from_millis(10), "p95 {p95:?}");
    }
}

#[test]
fn bm25_prefers_repeated_terms_and_matches_across_fields() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = EvidenceIndex::open(&dir.path().join("private"), "atlas").unwrap();
    let mut docs = [paper(0), paper(1), paper(2), paper(3), paper(4)];
    for p in &mut docs {
        p.claims.truncate(1);
    }
    docs[0].title = "test paper".into();
    docs[1].title = docs[0].title.clone();
    docs[0].claims[0].text = "granite granite granite".into();
    docs[1].claims[0].text = "granite copper marble".into();
    index.upsert(&docs).unwrap();
    let hits = index.search("test granite", 2).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].citation, docs[0].citation);
    assert!(hits[0].rank < hits[1].rank);
}
