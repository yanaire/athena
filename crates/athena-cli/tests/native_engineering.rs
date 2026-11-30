use athena_storage::DesktopStore;
use serde_json::Value;
use std::{path::Path, process::Command};

fn engineering(db: &Path, project: &str, command: &str) -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_athena-native"));
    cli.args(["engineering", command, "--db"])
        .arg(db)
        .args(["--project", project]);
    cli
}

fn matlab(db: &Path, project: &str, frequency: &str) -> Command {
    let mut cli = engineering(db, project, "matlab-rc-low-pass");
    cli.args([
        "--resistance-ohms",
        "1000",
        "--capacitance-farads",
        "1e-6",
        "--frequency-hz",
        frequency,
    ]);
    cli
}

fn setup() -> (tempfile::TempDir, std::path::PathBuf, DesktopStore) {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("private/engineering.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("fixture", "Fixture").unwrap();
    store.create_project("other", "Other").unwrap();
    (root, db, store)
}

#[test]
fn processes_require_operator_approval_and_invalid_inputs_publish_nothing() {
    let (_root, db, store) = setup();
    for (project, frequency, approve, code) in [
        ("other", "100", false, "process_approval_required"),
        ("fixture", "1e99", true, "invalid_rc_parameters"),
        ("missing", "100", true, "project_not_found"),
    ] {
        let mut cli = matlab(&db, project, frequency);
        if approve {
            cli.arg("--approve-local-process");
        }
        let result = cli.output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stderr).unwrap()["code"],
            code
        );
    }
    for project in ["fixture", "other"] {
        assert!(store
            .publications_page(project, None)
            .unwrap()
            .editions
            .is_empty());
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires explicit approval and a usable offline MATLAB R2026a license"]
fn local_matlab_publications_are_verified_and_project_scoped() {
    let (_root, db, store) = setup();
    let output = matlab(&db, "fixture", "159.15494309189535")
        .arg("--approve-local-process")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let measurement = &result["result"]["measurement"];
    assert_eq!(measurement["release"], "2026a");
    assert_eq!(measurement["points"], 41);
    assert!(
        (measurement["gainVoltsPerVolt"].as_f64().unwrap() - std::f64::consts::FRAC_1_SQRT_2).abs()
            < 1e-9
    );
    assert!((measurement["phaseDegrees"].as_f64().unwrap() + 45.0).abs() < 1e-8);
    for (kind, media_type) in [("curve", "text/csv"), ("figure", "image/png")] {
        let name = result["artifacts"][kind]["name"].as_str().unwrap();
        let (receipt, bytes) = store.publication("fixture", name, 1).unwrap();
        assert_eq!(receipt.media_type, media_type);
        assert_eq!(
            result["result"]["artifacts"][kind]["sha256"],
            receipt.sha256
        );
        assert!(store.publication("other", name, 1).is_err());
        if kind == "curve" {
            assert_eq!(std::str::from_utf8(&bytes).unwrap().lines().count(), 42);
        } else {
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }
    let run = result["result"]["runId"].as_str().unwrap();
    let receipt = engineering(&db, "fixture", "receipt")
        .args(["--run", run])
        .output()
        .unwrap();
    assert!(
        receipt.status.success(),
        "{}",
        String::from_utf8_lossy(&receipt.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&receipt.stdout).unwrap(),
        result
    );
}
