use super::*;
use athena_storage::research_bundle::preview_bundle;

const THREAD: &str = "solar-cell-study";

async fn call(dir: &Path, action: &str, input: Value) -> Value {
    handle(
        dir.into(),
        json!({"thread":THREAD, "action":action, "input":input}).to_string(),
        String::new(),
    )
    .await
}

// Run actual literature transport and parsing on loopback. Seed the same
// checkpoint the approved action creates, without redirecting the live client.
async fn seed(dir: &Path) -> (String, String, Receipt) {
    let store = open(&path(dir, THREAD)).unwrap();
    let (mut state, version) = Checkpoint::load(&store).unwrap();
    let pmc = json!({"resultList":{"result":[
        {"source":"MED","id":"1234567","doi":"10.5555/ABC","title":"Solar cells under heat","pubYear":"2025",
            "abstractText":"The authors tested solar cells under thermal cycles."},
        {"source":"MED","id":"1234568","title":"Solar cells and moisture"}
    ]}});
    let crossref = json!({"message":{"total-results":0,"items":[]}});
    let report = literature::fixture(
        &store,
        PROJECT,
        vec![
            ("/rest/search?", pmc.to_string()),
            ("/works?", crossref.to_string()),
        ],
    )
    .await;
    state.discovery = Some(
        publish(
            &store,
            "discovery.json",
            "application/json",
            &bytes(&report.discovery).unwrap(),
        )
        .unwrap(),
    );
    state.outputs.push(
        publish(
            &store,
            "literature.md",
            "text/markdown",
            report.markdown.as_bytes(),
        )
        .unwrap(),
    );
    state.steps.push("literature".to_owned());
    state.searches += 1;
    state.save(&store, version).unwrap();
    let records = &report.discovery.records;
    let paper = records.iter().find(|r| r.excerpt.is_some()).unwrap();
    let metadata = records.iter().find(|r| r.excerpt.is_none()).unwrap();
    (
        paper.id.clone(),
        metadata.id.clone(),
        paper.origins[0].edition.clone(),
    )
}

fn download(dir: &Path, receipt: &Receipt) -> Vec<u8> {
    let item = outputs(dir, THREAD, Some((&receipt.name, receipt.version))).unwrap();
    let bytes = STANDARD.decode(item["data"].as_str().unwrap()).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), receipt.sha256);
    bytes
}

#[tokio::test]
async fn review_and_report_ground_citations_in_the_same_thread_and_seal_public_artifacts() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let start = call(
        dir,
        "begin",
        json!({"goal":"Analyze evidence for solar cell degradation."}),
    )
    .await;
    assert_eq!(start["status"], "running", "{start}");
    // Check approval preview without dispatching the public search.
    let preview = call(
        dir,
        "literature",
        json!({"queries":["solar cell degradation"]}),
    )
    .await;
    assert!(preview["approval"]["message"]
        .as_str()
        .unwrap()
        .contains("solar cell degradation"));
    let (id, metadata, pin) = seed(dir).await;
    let status = call(dir, "status", json!({})).await;
    assert!(status["reviewInstructions"].as_str().unwrap().contains(&id));

    let mut review = json!({
        "candidates":[
            {"id":"heat","title":"Thermal cycles","question":"How does aging change after heating?",
                "gap":"A comparison by cycle count is missing.","feasibility":"Review available observations.", "evidence_ids":[id]},
            {"id":"humidity","title":"Moisture","question":"How does exposure change aging?",
                "gap":"No exposure data were retrieved.","feasibility":"Requires further measurements.", "evidence_ids":[metadata]}
        ],
        "selected":"heat",
        "claims":[{"statement":"The study used thermal cycles.","evidence_ids":[metadata],"limitation":"Only an abstract is available."}]
    });
    // A real record without a passage cannot substantiate a claim.
    let bad = call(dir, "review", review.clone()).await;
    assert_eq!(bad["code"], "invalid_study_literature", "{bad}");
    review["claims"][0]["evidence_ids"] = json!([id]);
    let accepted = call(dir, "review", review.clone()).await;
    assert_eq!(accepted["selected"]["id"], "heat", "{accepted}");

    let second = {
        let term = "photovoltaic temperature";
        let store = open(&path(dir, THREAD)).unwrap();
        let (mut state, version) = Checkpoint::load(&store).unwrap();
        let article = json!({"resultList":{"result":[{"source":"MED","id":"2234567","doi":"10.5555/XYZ","title":"Photovoltaic temperature response","pubYear":"2024","abstractText":"The investigators evaluated module performance under heat."}]}});
        let report = literature::fixture_query(
            &store,
            PROJECT,
            term,
            vec![
                ("/rest/search?", article.to_string()),
                (
                    "/works?",
                    json!({"message":{"total-results":0,"items":[]}}).to_string(),
                ),
            ],
        )
        .await;
        let next = report.discovery.records[0].id.clone();
        state.searches += 1;
        let data = admit_search(
            &store,
            &mut state,
            report,
            &[term.into()],
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(data["previousReview"]["selected"], "heat");
        assert!(data["reviewInstructions"]
            .as_str()
            .is_some_and(|s| s.contains(&id) && s.contains(&next)));
        state.steps.push("literature".into());
        state.save(&store, version).unwrap();
        next
    };
    review["claims"][0]["evidence_ids"] = json!([id, second]);
    review["candidates"][0]["evidence_ids"] = json!([id, second]);
    let reviewed = call(dir, "review", review).await;
    assert_eq!(reviewed["status"], "running", "{reviewed}");

    let mut draft = json!({
        "title":"Evidence for thermal cycling of solar cells",
        "abstract":"The retrieved material describes how researchers tested solar cells.",
        "introduction":"Thermal cycling may be useful in understanding degradation.",
        "related_work":"The abstract describes an experiment involving thermal cycling [e-invented].",
        "methods":"We reviewed the indexed metadata and a retrieved abstract.",
        "results_analysis":"The available material does not quantify the observed effect.",
        "discussion":"A direct test of exposure levels requires additional measurements.",
        "limitations":"The complete paper and raw experimental data were unavailable.",
        "conclusion":"Future studies should record outcomes by cycle count."
    });
    let rejected = call(dir, "report", draft.clone()).await;
    assert_eq!(rejected["code"], "invalid_manuscript", "{rejected}");
    draft["related_work"] = json!(format!(
        "The abstract describes an experiment involving thermal cycling [{id}] and another reports module testing [{second}]."
    ));
    let result = call(dir, "report", draft).await;
    assert_eq!(result["status"], "completed", "{result}");
    let saved: Vec<Receipt> = read(&result["saved"]).unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].name, "manuscript.md");
    assert_eq!(saved[1].name, "project.athena");
    let md = String::from_utf8(download(dir, &saved[0])).unwrap();
    assert!(md.contains(&format!("[{id}] Solar cells under heat")));
    assert!(md.contains("<https://doi.org/10.5555/abc>"));
    assert!(!md.contains(&metadata));
    assert!(md.contains(&format!("[{second}] Photovoltaic temperature response")));
    assert!(md.contains("<https://doi.org/10.5555/xyz>"));
    let archive = dir.canonicalize().unwrap().join("project.athena");
    std::fs::write(&archive, download(dir, &saved[1])).unwrap();
    let bundle = preview_bundle(&archive).unwrap();
    let manifest = &bundle.manifest;
    assert_eq!(bundle.bundle_sha256, saved[1].sha256);
    for name in [
        "literature.md",
        "literature_review.md",
        "research_gap.md",
        "references.bib",
        "manuscript.md",
    ] {
        assert!(manifest.entries.contains_key(name), "{name}");
    }
    assert_eq!(manifest.parameters[&id]["doi"], "10.5555/abc");
    assert_eq!(manifest.parameters[&second]["doi"], "10.5555/xyz");
    assert!(manifest
        .provenance
        .iter()
        .any(|edge| edge.from.digest.as_ref() == Some(&pin.sha256)
            && edge.to.digest.as_ref() == Some(&saved[0].sha256)));
    assert!(!manifest.entries.contains_key("discovery.json"));
    assert!(outputs(dir, THREAD, Some(("discovery.json", 1))).is_err());
    assert!(outputs(dir, THREAD, Some((&pin.name, pin.version))).is_err());
}
