use super::*;
use crate::literature::{fixture, store};
use athena_storage::research_bundle::{preview_bundle, ImportPreview};
use std::fs;

const PROJECT: &str = "fixture";

fn draft() -> Value {
    json!({
        "title":"A comparison of measurements",
        "abstract":"This paper examines the limitations of the available data.",
        "introduction":"The study asks which conclusions can be drawn from the observed data.",
        "related_work":"The scope of this report is restricted to the evidence obtained in this project.",
        "methods":"The host stored individual editions of each record with its digest.",
        "results_analysis":"The observations describe only the specific inputs in this report.",
        "discussion":"Interpretations require further testing with independent data.",
        "limitations":"These observations cannot establish real world performance.",
        "conclusion":"The results motivate further tests within a broader population."
    })
}

fn save(store: &DesktopStore, name: &str, data: Value) -> Receipt {
    store
        .publish(
            PROJECT,
            name,
            "application/json",
            None,
            data.to_string().as_bytes(),
        )
        .unwrap()
}

fn preview(store: &DesktopStore, outputs: &[Receipt]) -> (String, ImportPreview) {
    assert_eq!(outputs.len(), 2);
    assert_eq!(outputs[0].name, REPORT);
    assert_eq!(outputs[1].name, ARCHIVE);
    let md = String::from_utf8(verified(store, PROJECT, &outputs[0]).unwrap()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join(ARCHIVE);
    fs::write(&path, verified(store, PROJECT, &outputs[1]).unwrap()).unwrap();
    let preview = preview_bundle(&path).unwrap();
    assert_eq!(preview.bundle_sha256, outputs[1].sha256);
    assert_eq!(preview.manuscript_versions, 1);
    assert_eq!(
        preview.manifest.entries[REPORT].artifact.sha256,
        outputs[0].sha256
    );
    (md, preview)
}

#[tokio::test]
async fn cites_only_retrieved_editions_and_exports_no_source_pages() {
    let (_dir, store) = store();
    let pmc = json!({"resultList":{"result":[
        {"source":"MED","id":"1234567","doi":"10.5555/ABC","title":"Test cell","pubYear":"2025","abstractText":"A short abstract."},
        {"source":"MED","id":"1234568","title":"Uncited record"}
    ]}});
    let crossref = json!({"message":{"total-results":0,"items":[]}});
    let mut search = fixture(
        &store,
        PROJECT,
        vec![
            ("/rest/search?", pmc.to_string()),
            ("/works?", crossref.to_string()),
        ],
    )
    .await;
    let id = search.evidence["records"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut input = draft();
    let cancel = CancellationToken::new();
    let write = |input: Value, discovery: &Discovery| {
        publish(
            &store,
            PROJECT,
            "Solar cells",
            input,
            Some(discovery),
            &[],
            &cancel,
        )
    };
    assert!(write(input.clone(), &search.discovery).is_err());
    input["introduction"] =
        json!("태양 전지의 성능 저하 원인을 조사하면서 자료의 한계를 함께 점검했습니다.");
    input["related_work"] = json!(format!(
        "검색한 문헌에는 태양 전지에 대한 초록만 제공되었습니다 [{id}]."
    ));
    let outputs = write(input.clone(), &search.discovery).unwrap();
    let (md, preview) = preview(&store, &outputs);
    assert!(md.contains("## 참고 문헌"));
    assert!(md.contains(&format!("[{id}] Test cell")));
    assert!(md.contains("<https://doi.org/10.5555/abc>"));
    assert!(!md.contains("Uncited record"));
    assert_eq!(preview.embedded_count, 1);
    assert_eq!(preview.manifest.parameters[&id]["coverage"], "abstract");
    assert!(preview
        .manifest
        .provenance
        .iter()
        .all(|edge| edge.from.source_kind == "literature"
            && edge.to.digest.as_ref() == Some(&outputs[0].sha256)));
    let edition = &mut search
        .discovery
        .records
        .iter_mut()
        .find(|r| r.id == id)
        .unwrap()
        .origins[0]
        .edition;
    assert!(preview
        .manifest
        .provenance
        .iter()
        .any(|edge| edge.from.digest.as_ref() == Some(&edition.sha256)));
    edition.sha256 = "0".repeat(64);
    assert!(write(input, &search.discovery).is_err());
    assert_eq!(
        store
            .latest_publication(PROJECT, REPORT)
            .unwrap()
            .unwrap()
            .0
            .version,
        1
    );
}

#[test]
fn keeps_negative_trials_notebooks_and_exact_source_versions() {
    let (_dir, store) = store();
    let protocol = save(
        &store,
        "trial-1-protocol.json",
        json!({
            "dataset":"signal","hypothesis":"Averaging helps","seed":7,"groups":8,"samples_per_group":8,"minimum_improvement":0.2
        }),
    );
    let counts = |correct: u32| {
        json!({"balanced_accuracy":f64::from(correct)/8.0,
        "class_count":[8,8],"class_correct":[correct,correct],"class_recall":[f64::from(correct)/8.0,f64::from(correct)/8.0]})
    };
    let trial = save(
        &store,
        "trial-1-verification_report.json",
        json!({
            "reproduced":true,"supported":false,"baseline_balanced_accuracy":0.75,"proposed_balanced_accuracy":0.875,
            "minimum_improvement":0.2,"improvement":0.125,"baseline_recount":counts(6),"proposed_recount":counts(7),"replay_python_version":"3.11"
        }),
    );
    let notebook = save(
        &store,
        "trial-1-research_notebook.ipynb",
        json!({"cells":[],"nbformat":4}),
    );
    let csv = store
        .publish(
            PROJECT,
            "trial-1-experiment_results.csv",
            "text/csv",
            None,
            b"group,label\n1,0\n",
        )
        .unwrap();
    let newer = store
        .publish(PROJECT, &csv.name, "text/csv", None, b"group,label\n2,1\n")
        .unwrap();
    let files = [trial, protocol, notebook, csv.clone()];
    let outputs = publish(
        &store,
        PROJECT,
        "Compare",
        draft(),
        None,
        &files,
        &CancellationToken::new(),
    )
    .unwrap();
    let (md, preview) = preview(&store, &outputs);
    assert!(md.contains("Synthetic data"));
    assert!(md.contains("75.00% → 87.50%"));
    assert!(md.contains("Hypothesis supported no"));
    assert!(md.contains(&csv.sha256));
    assert!(!md.contains(&newer.sha256));
    assert_eq!(preview.notebook_count, 1);
    assert_eq!(
        preview.manifest.entries[&csv.name].artifact.version,
        csv.version
    );
    assert_eq!(preview.manifest.provenance.len(), files.len());
    assert_eq!(preview.manifest.seeds["trial-1"], 7);
    assert_eq!(
        preview.manifest.expected_metrics["trial-1.improvement"],
        0.125
    );
}

#[test]
fn shows_local_cad_outputs_without_requiring_public_search() {
    let (_dir, store) = store();
    let file = save(
        &store,
        "box_measurements.json",
        json!({
            "lengthMm":20,"widthMm":10,"heightMm":5,"volumeMm3":1000,"surfaceAreaMm2":700,"verified":true
        }),
    );
    let outputs = publish(
        &store,
        PROJECT,
        "Measure",
        draft(),
        None,
        &[file],
        &CancellationToken::new(),
    )
    .unwrap();
    let (md, preview) = preview(&store, &outputs);
    assert!(md.contains("Volume 1000 mm³"));
    assert!(md.contains("No external literature was cited."));
    assert_eq!(
        preview.manifest.expected_metrics["box.v1.surfaceAreaMm2"],
        700.
    );
}

#[test]
fn rejects_unknown_citations_urls_non_prose_sections_and_altered_receipts() {
    let (_dir, store) = store();
    let file = save(&store, "result.json", json!({"measurement":100}));
    let cancel = CancellationToken::new();
    let write = |input: Value, r: &Receipt| {
        publish(
            &store,
            PROJECT,
            "Compare",
            input,
            None,
            std::slice::from_ref(r),
            &cancel,
        )
    };
    for reference in [
        "[e-unknown]",
        "e-123456789a",
        "[1]",
        "10.1234/abc",
        "http://example.org",
        "WWW.example.org",
        "[fake](file:///etc)",
    ] {
        let mut input = draft();
        input["related_work"] = json!(format!(
            "This result is described in a purportedly related study {reference}."
        ));
        assert!(write(input, &file).is_err(), "{reference}");
    }
    let mut input = draft();
    input["methods"] = json!("None");
    assert!(write(input, &file).is_err());
    let mut tampered = file.clone();
    tampered.sha256 = "0".repeat(64);
    assert!(write(draft(), &tampered).is_err());
    cancel.cancel();
    assert_eq!(write(draft(), &file).unwrap_err().code, "cancelled");
    assert!(store.latest_publication(PROJECT, REPORT).unwrap().is_none());
}

#[test]
fn bundle_scan_failure_rolls_back_the_paper_as_well() {
    let (_dir, store) = store();
    let file = save(&store, "result.json", json!({"password":"fixture"}));
    assert!(publish(
        &store,
        PROJECT,
        "Compare",
        draft(),
        None,
        &[file],
        &CancellationToken::new()
    )
    .is_err());
    for name in [REPORT, ARCHIVE] {
        assert!(store.latest_publication(PROJECT, name).unwrap().is_none());
    }
}
