use super::*;
use crate::native::test_storage_helper;
use athena_storage::{DatasetEntry, StoreQuota};
use std::{path::Path, sync::atomic::AtomicBool, time::Duration};

const PROJECT: &str = "rms-fixture";
const SESSION: &str = "signal-discussion";
const RECORDING: &str = "two-channel";
const FIXTURE: [[f32; 2]; 9] = [
    [0., 1.],
    [2., -1.],
    [0., 1.],
    [-2., -1.],
    [0., 3.],
    [4., -3.],
    [0., 3.],
    [-4., -3.],
    [f32::NAN, f32::NAN],
];

fn open(root: &Path) -> (std::sync::Arc<NativeHost>, ScientificBlobStore) {
    let helper = test_storage_helper();
    let host = NativeHost::open(
        &root.join("private").join("native.sqlite"),
        helper.clone(),
        "http://127.0.0.1:1",
    )
    .unwrap();
    let blobs = ScientificBlobStore::open_with_helper(
        &root.join("scientific-blobs"),
        StoreQuota::default(),
        helper.as_deref(),
    )
    .unwrap();
    (host, blobs)
}

fn setup() -> (
    tempfile::TempDir,
    std::sync::Arc<NativeHost>,
    ScientificBlobStore,
) {
    let root = tempfile::tempdir().unwrap();
    let (host, blobs) = open(root.path());
    host.store.create_project(PROJECT, PROJECT).unwrap();
    host.store.create_project("other", "Other project").unwrap();
    host.store
        .create_session(PROJECT, SESSION, SESSION)
        .unwrap();
    host.store.select_session(PROJECT, SESSION).unwrap();
    (root, host, blobs)
}

fn register(
    blobs: &ScientificBlobStore,
    frames: &[[f32; 2]],
    sampling_hz: f64,
    unit: Option<&str>,
) -> DatasetEntry {
    let bytes: Vec<_> = frames
        .iter()
        .flatten()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    let blob = blobs
        .import(
            PROJECT,
            "application/octet-stream",
            bytes.as_slice(),
            &AtomicBool::new(false),
        )
        .unwrap();
    blobs
        .registry()
        .register_with_format(
            PROJECT,
            RECORDING,
            &blob.sha256,
            Some(DatasetFormat::Signal {
                modality: "EMG".into(),
                sampling_hz,
                channels: vec!["CH1".into(), "CH2".into()],
                unit: unit.map(str::to_owned),
                file_name: Some("synthetic.f32".into()),
            }),
        )
        .unwrap()
}

fn selection(entry: &DatasetEntry) -> Selection {
    Selection {
        artifact_id: entry.dataset_id.clone(),
        artifact_version: entry.version,
        sha256: entry.blob.sha256.clone(),
        channels: vec!["CH1".into(), "CH2".into()],
        range: [1., 2.],
    }
}

fn previous() -> Comparison {
    Comparison {
        channel: None,
        range: [0., 1.],
    }
}

#[tokio::test]
async fn approved_exact_comparison_survives_restart_and_replacement() {
    let (root, host, blobs) = setup();
    let prior = [[1., 3.], [-7., -3.], [-1., 3.], [7., -3.]];
    let selected = [[2., 8.], [-14., -8.], [-2., 8.], [14., -8.]];
    let mut frames = prior.repeat(750);
    frames.extend(selected.repeat(750));
    let first = register(&blobs, &frames, 1000., Some("µV"));
    let mut attached = selection(&first);
    attached.range = [3., 6.];
    let comparison = Comparison {
        channel: None,
        range: [0., 3.],
    };
    let plan = Plan::resolve(&blobs, PROJECT, attached, comparison).unwrap();
    let preview = plan.approval(None);
    for detail in [
        &first.blob.sha256,
        "[3, 6) s",
        "[0, 3) s",
        "CH1",
        "CH2",
        "µV",
        "two-channel v1",
    ] {
        assert!(preview.contains(detail), "missing {detail}");
    }

    let task = host.reserve(SESSION).unwrap();
    let prompt = "Compare the selected RMS with the previous three seconds.";
    admit(&task, PROJECT, prompt, std::future::ready(Ok(())))
        .await
        .unwrap();
    let run = task.run.clone();
    let journal = host.store.journal();
    journal
        .record_event(
            SESSION,
            &run,
            "tool.started",
            &json!({"round":1,"id":TOOL,"name":TOOL}),
        )
        .unwrap();
    let next = register(&blobs, &vec![[100., -200.]; 6000], 1000., Some("µV"));
    assert_eq!(next.version, 2);
    assert_ne!(next.blob.sha256, first.blob.sha256);

    let deadline = Instant::now() + Duration::from_secs(5);
    let (receipt, event) = publish(
        &host.store,
        (SESSION, &run),
        &blobs,
        &plan,
        &task.cancel,
        deadline,
    )
    .unwrap();
    assert_eq!(receipt.session.as_deref(), Some(SESSION));
    assert_eq!(receipt.run.as_deref(), Some(run.as_str()));
    let result = &event.payload["result"];
    assert_eq!(event.kind, "tool.completed");
    assert_eq!(event.payload["round"], 1);
    assert_eq!(event.payload["id"], TOOL);
    assert_eq!(result["receipt"], json!(receipt));
    assert_eq!(
        result["source"],
        json!({
            "projectId":PROJECT, "artifactId":RECORDING, "artifactVersion":1,
            "sha256":first.blob.sha256, "fileName":"synthetic.f32"
        })
    );
    let rows = result["rows"].as_array().unwrap();
    let expected = [
        ("selection", "CH1", [3., 6.], 10.),
        ("selection", "CH2", [3., 6.], 8.),
        ("comparison", "CH1", [0., 3.], 5.),
        ("comparison", "CH2", [0., 3.], 3.),
    ];
    assert_eq!(rows.len(), expected.len());
    for (row, (interval, channel, range, rms)) in rows.iter().zip(expected) {
        assert_eq!(
            *row,
            json!({"interval":interval,"channel":channel,"range":range,"samples":3000,"unit":"µV","rms":rms})
        );
    }
    journal
        .complete(
            SESSION,
            &run,
            &[],
            &json!({"workflowReceipt":{"editions":[receipt]}}),
        )
        .unwrap();
    drop(task);
    drop(host);
    drop(blobs);

    let (restarted, blobs) = open(root.path());
    assert_eq!(
        restarted.store.journal().replay(SESSION, 0).unwrap()[2],
        event
    );
    let (reopened, bytes) = restarted
        .store
        .publication(PROJECT, EDITION, receipt.version)
        .unwrap();
    assert_eq!(reopened, receipt);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["rows"],
        result["rows"]
    );
    let resolved = blobs.registry().get(PROJECT, RECORDING, 1).unwrap();
    assert_eq!(resolved, first);
    assert_eq!(
        blobs
            .read_range(PROJECT, &resolved.blob.sha256, 0, 8)
            .unwrap(),
        [1., 3_f32]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert!(restarted
        .store
        .publication("other", EDITION, receipt.version)
        .is_err());
}

#[tokio::test]
async fn denial_prevents_admission_and_cancellation_rolls_back_publication() {
    let (_root, host, blobs) = setup();
    let first = register(&blobs, &FIXTURE, 4., Some("mV"));
    let _prepared = Plan::resolve(&blobs, PROJECT, selection(&first), previous()).unwrap();
    let task = host.reserve(SESSION).unwrap();
    let denied = Err(EngineError::new("approval_declined", "Fixture declined."));
    assert_eq!(
        admit(&task, PROJECT, "Compare", std::future::ready(denied))
            .await
            .unwrap_err()
            .code,
        "approval_declined"
    );
    assert!(host.store.journal().replay(SESSION, 0).unwrap().is_empty());
    assert!(host
        .store
        .publications_page(PROJECT, None)
        .unwrap()
        .editions
        .is_empty());
    task.cancel.cancel();
    assert_eq!(
        admit(&task, PROJECT, "Compare", std::future::pending())
            .await
            .unwrap_err()
            .code,
        "cancelled"
    );
    drop(task);
    let task = host.reserve(SESSION).unwrap();
    admit(&task, PROJECT, "Compare", std::future::ready(Ok(())))
        .await
        .unwrap();
    let failure = host
        .store
        .publish_run_tool_result(
            PROJECT,
            (SESSION, &task.run),
            Publication {
                name: EDITION,
                media_type: "application/json",
                bytes: b"{}",
            },
            TOOL,
            serde_json::Map::new(),
            || Err(EngineError::new("cancelled", "Cancelled before commit.")),
        )
        .unwrap_err();
    assert_eq!(failure.code, "cancelled");
    assert_eq!(host.store.journal().replay(SESSION, 0).unwrap().len(), 1);
    assert!(host
        .store
        .publications_page(PROJECT, None)
        .unwrap()
        .editions
        .is_empty());
    host.store
        .journal()
        .finish(
            SESSION,
            &task.run,
            "run.cancelled",
            &json!({"code":"cancelled"}),
        )
        .unwrap();
}

#[tokio::test]
async fn restart_recovers_the_card_if_inference_never_finished() {
    let (root, host, blobs) = setup();
    let first = register(&blobs, &FIXTURE, 4., Some("mV"));
    let plan = Plan::resolve(&blobs, PROJECT, selection(&first), previous()).unwrap();
    let task = host.reserve(SESSION).unwrap();
    admit(&task, PROJECT, "Compare", std::future::ready(Ok(())))
        .await
        .unwrap();
    host.store
        .journal()
        .record_event(
            SESSION,
            &task.run,
            "tool.started",
            &json!({"round":1,"id":TOOL,"name":TOOL}),
        )
        .unwrap();
    let (receipt, completed) = publish(
        &host.store,
        (SESSION, &task.run),
        &blobs,
        &plan,
        &task.cancel,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    drop(task);
    drop(host);
    drop(blobs);

    let (restarted, _) = open(root.path());
    let replay = restarted.replay(PROJECT, SESSION, 0, None).unwrap();
    assert_eq!(replay.events[2], completed);
    assert_eq!(replay.events[3].kind, "run.interrupted");
    assert_eq!(
        restarted
            .store
            .publication(PROJECT, EDITION, receipt.version)
            .unwrap()
            .0,
        receipt
    );
}

#[test]
fn ranges_channels_units_and_nonfinite_samples_are_checked() {
    let (_root, _host, blobs) = setup();
    let legacy = register(&blobs, &FIXTURE, 4., None);
    assert_eq!(
        Plan::resolve(&blobs, PROJECT, selection(&legacy), previous())
            .err()
            .unwrap()
            .code,
        "signal_unit_required"
    );
    let current = register(&blobs, &FIXTURE, 4., Some("mV"));
    let mut changed = selection(&current);
    changed.sha256 = "a".repeat(64);
    assert_eq!(
        Plan::resolve(&blobs, PROJECT, changed, previous())
            .err()
            .unwrap()
            .code,
        "signal_edition_changed"
    );
    assert!(Plan::resolve(&blobs, "other", selection(&current), previous()).is_err());
    assert_eq!(sample_range(10, 10., [0.1, 0.3]).unwrap(), 1..3);
    assert_eq!(sample_range(10, 10., [0.11, 0.31]).unwrap(), 2..4);
    assert!(sample_range(10, 10., [0.01, 0.03]).is_err());
    assert!(sample_range(10, 10., [0., 1.01]).is_err());

    let mut selected = selection(&current);
    selected.channels = vec!["CH1".into()];
    let chosen = Comparison {
        channel: Some("CH2".into()),
        range: [1., 2.],
    };
    let plan = Plan::resolve(&blobs, PROJECT, selected, chosen).unwrap();
    let cancel = CancellationToken::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let rows = plan.collect(&blobs, &cancel, deadline).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].channel, "CH2");
    assert_eq!(rows[1].rms, 3.);
    cancel.cancel();
    assert_eq!(
        plan.collect(&blobs, &cancel, deadline).err().unwrap().code,
        "cancelled"
    );

    let corrupt = Comparison {
        channel: Some("CH2".into()),
        range: [2., 2.25],
    };
    let plan = Plan::resolve(&blobs, PROJECT, selection(&current), corrupt).unwrap();
    assert_eq!(
        plan.collect(&blobs, &CancellationToken::new(), deadline)
            .err()
            .unwrap()
            .code,
        "nonfinite_signal_sample"
    );
}
