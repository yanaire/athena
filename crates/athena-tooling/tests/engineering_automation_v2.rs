//! Set ATHENA_REQUIRE_LIVE_SCIENCE to require the full isolated solver suite.
#![forbid(unsafe_code)]
use athena_core::{engineering::ExecutionStatus, v040::PermissionGrant};
use athena_tooling::engineering_v2::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet, fs, path::Path, process::Command, sync::OnceLock, time::Duration,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const PROJECT: &str = "lab-a";
fn q(n: f64, u: SiUnit) -> PhysicalQuantity {
    PhysicalQuantity::new(n, u)
}
fn circuit() -> CircuitInput {
    CircuitInput {
        resistance: q(1000., SiUnit::Ohm),
        capacitance: q(1e-6, SiUnit::Farad),
        inductance: None,
        start_frequency: q(1., SiUnit::Hertz),
        stop_frequency: q(100_000., SiUnit::Hertz),
    }
}
fn signal() -> SignalInput {
    SignalInput {
        sampling_rate: q(1000., SiUnit::Hertz),
        duration: q(4., SiUnit::Second),
        amplitude: q(0.001, SiUnit::Volt),
    }
}
fn cad() -> CadInput {
    CadInput {
        dimensions: [
            q(0.04, SiUnit::Meter),
            q(25., SiUnit::Millimeter),
            q(12., SiUnit::Millimeter),
        ],
    }
}
fn ml() -> MlInput {
    MlInput { seed: 42 }
}

fn grant(flow: Workflow) -> PermissionGrant {
    PermissionGrant {
        grant_id: "approved-record-1".into(),
        project_id: PROJECT.into(),
        capability: flow.permission_capability(),
        single_use: false,
        issued_at: "2020-01-01T00:00:00Z".into(),
        expires_at: Some("2099-01-01T00:00:00Z".into()),
        scope_digest: Some(flow.scope_digest(PROJECT).unwrap()),
    }
}

fn setup(flow: Workflow) -> (TempDir, EngineeringV2Runner, PermissionGrant) {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let grant = grant(flow);
    let runner =
        EngineeringV2Runner::new(PROJECT, root.path(), std::slice::from_ref(&grant)).unwrap();
    (root, runner, grant)
}

fn verified(root: &Path, result: &WorkflowResult) {
    assert_eq!(result.receipt.status, ExecutionStatus::Completed);
    assert_eq!(result.verification.status, VerificationStatus::Verified);
    result.receipt.validate().unwrap();
    assert_eq!(result.receipt.exit_code, Some(0));
    assert_eq!(result.receipt.project_id, PROJECT);
    assert!(!result.artifacts.is_empty());
    assert_eq!(result.receipt.output_digests.len(), result.artifacts.len());
    for (a, digest) in result.artifacts.iter().zip(&result.receipt.output_digests) {
        a.validate().unwrap();
        assert_eq!(a.project_id, PROJECT);
        let path = root.join(&a.artifact_id).canonicalize().unwrap();
        assert!(path.starts_with(root));
        let bytes = fs::read(path).unwrap();
        assert_eq!(a.size_bytes, bytes.len() as u64);
        assert_eq!(&a.sha256, digest);
        assert_eq!(a.sha256, format!("{:x}", Sha256::digest(&bytes)));
        if a.media_type == "image/png" {
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
            let mut reader = decoder.read_info().unwrap();
            let mut raster = vec![0; reader.output_buffer_size().unwrap()];
            reader.next_frame(&mut raster).unwrap();
        }
    }
    assert!(result.receipt.provenance.digest.is_some());
}

// Check prerequisites independently so a regression in Athena's inventory still fails.
fn installed(name: &str) -> bool {
    let python = Path::new("/usr/bin/python3");
    match name {
        "ngspice" => ["/usr/bin/ngspice", "/usr/local/bin/ngspice"]
            .iter()
            .any(|p| Path::new(p).is_file()),
        "python3" => python.is_file(),
        _ if python.is_file() => {
            static PACKAGES: OnceLock<BTreeSet<String>> = OnceLock::new();
            PACKAGES.get_or_init(|| {
                let out = Command::new(python).args(["-I", "-c",
                    "import importlib.util, sys; print(*(p for p in sys.argv[1:] if importlib.util.find_spec(p)))",
                    "numpy", "scipy", "matplotlib", "pandas", "sklearn", "sympy"])
                    .output().unwrap();
                assert!(out.status.success(), "system Python package probe failed");
                String::from_utf8(out.stdout).unwrap().split_whitespace().map(str::to_owned).collect()
            }).contains(name)
        }
        _ => false,
    }
}

fn live_solver(flow: Workflow) -> bool {
    let isolation = isolation_status("linux");
    let missing: Vec<_> = flow
        .required_tools()
        .iter()
        .filter(|name| !installed(name))
        .collect();
    if isolation != "unsupported" && missing.is_empty() {
        return true;
    }
    let reason = format!("{}: isolation={isolation}, missing={missing:?}", flow.id());
    assert!(
        std::env::var("ATHENA_REQUIRE_LIVE_SCIENCE").is_err(),
        "{reason}"
    );
    eprintln!("SKIPPED (minimal runner lacks live solver/isolation): {reason}");
    false
}

#[tokio::test]
async fn capability_discovery_reports_real_ubuntu_tools_honestly() {
    let inventory = discover_engineering_capabilities().await;
    println!(
        "capabilities {}",
        serde_json::to_string(&inventory).unwrap()
    );
    assert_eq!(isolation_status("windows"), "unsupported");
    let isolation = isolation_status(std::env::consts::OS);
    let supported = isolation != "unsupported";
    let required = std::env::var("ATHENA_REQUIRE_LIVE_SCIENCE").is_ok();
    let names = [
        "ngspice",
        "python3",
        "numpy",
        "scipy",
        "matplotlib",
        "pandas",
        "sklearn",
        "sympy",
        "freecadcmd",
        "cadquery",
        "gmsh",
    ];
    assert_eq!(inventory.len(), names.len());
    for name in names {
        let row = inventory.iter().find(|c| c.name == name).unwrap();
        assert_eq!(row.isolation_status, isolation);
        assert_eq!(row.available, row.status == InstallationStatus::Available);
        assert_eq!(
            row.available,
            row.version.as_ref().is_some_and(|v| !v.is_empty())
        );
        if let Some(path) = &row.binary_path {
            assert!(path.is_absolute() && path.is_file(), "{row:?}");
        }
        if !supported {
            assert_eq!(row.status, InstallationStatus::Unsupported, "{row:?}");
        }
        if matches!(name, "freecadcmd" | "cadquery" | "gmsh") {
            if row.binary_path.is_none() && supported {
                assert_eq!(row.status, InstallationStatus::NotInstalled);
            }
        } else if required || (supported && installed(name)) {
            assert!(row.available, "{row:?}");
            let path = row.binary_path.as_deref().unwrap();
            if name == "ngspice" {
                assert!(["/usr/bin/ngspice", "/usr/local/bin/ngspice"]
                    .iter()
                    .filter_map(|p| fs::canonicalize(p).ok())
                    .any(|p| p == path));
            } else {
                assert_eq!(path, Path::new("/usr/bin/python3"));
            }
        } else {
            assert!(!row.available, "{row:?}");
        }
        if row.available {
            assert!(row.binary_path.is_some(), "{row:?}");
        }
    }
}

#[tokio::test]
async fn policy_rejects_missing_or_wrong_project_permission_grant() {
    let flow = Workflow::Cad(cad());
    let (root, runner, g) = setup(flow);
    let cancel = CancellationToken::new();
    assert_eq!(
        runner.run(flow, None, &cancel).await.unwrap_err().code,
        "engineering_permission"
    );
    for kind in [
        "foreign",
        "scope",
        "capability",
        "version",
        "readonly",
        "expired",
        "future",
        "malformed",
        "scope_digest",
        "unauthenticated",
    ] {
        let mut altered = g.clone();
        match kind {
            "foreign" => altered.project_id = "other".into(),
            "scope" => altered.capability.scope = "global".into(),
            "capability" => {
                altered.capability.capability_id = Workflow::Circuit(circuit()).id().into()
            }
            "version" => altered.capability.version = "1".into(),
            "readonly" => altered.capability.read_only = true,
            "expired" => altered.expires_at = Some("2020-02-29T00:00:00Z".into()),
            "future" => altered.issued_at = "2098-01-01T00:00:00Z".into(),
            "malformed" => altered.expires_at = Some("2098-02-30T00:00:00Z".into()),
            "scope_digest" => altered.scope_digest = Some("0".repeat(64)),
            _ => altered.grant_id = "forged".into(),
        }
        let trusted = if kind == "unauthenticated" {
            &g
        } else {
            &altered
        };
        let runner =
            EngineeringV2Runner::new(PROJECT, root.path(), std::slice::from_ref(trusted)).unwrap();
        assert_eq!(
            runner
                .run(flow, Some(&altered), &cancel)
                .await
                .unwrap_err()
                .code,
            "engineering_permission",
            "{kind}"
        );
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn unit_validator_rejects_incompatible_and_non_physical_values() {
    assert_eq!(
        q(25., SiUnit::Millimeter)
            .positive_si(SiUnit::Meter)
            .unwrap(),
        0.025
    );
    assert!(q(1., SiUnit::Henry).positive_si(SiUnit::Farad).is_err());
    for v in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, -1., 0.] {
        assert!(q(v, SiUnit::Ohm).positive_si(SiUnit::Ohm).is_err());
    }
    let mut c = circuit();
    c.stop_frequency = c.start_frequency;
    assert!(Workflow::Circuit(c).scope_digest(PROJECT).is_err());
    let bad = serde_json::json!({"seed":42,"command":"extra"});
    assert!(serde_json::from_value::<MlInput>(bad).is_err());
}

#[tokio::test]
async fn scenario_a_real_ngspice_rc_circuit_with_theoretical_verification_and_bode_png() {
    if !live_solver(Workflow::Circuit(circuit())) {
        return;
    }
    let (root, r, g) = setup(Workflow::Circuit(circuit()));
    let result = run_rc_rlc_circuit(&r, circuit(), Some(&g), &CancellationToken::new())
        .await
        .unwrap();
    verified(root.path(), &result);
    let m = &result.verification.metrics;
    assert!((m["measured_cutoff_hz"].as_f64().unwrap() / 159.15494309189535 - 1.).abs() < 0.01);
    assert!(m["max_step_error_v"].as_f64().unwrap() < 0.01);
    assert!(result
        .artifacts
        .iter()
        .any(|a| a.artifact_id.ends_with("/bode.png")));
}

#[tokio::test]
async fn real_rlc_series_resonance_and_step_response() {
    if !live_solver(Workflow::Circuit(circuit())) {
        return;
    }
    let mut input = circuit();
    input.inductance = Some(q(0.01, SiUnit::Henry));
    input.resistance = q(50., SiUnit::Ohm);
    let (root, r, g) = setup(Workflow::Circuit(input));
    let result = run_rc_rlc_circuit(&r, input, Some(&g), &CancellationToken::new())
        .await
        .unwrap();
    verified(root.path(), &result);
    assert!(
        result.verification.metrics["max_gain_error_db"]
            .as_f64()
            .unwrap()
            < 0.2
    );
}

#[tokio::test]
async fn scenario_b_real_scipy_biomedical_signal_filtering_and_features() {
    if !live_solver(Workflow::Biomedical(signal())) {
        return;
    }
    let (root, r, g) = setup(Workflow::Biomedical(signal()));
    let result = run_biomedical_signal_pipeline(&r, signal(), Some(&g), &CancellationToken::new())
        .await
        .unwrap();
    verified(root.path(), &result);
    assert!(result.verification.metrics["snr_gain_db"].as_f64().unwrap() > 10.);
    assert_eq!(result.verification.metrics["samples"], 4000);
}

#[tokio::test]
async fn scenario_c_parametric_stl_reopen_and_cad_mesh_verification() {
    if !live_solver(Workflow::Cad(cad())) {
        return;
    }
    let (root, r, g) = setup(Workflow::Cad(cad()));
    let result = run_parametric_cad_verification(&r, cad(), Some(&g), &CancellationToken::new())
        .await
        .unwrap();
    verified(root.path(), &result);
    let m = &result.verification.metrics;
    assert_eq!(m["volume_mm3"], 12000.);
    assert_eq!(m["bbox_max_mm"], serde_json::json!([40., 25., 12.]));
    assert_eq!(m["sha256"], result.artifacts[0].sha256);
    let freecad = result
        .capabilities
        .iter()
        .find(|c| c.name == "freecadcmd")
        .unwrap();
    if freecad.binary_path.is_none() {
        assert_eq!(freecad.status, InstallationStatus::NotInstalled);
    }
}

#[tokio::test]
async fn scenario_d_real_sklearn_reproducible_ml_with_zero_leakage() {
    if !live_solver(Workflow::MachineLearning(ml())) {
        return;
    }
    let (root, r, g) = setup(Workflow::MachineLearning(ml()));
    let result = run_reproducible_ml_pipeline(&r, ml(), Some(&g), &CancellationToken::new())
        .await
        .unwrap();
    verified(root.path(), &result);
    let m = &result.verification.metrics;
    assert_eq!(m["overlap"], 0);
    assert_eq!(m["identical_runs"], 2);
    assert!(m["accuracy"].as_f64().unwrap() >= 0.85);
}

#[tokio::test]
async fn reproducible_rerun_produces_identical_metrics_and_receipt_hashes() {
    if !live_solver(Workflow::MachineLearning(ml())) {
        return;
    }
    let (root, r, g) = setup(Workflow::MachineLearning(ml()));
    let cancel = CancellationToken::new();
    let a = run_reproducible_ml_pipeline(&r, ml(), Some(&g), &cancel)
        .await
        .unwrap();
    let b = run_reproducible_ml_pipeline(&r, ml(), Some(&g), &cancel)
        .await
        .unwrap();
    verified(root.path(), &a);
    verified(root.path(), &b);
    assert_ne!(a.receipt.invocation_id, b.receipt.invocation_id);
    assert_eq!(a.verification.metrics, b.verification.metrics);
    assert_eq!(a.receipt.output_digests, b.receipt.output_digests);
    assert_eq!(a.receipt.provenance.digest, b.receipt.provenance.digest);
}

#[tokio::test]
async fn cancellation_deadline_and_single_use_do_not_publish_partial_artifacts() {
    let flow = Workflow::MachineLearning(ml());
    let (root, r, g) = setup(flow);
    let cancel = CancellationToken::new();
    // Without a solver the job may finish before a delayed cancellation or deadline.
    let live = live_solver(flow);
    if !live {
        cancel.cancel();
    }
    let (result, ()) = tokio::join!(r.run(flow, Some(&g), &cancel), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let result = result.unwrap();
    assert_eq!(result.receipt.status, ExecutionStatus::Cancelled);
    assert!(result.artifacts.is_empty());
    let mut once = g.clone();
    once.single_use = true;
    let runner = || {
        EngineeringV2Runner::new(PROJECT, root.path(), std::slice::from_ref(&once))
            .unwrap()
            .with_timeout(if live {
                Duration::from_millis(10)
            } else {
                Duration::from_nanos(1)
            })
            .unwrap()
    };
    let fresh = CancellationToken::new();
    let result = runner().run(flow, Some(&once), &fresh).await.unwrap();
    assert_eq!(result.receipt.status, ExecutionStatus::TimedOut);
    assert!(result.artifacts.is_empty());
    assert_eq!(
        runner()
            .run(flow, Some(&once), &fresh)
            .await
            .unwrap_err()
            .code,
        "engineering_permission"
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn project_root_must_be_canonical() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let link = root.path().join("elsewhere");
    std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
    assert!(EngineeringV2Runner::new(PROJECT, &link, &[]).is_err());
    assert!(EngineeringV2Runner::new(PROJECT, Path::new("/"), &[]).is_err());
}
