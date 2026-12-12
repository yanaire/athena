use super::*;
use athena_storage::research_bundle::preview_bundle;
use serde_json::json;

const PROJECT: &str = "fixture";
const CSV: &str = "\u{feff}t,V1,출력\r\n0,3,7\r\n0.5,-4,-7\r\n1,0,5\r\n1.5,0,-5\r\n2,12,5\r\n";
fn request() -> Value {
    json!({"csv":CSV,"channels":["출력","V1"],"samplingHz":2,"unit":"mV"})
}

#[test]
fn approval_is_bound_to_the_exact_input_and_rejects_unsafe_or_ambiguous_data() {
    let prompt = preview(&request()).unwrap();
    assert!(prompt.contains("출력, V1") && prompt.contains("2 Hz"));
    assert!(prompt.contains("5개 표본"));
    assert!(prompt.contains(&digest(CSV.as_bytes())));
    assert!(!prompt.contains("0.5,-4,-7"));
    for csv in [
        "V1,V1\n1,1\n2,2",
        "V1,출력\n1,2\n3",
        "V1,출력\n1,2\n3,4,5",
        "V1,출력\n1,2",
        "V1,출력\nNaN,2\n3,4",
        "V1,출력\n1e200,2\n3,4",
        "V1,출력\n1e-100,2\n3,4",
        "V1,출력\n1,2\n,4",
        "V1,출력\n1,2\n=3,4",
        "V1,출력\n1,2\n\n3,4",
        "/tmp/input.csv",
        "https://example.org/input.csv",
    ] {
        let mut value = request();
        value["csv"] = json!(csv);
        assert!(preview(&value).is_err(), "{csv}");
    }
    for (field, bad) in [
        ("channels", json!(["unknown"])),
        ("channels", json!(["V1", "V1"])),
        ("samplingHz", json!(0)),
        ("unit", json!("")),
        ("unit", json!("-1")),
        ("path", json!("/private/input.csv")),
        ("csv", json!("0".repeat(MAX_CSV + 1))),
    ] {
        let mut value = request();
        value[field] = bad;
        assert!(preview(&value).is_err(), "{field}");
    }
}

#[tokio::test]
async fn creates_authentic_editions_and_three_windows_for_selected_channels() {
    let (_dir, store) = crate::literature::store();
    let cancel = CancellationToken::new();
    let (data, receipts) = execute(&store, PROJECT, &request(), &cancel).await.unwrap();
    let analysis: Analysis = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(analysis.source.sha256, digest(CSV.as_bytes()));
    let samples: Vec<u8> = [7f32, 3., -7., -4., 5., 0., -5., 0., 5., 12.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let signal = analysis.signal;
    assert_eq!(signal.dataset.sha256, digest(&samples));
    assert_eq!(signal.selected_samples_sha256, digest(&samples));
    assert_eq!(signal.frame_range, [0, 5]);
    assert_eq!(signal.range_seconds, [0., 2.5]);
    assert_eq!(signal.half_split_frame, Some(2));
    let rows = &signal.rows;
    assert_eq!(rows[0].channel, "출력");
    assert_eq!(rows[0].unit, "mV");
    assert_eq!(rows[0].early_rms, Some(7.));
    assert_eq!(rows[0].late_rms, Some(5.));
    assert_eq!(rows[1].channel, "V1");
    assert_eq!(rows[1].rms, (169_f64 / 5.).sqrt());
    assert_eq!(rows[1].early_rms, Some(12.5_f64.sqrt()));
    assert_eq!(rows[1].late_rms, Some(48_f64.sqrt()));
    assert_eq!(receipts.len(), 2);
    for r in &receipts {
        let (pin, bytes) = store.publication(PROJECT, &r.name, r.version).unwrap();
        assert_eq!(&pin, r);
        match r.name.as_str() {
            MEASUREMENTS => assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), data),
            "signal_rms.csv" => {
                let csv = String::from_utf8(bytes).unwrap();
                assert_eq!(csv.lines().count(), 3);
                assert!(csv.contains(",7,5,mV"));
            }
            _ => panic!("Unexpected output"),
        }
    }
    // A later selection of a different column must leave both old editions intact.
    let mut second = request();
    second["channels"] = json!(["V1"]);
    let (updated, _) = execute(&store, PROJECT, &second, &cancel).await.unwrap();
    let latest: Analysis = serde_json::from_value(updated).unwrap();
    assert_eq!(latest.signal.dataset.version, 2);
    let dir = store.v040_project_dir(PROJECT, "recordings").unwrap();
    let blobs = ScientificBlobStore::open(&dir, StoreQuota::default()).unwrap();
    for reference in [analysis.source, signal.dataset] {
        let entry = blobs
            .registry()
            .get(PROJECT, &reference.artifact_id, 1)
            .unwrap();
        assert_eq!(entry.blob.sha256, reference.sha256);
        assert!(blobs
            .registry()
            .get("other", &reference.artifact_id, 1)
            .is_err());
    }
}

#[tokio::test]
async fn original_data_are_digest_only_in_the_paper_and_cancellation_creates_no_outputs() {
    let (dir, store) = crate::literature::store();
    let stop = CancellationToken::new();
    stop.cancel();
    assert_eq!(
        execute(&store, PROJECT, &request(), &stop)
            .await
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert!(store
        .latest_publication(PROJECT, MEASUREMENTS)
        .unwrap()
        .is_none());
    let cancel = CancellationToken::new();
    let (_, receipts) = execute(&store, PROJECT, &request(), &cancel).await.unwrap();
    let prose = "This report summarizes only the recorded channels in the supplied dataset.";
    let draft = json!({"title":"Recording analysis","abstract":prose,"introduction":prose,"related_work":prose,
        "methods":prose,"results_analysis":prose,"discussion":prose,"limitations":prose,"conclusion":prose});
    let outputs =
        crate::manuscript::publish(&store, PROJECT, "Analyze", draft, None, &receipts, &cancel)
            .unwrap();
    let get = |i: usize| {
        store
            .publication(PROJECT, &outputs[i].name, outputs[i].version)
            .unwrap()
            .1
    };
    let paper = String::from_utf8(get(0)).unwrap();
    assert!(paper.contains("Early 7 mV · Late 5 mV"));
    assert!(paper.contains("Uniform sampling is assumed."));
    let path = dir.path().canonicalize().unwrap().join("project.athena");
    std::fs::write(&path, get(1)).unwrap();
    let preview = preview_bundle(&path).unwrap();
    assert_eq!(preview.external_datasets.len(), 2);
    assert_eq!(preview.embedded_count, 3);
    assert_eq!(
        preview.manifest.expected_metrics["signal.v1.출력.late_rms"],
        5.
    );
    assert!(preview
        .manifest
        .reproduction
        .dataset_digests
        .iter()
        .any(|r| r.sha256 == digest(CSV.as_bytes())));
    assert!(preview
        .manifest
        .provenance
        .iter()
        .any(|edge| edge.from.digest == Some(digest(CSV.as_bytes()))
            && edge.to.digest.as_deref() == Some(receipts[0].sha256.as_str())));
}

#[tokio::test]
async fn chat_approval_is_specific_to_the_samples_and_selected_columns() {
    let dir = tempfile::tempdir().unwrap();
    let invoke = |input: Value, approval: String| {
        crate::chat::handle(
            dir.path().into(),
            json!({"thread":"trace","action":"signal","input":input}).to_string(),
            approval,
        )
    };
    let preview = invoke(request(), String::new()).await;
    let grant = preview["approval"]["digest"].as_str().unwrap();
    assert_eq!(grant.len(), 64);
    for (field, value) in [
        ("csv", json!(CSV.replace("-7", "-9"))),
        ("channels", json!(["V1", "출력"])),
    ] {
        let mut changed = request();
        changed[field] = value;
        let denied = invoke(changed, grant.into()).await;
        assert_eq!(denied["code"], "research_input", "{denied}");
    }
    assert_eq!(
        crate::chat::outputs(dir.path(), "trace", None).unwrap()["outputs"],
        json!([])
    );
    let result = invoke(request(), grant.into()).await;
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["measurements"]["signal"]["rows"][0]["early_rms"], 7.);
    assert_eq!(result["saved"][0]["name"], MEASUREMENTS);
    assert_eq!(result["saved"][1]["name"], "signal_rms.csv");
    assert_eq!(result["saved"].as_array().unwrap().len(), 2);
    assert!(!result.to_string().contains("0.5,-4,-7"));
}
