use athena_core::EngineError;
use athena_research::autonomous::dataset::{
    parse_and_preprocess_emg_csv, register_emg_dataset_edition, split_by_subject, DataOrigin,
    DatasetProvenance, EmgChannelFeatures, EmgPreprocessConfig, MissingDataReport, MissingPolicy,
};
use athena_storage::{DatasetFormat, DesktopStore, ScientificBlobStore, StoreQuota};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const SYNTHETIC_CSV: &[u8] = b"subject_id,time_s,ch10,label,ch2\r\n\
    \"s,1\",0,1,\"grip \"\"tight\"\"\",11\r\n\
    s2,0,101,relax,211\r\n\
    \"s,1\",0.1,5,\"grip \"\"tight\"\"\",13\r\n\
    s2,0.1,105,relax,213\r\n\
    \"s,1\",0.2,0,\"grip \"\"tight\"\"\",13\r\n\
    s2,0.2,100,relax,213\r\n\
    \"s,1\",0.3,6,\"grip \"\"tight\"\"\",11\r\n\
    s2,0.3,106,relax,211\r\n";
const SYNTHETIC_UNLABELED: &[u8] = b"subject_id,time_s,ch1\ns1,0,1\ns1,0.1,2\n";

fn synthetic_config(window_size: usize) -> EmgPreprocessConfig {
    EmgPreprocessConfig {
        dataset_id: "synthetic_emg".into(),
        origin: DataOrigin::Synthetic,
        source_url: "test-fixture".into(),
        license: "Synthetic fixture terms".into(),
        license_verified: false,
        expected_sha256: None,
        sampling_rate_hz: Some(10.),
        units: Some("mV".into()),
        window_size,
        step_size: 1,
        missing_policy: MissingPolicy::DropRow,
        require_labels: false,
    }
}

fn digest(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}

fn assert_error(error: EngineError, code: &str, message: &str) {
    assert_eq!((error.code, error.message.as_str()), (code, message));
}

#[test]
fn provenance_validation_checks_digest_public_attestation_and_source_pin() {
    let config = synthetic_config(2);
    let provenance = parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &config)
        .unwrap()
        .provenance;
    provenance.validate().unwrap();
    assert_eq!(provenance.original_sha256, digest(SYNTHETIC_CSV));

    for sha in [
        provenance.original_sha256.to_ascii_uppercase(),
        provenance.original_sha256[..63].into(),
    ] {
        let mut invalid = provenance.clone();
        invalid.original_sha256 = sha;
        assert!(invalid.validate().is_err());
    }
    let mut invalid = provenance.clone();
    invalid.license = " ".into();
    assert!(invalid.validate().is_err());

    // Deliberately invalid public claims over synthetic fixtures must fail.
    let mut alleged_public = EmgPreprocessConfig {
        origin: DataOrigin::RealPublic,
        source_url: "https://example.invalid/recording.csv".into(),
        license: "Fixture attestation".into(),
        expected_sha256: Some(provenance.original_sha256.clone()),
        ..config
    };
    assert!(parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &alleged_public).is_err());
    alleged_public.license_verified = true;
    alleged_public.expected_sha256 = None;
    assert!(parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &alleged_public).is_err());
    alleged_public.expected_sha256 = Some(digest(SYNTHETIC_UNLABELED));
    assert!(parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &alleged_public).is_err());
    alleged_public.expected_sha256 = Some(provenance.original_sha256);
    for source in [
        "http://example.invalid/recording.csv",
        "https:///recording.csv",
    ] {
        alleged_public.source_url = source.into();
        assert!(
            parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &alleged_public).is_err(),
            "accepted {source}"
        );
    }
}

#[test]
fn analysis_guards_require_ground_truth_and_preserve_synthetic_origin() {
    let mut prepared =
        parse_and_preprocess_emg_csv(SYNTHETIC_UNLABELED, &synthetic_config(2)).unwrap();
    assert_eq!(prepared.provenance.missing_data.missing_cells, 0);
    assert_error(
        prepared
            .provenance
            .require_labeled_for_classification()
            .unwrap_err(),
        "unlabeled_dataset",
        "Classification accuracy cannot be computed on an unlabeled dataset.",
    );
    for origin in [
        DataOrigin::Synthetic,
        DataOrigin::UserProvided,
        DataOrigin::RealPublic,
    ] {
        prepared.provenance.origin = origin;
        assert_error(
            prepared.provenance.require_real_data().unwrap_err(),
            "synthetic_data_not_real",
            "Synthetic data cannot be used as real observations.",
        );
        if origin != DataOrigin::Synthetic {
            assert_error(
                prepared.provenance.validate().unwrap_err(),
                "dataset_origin_conflict",
                "The declared data origin conflicts with the source pin.",
            );
        }
    }
}

#[test]
fn subject_splits_cover_each_subject_once_and_replay_independent_of_input_order() {
    for n in [2, 6, 36] {
        let ids: Vec<_> = (0..n).map(|i| format!("subject_{i:02}")).collect();
        let repeated: Vec<_> = ids
            .iter()
            .rev()
            .cycle()
            .skip(n / 2)
            .take(n * 2)
            .cloned()
            .collect();
        for seed in [0, 17, u64::MAX] {
            let split = split_by_subject(&ids, 0.6, 0.2, seed).unwrap();
            assert_eq!(split.seed, seed);
            assert_eq!(split, split_by_subject(&repeated, 0.6, 0.2, seed).unwrap());
            split.verify_disjoint().unwrap();

            let partitions = [
                &split.train_subjects,
                &split.validation_subjects,
                &split.test_subjects,
            ];
            let mut covered = BTreeSet::new();
            for id in partitions.into_iter().flatten() {
                assert!(covered.insert(id), "duplicate subject {id}");
            }
            assert_eq!(covered, ids.iter().collect());
            assert_eq!(split.validation_subjects.is_empty(), n == 2);

            let mut leaked = split.clone();
            leaked.test_subjects.push(split.train_subjects[0].clone());
            assert!(leaked.verify_disjoint().is_err());
        }
    }

    let ids = ["s1".into(), "s2".into()];
    for (train, val) in [(0., 0.2), (0.6, -0.1), (0.5, 0.5), (f64::NAN, 0.)] {
        assert!(split_by_subject(&ids, train, val, 0).is_err());
    }
    assert!(split_by_subject(&["s1".into(), "s1".into()], 0.6, 0.2, 0).is_err());
}

fn assert_features(actual: &EmgChannelFeatures, rms: f64, mav: f64, wl: f64, zc: usize) {
    for (value, expected) in [(actual.rms, rms), (actual.mav, mav), (actual.wl, wl)] {
        assert!((value - expected).abs() < 1e-10, "{value} != {expected}");
    }
    assert_eq!(actual.zc, zc);
}

#[test]
fn synthetic_csv_and_tsv_center_each_subject_and_preserve_signed_features() {
    let config = EmgPreprocessConfig {
        require_labels: true,
        ..synthetic_config(4)
    };
    let csv = parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &config).unwrap();
    let tsv = parse_and_preprocess_emg_csv(
        b"subject_id\ttime_s\tch10\tlabel\tch2\n\
        s,1\t0\t1\t\"grip \"\"tight\"\"\"\t11\n\
        s2\t0\t101\trelax\t211\n\
        s,1\t0.1\t5\t\"grip \"\"tight\"\"\"\t13\n\
        s2\t0.1\t105\trelax\t213\n\
        s,1\t0.2\t0\t\"grip \"\"tight\"\"\"\t13\n\
        s2\t0.2\t100\trelax\t213\n\
        s,1\t0.3\t6\t\"grip \"\"tight\"\"\"\t11\n\
        s2\t0.3\t106\trelax\t211\n",
        &config,
    )
    .unwrap();
    for prepared in [csv, tsv] {
        let provenance = &prepared.provenance;
        assert_eq!(provenance.origin, DataOrigin::Synthetic);
        assert_eq!(provenance.labels, ["grip \"tight\"", "relax"]);
        assert_eq!(provenance.subject_ids, ["s,1", "s2"]);
        assert_eq!(
            provenance
                .channels
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["ch2", "ch10"]
        );
        assert_eq!(
            provenance
                .preprocessing
                .iter()
                .map(|step| step.name.as_str())
                .collect::<Vec<_>>(),
            [
                "source_ingest",
                "missing_data",
                "dc_removal",
                "full_wave_rectification",
                "windowing",
                "feature_extraction"
            ]
        );
        provenance.require_labeled_for_classification().unwrap();
        assert_eq!(prepared.windows.len(), 2);
        for (window, (subject, label)) in prepared
            .windows
            .iter()
            .zip([("s,1", "grip \"tight\""), ("s2", "relax")])
        {
            assert_eq!(
                (window.subject_id.as_str(), window.label.as_deref()),
                (subject, Some(label))
            );
            assert_eq!([window.start_time_s, window.end_time_s], [0., 0.3]);
            // ch2 centers to [-1, 1, 1, -1], ch10 to [-2, 2, -3, 3] for both subjects.
            assert_eq!(window.features.len(), 2);
            assert_features(&window.features[0], 1., 1., 4., 2);
            assert_features(&window.features[1], 6.5_f64.sqrt(), 2.5, 15., 3);
        }

        let mut split = split_by_subject(&provenance.subject_ids, 0.5, 0., 17).unwrap();
        let partition = if split.train_subjects[0] == "s,1" {
            "train"
        } else {
            "test"
        };
        let features_csv = prepared.feature_table_csv(&split).unwrap();
        let lines: Vec<_> = features_csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "subject_id,split,label,ch2_rms,ch2_mav,ch2_wl,ch2_zc,ch10_rms,ch10_mav,ch10_wl,ch10_zc");
        assert!(lines[1].starts_with(&format!("\"s,1\",{partition},\"grip \"\"tight\"\"\"")));
        split.test_subjects[0] = "outside".into();
        split.verify_disjoint().unwrap();
        assert!(prepared.feature_table_csv(&split).is_err());
    }
}

#[test]
fn synthetic_missing_policies_count_cells_and_change_feature_windows() {
    let raw = b"subject_id,time_s,label,ch1\n\
    s,0,rest,2\n\
    s,1,rest,4\n\
    s,2,rest,NaN\n\
    s,3,rest,6\n\
    s,4,rest,8\n\
    s,5,rest,\n\
    s,6,rest,15\n\
    ,7,rest,42\n\
    s,,rest,42\n";
    for (policy, dropped, name, expected_starts) in [
        (MissingPolicy::DropRow, 4, "drop_row", &[0., 3.][..]),
        (
            MissingPolicy::ZeroFill,
            2,
            "zero_fill",
            &[0., 1., 2., 3., 4., 5.][..],
        ),
    ] {
        let config = EmgPreprocessConfig {
            missing_policy: policy,
            sampling_rate_hz: Some(1.),
            ..synthetic_config(2)
        };
        let prepared = parse_and_preprocess_emg_csv(raw, &config).unwrap();
        assert_eq!(
            prepared.provenance.missing_data,
            MissingDataReport {
                total_rows: 9,
                missing_cells: 4,
                dropped_rows: dropped,
                imputation_strategy: name.into(),
            }
        );
        assert_eq!(
            prepared
                .windows
                .iter()
                .map(|w| w.start_time_s)
                .collect::<Vec<_>>(),
            expected_starts
        );
        if policy == MissingPolicy::DropRow {
            // Retained mean 7, with the second window containing [-1, 1].
            assert_features(&prepared.windows[0].features[0], 17_f64.sqrt(), 4., 2., 0);
            assert_features(&prepared.windows[1].features[0], 1., 1., 2., 1);
        } else {
            // Filled mean 5, with the window at t=2 containing [-5, 1].
            assert_features(&prepared.windows[2].features[0], 13_f64.sqrt(), 3., 6., 1);
        }
    }

    let missing_label = b"subject_id,time_s,label,ch1\ns,0,rest,2\ns,1,,NaN\ns,2,rest,4\n";
    let mut config = synthetic_config(1);
    let prepared = parse_and_preprocess_emg_csv(missing_label, &config).unwrap();
    assert_eq!(prepared.provenance.missing_data.missing_cells, 2);
    assert_eq!(prepared.provenance.missing_data.dropped_rows, 1);
    config.require_labels = true;
    assert!(parse_and_preprocess_emg_csv(missing_label, &config).is_err());
    assert!(parse_and_preprocess_emg_csv(SYNTHETIC_UNLABELED, &config).is_err());
}

#[test]
fn synthetic_windows_stop_at_label_changes_sampling_gaps_and_time_resets() {
    let raw = b"subject_id,time_s,label,ch1\n\
    s,0,a,1\n\
    s,0.1,a,2\n\
    s,0.2,b,3\n\
    s,0.3,b,4\n\
    s,0.8,b,5\n\
    s,0.9,b,6\n\
    s,0,b,7\n\
    s,0.1,b,8\n";
    let prepared = parse_and_preprocess_emg_csv(raw, &synthetic_config(2)).unwrap();
    let windows: Vec<_> = prepared
        .windows
        .iter()
        .map(|w| (w.start_time_s, w.end_time_s, w.label.as_deref()))
        .collect();
    assert_eq!(
        windows,
        [
            (0., 0.1, Some("a")),
            (0.2, 0.3, Some("b")),
            (0.8, 0.9, Some("b")),
            (0., 0.1, Some("b"))
        ]
    );
}

#[test]
fn synthetic_registration_round_trips_exact_editions_and_never_relabels_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let desktop_path = root.join("desktop/native.db");
    let blob_path = root.join("blobs");
    let store = DesktopStore::open(&desktop_path, None).unwrap();
    let blobs = ScientificBlobStore::open(&blob_path, StoreQuota::default()).unwrap();
    let project = "emg_test";
    store.create_project(project, "Synthetic EMG").unwrap();

    let config = synthetic_config(2);
    let dataset_id = &config.dataset_id;
    let mut provenance = parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &config)
        .unwrap()
        .provenance;
    let mut invalid = provenance.clone();
    invalid.original_sha256 = digest(SYNTHETIC_UNLABELED);
    assert!(register_emg_dataset_edition(
        &blobs,
        &store,
        project,
        dataset_id,
        SYNTHETIC_CSV,
        &mut invalid
    )
    .is_err());
    assert_eq!(invalid.edition_version, 0);
    assert_eq!(blobs.project_bytes(project).unwrap(), 0);
    assert!(blobs.registry().list(project).unwrap().is_empty());
    assert!(store
        .publications_page(project, None)
        .unwrap()
        .editions
        .is_empty());

    let (first, receipt1) = register_emg_dataset_edition(
        &blobs,
        &store,
        project,
        dataset_id,
        SYNTHETIC_CSV,
        &mut provenance,
    )
    .unwrap();
    assert_eq!(first.version, 1);
    assert_eq!(provenance.edition_version, first.version);
    let saved1 = provenance.clone();
    let publications = store.publications_page(project, None).unwrap().editions;
    assert_eq!(
        register_emg_dataset_edition(
            &blobs,
            &store,
            project,
            dataset_id,
            SYNTHETIC_CSV,
            &mut provenance,
        )
        .unwrap(),
        (first.clone(), receipt1.clone())
    );
    assert_eq!(provenance, saved1);

    for conflicting_id in [dataset_id.as_str(), "alias"] {
        let mut conflicting = parse_and_preprocess_emg_csv(
            SYNTHETIC_CSV,
            &EmgPreprocessConfig {
                dataset_id: conflicting_id.into(),
                origin: DataOrigin::UserProvided,
                ..config.clone()
            },
        )
        .unwrap()
        .provenance;
        assert_error(
            register_emg_dataset_edition(
                &blobs,
                &store,
                project,
                conflicting_id,
                SYNTHETIC_CSV,
                &mut conflicting,
            )
            .unwrap_err(),
            "dataset_origin_conflict",
            "The declared data origin conflicts with the source pin.",
        );
        assert_eq!(conflicting.edition_version, 0);
    }
    assert_eq!(
        blobs.registry().list(project).unwrap(),
        std::slice::from_ref(&first)
    );
    assert_eq!(
        store.publications_page(project, None).unwrap().editions,
        publications
    );

    let mut saved2 = parse_and_preprocess_emg_csv(SYNTHETIC_UNLABELED, &config)
        .unwrap()
        .provenance;
    let (second, receipt2) = register_emg_dataset_edition(
        &blobs,
        &store,
        project,
        dataset_id,
        SYNTHETIC_UNLABELED,
        &mut saved2,
    )
    .unwrap();
    assert_eq!(second.version, 2);
    assert_eq!(saved2.edition_version, second.version);
    drop(blobs);
    drop(store);

    let store = DesktopStore::open_existing(&desktop_path).unwrap();
    let blobs = ScientificBlobStore::open(&blob_path, StoreQuota::default()).unwrap();
    assert_eq!(
        blobs.registry().list(project).unwrap(),
        [second.clone(), first.clone()]
    );
    for (entry, receipt, saved, raw) in [
        (first, receipt1, saved1, SYNTHETIC_CSV),
        (second, receipt2, saved2, SYNTHETIC_UNLABELED),
    ] {
        assert_eq!(
            blobs
                .registry()
                .get(project, dataset_id, entry.version)
                .unwrap(),
            entry
        );
        assert_eq!(entry.format, Some(DatasetFormat::Csv));
        assert_eq!(entry.blob.media_type, "text/csv");
        assert_eq!(entry.blob.size_bytes, raw.len() as u64);
        assert_eq!(entry.blob.sha256, digest(raw));
        assert_eq!(
            blobs
                .read_range(project, &entry.blob.sha256, 0, raw.len())
                .unwrap(),
            raw
        );
        assert_eq!(receipt.project, project);
        assert_eq!(receipt.name, "dataset_provenance.json");
        assert_eq!(receipt.version, entry.version as u64);
        let (stored_receipt, bytes) = store
            .publication(project, &receipt.name, receipt.version)
            .unwrap();
        assert_eq!(stored_receipt, receipt);
        assert_eq!(stored_receipt.sha256, digest(&bytes));
        let persisted: DatasetProvenance = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(persisted, saved);
        assert_eq!(persisted.original_sha256, entry.blob.sha256);
        persisted.validate().unwrap();
    }
}

// Katmah et al., PhysioNet v1.0.0, DOI 10.13026/r0ea-7161. CC BY 4.0.
// https://physionet.org/content/multimodal-gait-dataset/1.0.0/Dataset/EMG_Data/
// First four data rows of EMG_{S10,S1}_{0.5,0.75}.csv, columns X [s] and
// right/left tibialis anterior MAV [Volts]. Subject and speed (m/s) come from
// the source filenames. The pin covers this normalized excerpt's UTF-8/LF bytes.
const PHYSIONET_EXCERPT: &[u8] = b"subject_id,time_s,ch1,ch2,label
S10,0.062307692307692175,3.437972069330423e-05,4.3591846581610605e-06,0.5
S10,0.12461538461538436,2.4852178286967805e-05,4.217911559341777e-06,0.5
S10,0.18692307692307655,1.0554919789977172e-05,4.223506541715475e-06,0.5
S10,0.24923076923076873,9.046374677505279e-06,4.5843824051890655e-06,0.5
S10,0.062307692307692175,9.18624910800266e-06,4.315124250335126e-06,0.75
S10,0.12461538461538436,6.283156598148784e-06,4.426324359011838e-06,0.75
S10,0.18692307692307655,2.0641260462876213e-05,5.100518804349956e-06,0.75
S10,0.24923076923076873,3.955786988498744e-05,5.176050961589832e-06,0.75
S1,0.062307692307692175,6.786704310002278e-06,3.751430562222898e-06,0.5
S1,0.12461538461538436,6.756631330281e-06,3.7192594466735803e-06,0.5
S1,0.18692307692307655,7.537130287479007e-06,3.7808041734403255e-06,0.5
S1,0.24923076923076873,8.430228101730108e-06,3.750031812425429e-06,0.5
S1,0.062307692307692175,2.5100455273966798e-05,3.68009462097992e-06,0.75
S1,0.12461538461538436,2.9195976756805447e-05,3.6703034093458578e-06,0.75
S1,0.18692307692307655,2.7683934814130377e-05,3.6982782925557936e-06,0.75
S1,0.24923076923076873,1.8042394696019907e-05,3.702474528684737e-06,0.75
";

#[test]
fn physionet_excerpt_reopens_from_its_publication_and_replays_the_feature_table() {
    let config = EmgPreprocessConfig {
        dataset_id: "physionet_gait_excerpt".into(),
        origin: DataOrigin::RealPublic,
        source_url: "https://physionet.org/content/multimodal-gait-dataset/1.0.0/Dataset/EMG_Data/"
            .into(),
        license: "CC BY 4.0".into(),
        license_verified: true,
        expected_sha256: Some(
            "889dd76e4560f8def2fb4b5c1c6d8b88bef11294fbd9887aeee4660f458ab9f2".into(),
        ),
        sampling_rate_hz: None,
        units: Some("V".into()),
        window_size: 4,
        step_size: 4,
        missing_policy: MissingPolicy::DropRow,
        require_labels: true,
    };
    let mut prepared = parse_and_preprocess_emg_csv(PHYSIONET_EXCERPT, &config).unwrap();
    prepared.provenance.require_real_data().unwrap();
    prepared
        .provenance
        .require_labeled_for_classification()
        .unwrap();
    assert_eq!(prepared.provenance.subject_ids, ["S1", "S10"]);
    assert_eq!(prepared.provenance.labels, ["0.5", "0.75"]);
    assert_eq!(prepared.provenance.missing_data.total_rows, 16);
    assert_eq!(prepared.windows.len(), 4);
    let ch1 = &prepared
        .windows
        .iter()
        .find(|w| w.subject_id == "S10" && w.label.as_deref() == Some("0.5"))
        .unwrap()
        .features[0];
    // Independent reduction of the eight S10 readings followed by this four-sample window.
    assert!((ch1.rms - 1.0485669159249803e-5).abs() < 1e-16);
    assert!((ch1.mav - 9.907651128197397e-6).abs() < 1e-16);
    assert!((ch1.wl - 2.5333346015798956e-5).abs() < 1e-16);
    assert_eq!(ch1.zc, 1);
    let split = split_by_subject(&prepared.provenance.subject_ids, 0.6, 0.2, 42).unwrap();
    let exported = prepared.feature_table_csv(&split).unwrap();
    assert_eq!(exported.lines().count(), 5);

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let blobs = ScientificBlobStore::open(&root.join("blobs"), StoreQuota::default()).unwrap();
    let store = DesktopStore::open(&root.join("workspace/native.db"), None).unwrap();
    store.create_project("gait", "Public gait excerpt").unwrap();
    let (entry, receipt) = register_emg_dataset_edition(
        &blobs,
        &store,
        "gait",
        &config.dataset_id,
        PHYSIONET_EXCERPT,
        &mut prepared.provenance,
    )
    .unwrap();
    let (_, json) = store
        .publication("gait", &receipt.name, receipt.version)
        .unwrap();
    let provenance: DatasetProvenance = serde_json::from_slice(&json).unwrap();
    assert_eq!(provenance, prepared.provenance);
    let pinned = blobs
        .registry()
        .get("gait", &provenance.dataset_id, provenance.edition_version)
        .unwrap();
    assert_eq!(pinned, entry);
    let raw = blobs
        .read_range(
            "gait",
            &pinned.blob.sha256,
            0,
            pinned.blob.size_bytes as usize,
        )
        .unwrap();
    assert_eq!(raw, PHYSIONET_EXCERPT);
    let replay = parse_and_preprocess_emg_csv(&raw, &config).unwrap();
    assert_eq!(replay.feature_table_csv(&split).unwrap(), exported);
}

#[test]
fn removed_source_declaration_and_partially_labeled_feature_tables_fail_closed() {
    let raw = b"subject_id,time_s,ch1,label\ns1,0,0,flex\ns1,0.1,2,rest\ns1,0.2,1,\n";
    let prepared = parse_and_preprocess_emg_csv(raw, &synthetic_config(1)).unwrap();
    assert_eq!(prepared.provenance.labels, ["flex", "rest"]);
    assert!(prepared.windows[2].label.is_none());
    assert_eq!(
        prepared
            .provenance
            .require_labeled_for_classification()
            .unwrap_err()
            .code,
        "unlabeled_dataset"
    );
    let mut incomplete = prepared.provenance.clone();
    incomplete
        .preprocessing
        .retain(|step| step.name != "windowing");
    assert!(incomplete.require_labeled_for_classification().is_err());
    let mut erased = prepared.provenance;
    erased.origin = DataOrigin::UserProvided;
    erased.preprocessing.clear();
    assert!(erased.validate().is_err());
    assert!(erased.require_real_data().is_err());
}

#[test]
fn concurrent_registrations_and_retries_preserve_their_exact_receipts() {
    let root = tempfile::tempdir().unwrap();
    let root_dir = root.path().canonicalize().unwrap();
    let blobs = ScientificBlobStore::open(&root_dir.join("blobs"), StoreQuota::default()).unwrap();
    let store = DesktopStore::open(&root_dir.join("workspace/native.db"), None).unwrap();
    store
        .create_project("p", "Concurrent registrations")
        .unwrap();
    let start = std::sync::Barrier::new(2);
    let register = |mut provenance: DatasetProvenance| {
        start.wait();
        let (edition, receipt) = register_emg_dataset_edition(
            &blobs,
            &store,
            "p",
            "synthetic_emg",
            SYNTHETIC_CSV,
            &mut provenance,
        )
        .unwrap();
        assert_eq!(
            register_emg_dataset_edition(
                &blobs,
                &store,
                "p",
                "synthetic_emg",
                SYNTHETIC_CSV,
                &mut provenance
            )
            .unwrap(),
            (edition.clone(), receipt.clone())
        );
        let (_, bytes) = store
            .publication("p", &receipt.name, receipt.version)
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<DatasetProvenance>(&bytes).unwrap(),
            provenance
        );
        edition.version
    };
    let source = parse_and_preprocess_emg_csv(SYNTHETIC_CSV, &synthetic_config(2))
        .unwrap()
        .provenance;
    let mut versions = std::thread::scope(|scope| {
        let a = scope.spawn(|| register(source.clone()));
        let b = scope.spawn(|| register(source.clone()));
        [a.join().unwrap(), b.join().unwrap()]
    });
    versions.sort();
    assert_eq!(versions, [1, 2]);
    assert_eq!(
        store
            .latest_publication("p", "dataset_provenance.json")
            .unwrap()
            .unwrap()
            .0
            .version,
        2
    );
}
