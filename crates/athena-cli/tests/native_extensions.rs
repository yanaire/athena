use athena_storage::DesktopStore;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn extension(db: &Path, project: &str, subcommand: &str, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_athena-native"))
        .args(["extension", subcommand, "--db"])
        .arg(db)
        .args(["--project", project])
        .args(args)
        .output()
        .unwrap();
    serde_json::from_slice(if output.status.success() {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap_or_else(|_| panic!("CLI output: {:?} {:?}", output.stdout, output.stderr))
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/workspace.db");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("study", "Study").unwrap();
    store.create_project("other", "Other").unwrap();
    (temp, db)
}

fn manifest() -> Value {
    json!({
        "schemaVersion":1, "id":"lab", "name":"Lab", "description":"Lab procedures", "version":"1.0.0",
        "skills":[{"id":"sample","name":"Sample","description":"Inspect pinned inputs","body":"original procedure",
          "version":"1.0.0","roles":["child"],"requiredCapabilities":["read_file"]}]
    })
}

#[test]
fn bundled_catalog_matches_legacy_revisions_and_uses_host_compatibility() {
    let (_temp, db) = fixture();
    let snapshot = extension(&db, "study", "list", &[]);
    assert_eq!(snapshot["revision"], 0);
    assert_eq!(snapshot["skills"].as_array().unwrap().len(), 12);
    assert_eq!(
        snapshot["plugins"][0]["revision"],
        "b1a2794bcd8b85a7efd3528dd87925806ae92fe2c408ecbb4c01d58ba9ad64a8"
    );
    assert!(snapshot["skills"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["enabled"] == true));
    let find = extension(
        &db,
        "study",
        "search",
        &["--query", "품질", "--role", "child"],
    );
    assert_eq!(find[0]["id"], "athena-data-quality");
    assert_eq!(
        find[0]["sha256"],
        "acf499bc6baeba17f59c4fae64f80e9fbfc489b27103ad2b419e0c82d9c44ea2"
    );
    assert_eq!(find[0]["missingCapabilities"], json!([]));
    let limited = extension(
        &db,
        "study",
        "load",
        &["--skill", "athena-reproducible-computation"],
    );
    assert_eq!(limited["status"], "limited");
    assert_eq!(limited["missingCapabilities"], json!(["run_command"]));
    assert!(limited["instructions"]
        .as_str()
        .unwrap()
        .contains("Unavailable capabilities: run_command."));
    assert_eq!(
        extension(
            &db,
            "study",
            "load",
            &["--skill", "athena-plan-and-delegate", "--role", "child"]
        )["code"],
        "skill_role_denied"
    );
    assert_eq!(
        extension(
            &db,
            "study",
            "load",
            &["--skill", "athena-statistical-analysis", "--automatic"]
        )["code"],
        "skill_selection_denied"
    );
}

#[test]
fn approval_is_local_and_pins_survive_version_changes_removal_and_restarts() {
    let (temp, db) = fixture();
    let package = temp.path().join("lab.json");
    let install = |project| {
        extension(
            &db,
            project,
            "install",
            &["--manifest", package.to_str().unwrap()],
        )
    };
    let mut value = manifest();
    fs::write(&package, value.to_string()).unwrap();
    let inserted = install("study");
    assert_eq!(inserted["plugins"][1]["enabled"], false);
    assert_eq!(
        extension(&db, "other", "list", &[])["plugins"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let load = |project, pin: Option<&str>| {
        let mut args = vec!["--skill", "lab/sample", "--role", "child"];
        if let Some(pin) = pin {
            args.extend(["--pin", pin]);
        }
        extension(&db, project, "load", &args)
    };
    assert_eq!(load("study", None)["code"], "skill_not_enabled");
    assert_eq!(
        extension(
            &db,
            "study",
            "enable",
            &["--plugin", "lab", "--expected-revision", "0"]
        )["code"],
        "stale_extension_revision"
    );
    let enabled = extension(
        &db,
        "study",
        "enable",
        &["--plugin", "lab", "--expected-revision", "1"],
    );
    assert_eq!(enabled["plugins"][1]["enabled"], true);
    let pin = extension(&db, "study", "pin", &[]);
    let pin = pin["revision"].as_str().unwrap();
    assert_eq!(load("other", Some(pin))["code"], "extension_pin_not_found");
    assert_eq!(load("study", Some(pin))["status"], "loaded");
    value["skills"][0]["body"] = json!("new procedure");
    fs::write(&package, value.to_string()).unwrap();
    assert_eq!(install("study")["code"], "plugin_version_conflict");
    value["version"] = json!("2.0.0");
    fs::write(&package, value.to_string()).unwrap();
    assert_eq!(install("study")["plugins"][1]["enabled"], false);
    assert_eq!(load("study", None)["code"], "skill_not_enabled");
    let enabled = extension(&db, "study", "enable", &["--plugin", "lab"]);
    assert_eq!(enabled["revision"], 4);
    let disabled = extension(
        &db,
        "study",
        "set-skill",
        &["--skill", "lab/sample", "--enabled", "false"],
    );
    assert_eq!(
        disabled["skills"].as_array().unwrap().last().unwrap()["enabled"],
        false
    );
    assert_eq!(load("study", None)["code"], "skill_not_enabled");
    extension(&db, "study", "remove", &["--plugin", "lab"]);
    assert!(load("study", Some(pin))["instructions"]
        .as_str()
        .unwrap()
        .ends_with("original procedure"));
    assert_eq!(load("study", None)["code"], "skill_not_enabled");
}

#[test]
fn malformed_or_permission_expanding_packages_leave_no_state() {
    let (temp, db) = fixture();
    let path = temp.path().join("invalid.json");
    let rejects = |value: Value, code| {
        fs::write(&path, value.to_string()).unwrap();
        assert_eq!(
            extension(
                &db,
                "study",
                "install",
                &["--manifest", path.to_str().unwrap()]
            )["code"],
            code
        );
    };
    let mut value = manifest();
    value["scripts"] = json!({"install":"any command"});
    rejects(value, "invalid_extension");
    let mut value = manifest();
    value["skills"][0]["path"] = json!("../../secret");
    rejects(value, "invalid_extension");
    let mut value = manifest();
    value["permissions"] = json!(["shell"]);
    rejects(value, "invalid_extension");
    let mut value = manifest();
    value["mcpServers"] = json!([{"url":"https://example.invalid/mcp"}]);
    rejects(value, "extension_mcp_unavailable");
    let mut value = manifest();
    value["skills"][0]["requiredCapabilities"] = json!(["external_mcp.shell"]);
    rejects(value, "unknown_skill_dependency");
    assert_eq!(extension(&db, "study", "list", &[])["revision"], 0);
}
