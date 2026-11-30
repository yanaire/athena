use athena_storage::DesktopStore;
use serde_json::{json, Value};
use std::{
    path::Path,
    process::{Command, Output},
};

const READ: &str = "athena.artifacts.read_file";
const CSV: &str = "athena.analysis.csv_statistics";

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_athena-native"))
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(output: Output, code: &str) {
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap()["code"],
        code
    );
}

fn pin(id: &str) -> String {
    success(
        command()
            .args(["tool", "code-mode", "catalog", "--id", id])
            .output()
            .unwrap(),
    )["hash"]
        .as_str()
        .unwrap()
        .into()
}

fn run(db: &Path, runtime: &Path, script: &str, output: &str) -> Command {
    let mut command = command();
    command
        .args(["tool", "code-mode", "run", "--db"])
        .arg(db)
        .args(["--project", "p", "--runtime-dir"])
        .arg(runtime)
        .args(["--script", script, "--output", output]);
    command
}

fn storage() -> (tempfile::TempDir, std::path::PathBuf, DesktopStore) {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("p", "Project").unwrap();
    store.create_project("q", "Other").unwrap();
    (directory, db, store)
}

#[test]
fn discovers_exact_pins_and_rejects_unapproved_or_stale_requests_before_runtime() {
    let (directory, db, store) = storage();
    let runtime = directory.path().join("intentionally-missing");
    let csv = pin(CSV);
    let available = success(
        command()
            .args(["tool", "code-mode", "catalog", "--query", "csv"])
            .output()
            .unwrap(),
    );
    assert_eq!(available["tools"].as_array().unwrap().len(), 1);
    assert_eq!(available["tools"][0]["hash"], csv);
    failure(
        run(&db, &runtime, "source.mjs@1", "result.json")
            .args(["--tool", &csv])
            .output()
            .unwrap(),
        "code_mode_approval_required",
    );
    failure(
        run(&db, &runtime, "source.mjs@1", "result.json")
            .args(["--tool", "invalid", "--approve"])
            .output()
            .unwrap(),
        "code_mode_stale_contract",
    );
    assert!(store
        .publications_page("p", None)
        .unwrap()
        .editions
        .is_empty());
}

#[test]
#[ignore = "requires the staged Wasmtime/QuickJS helper built with Code Mode"]
fn guest_composes_scoped_reads_and_calculations_and_enforces_limits() {
    let runtime = std::env::var_os("ATHENA_TEST_ANALYSIS_RUNTIME")
        .map(std::path::PathBuf::from)
        .unwrap();
    let (_directory, db, store) = storage();
    let csv = pin(CSV);
    let read = pin(READ);
    let source = br#"
const input = await call({...tools["athena.artifacts.read_file"],args:inputs[0]});
const scaled = input.text.trim().split("\n").slice(1).map(x => Number(x)*2);
const stats = await call({...tools["athena.analysis.csv_statistics"],args:{csv:"voltage\n"+scaled.join("\n"),column:"voltage"}});
return {mean:stats.statistics[0].mean,rows:stats.rowCount,sourceSha256:input.receipt.sha256};
"#;
    let script = store
        .publish("p", "compose.mjs", "text/plain", None, source)
        .unwrap();
    let granted = store
        .publish("p", "measures.csv", "text/csv", None, b"voltage\n2\n4\n6\n")
        .unwrap();
    let foreign = store
        .publish("q", "foreign.csv", "text/csv", None, b"voltage\n999\n")
        .unwrap();
    let result = success(
        run(&db, &runtime, "compose.mjs@1", "composed.json")
            .args([
                "--tool",
                &read,
                "--tool",
                &csv,
                "--grant-edition",
                "measures.csv@1",
                "--approve",
            ])
            .output()
            .unwrap(),
    );
    let execution = &result["result"]["execution"];
    assert_eq!(
        execution["value"],
        json!({"mean":8,"rows":3,"sourceSha256":granted.sha256})
    );
    assert_eq!(execution["sourceSha256"], script.sha256);
    assert_eq!(execution["guestSha256"].as_str().unwrap().len(), 64);
    let calls = execution["calls"].as_array().unwrap();
    assert_eq!(
        [
            calls[0]["id"].as_str().unwrap(),
            calls[1]["id"].as_str().unwrap()
        ],
        [READ, CSV]
    );
    assert_eq!(calls.len(), 2);
    assert!(calls
        .iter()
        .all(|call| call["resultSha256"].as_str().unwrap().len() == 64
            && call["argumentsSha256"].as_str().unwrap().len() == 64));
    let (receipt, bytes) = store.publication("p", "composed.json", 1).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        result["result"]
    );
    assert_eq!(result["receipt"]["sha256"], receipt.sha256);
    assert!(store.publication("q", "composed.json", 1).is_err());

    let borrowed = format!(
        "return await call({{...tools['{READ}'],args:{{edition:'foreign.csv@1',sha256:'{}'}}}});",
        foreign.sha256
    );
    store
        .publish("p", "borrowed.mjs", "text/plain", None, borrowed.as_bytes())
        .unwrap();
    failure(
        run(&db, &runtime, "borrowed.mjs@1", "denied.json")
            .args([
                "--tool",
                &read,
                "--grant-edition",
                "measures.csv@1",
                "--approve",
            ])
            .output()
            .unwrap(),
        "code_mode_edition_denied",
    );
    assert!(store.publication("p", "denied.json", 1).is_err());
    failure(
        run(&db, &runtime, "compose.mjs@1", "foreign.json")
            .args([
                "--tool",
                &read,
                "--tool",
                &csv,
                "--grant-edition",
                "foreign.csv@1",
                "--approve",
            ])
            .output()
            .unwrap(),
        "publication_not_found",
    );
    assert!(store.publication("p", "foreign.json", 1).is_err());
    let excessive = format!("for (let n=0;n<9;n++) await call({{...tools['{CSV}'],args:{{csv:'x\\n1\\n'}}}}); return {{}};");
    store
        .publish("p", "calls.mjs", "text/plain", None, excessive.as_bytes())
        .unwrap();
    failure(
        run(&db, &runtime, "calls.mjs@1", "limited.json")
            .args(["--tool", &csv, "--approve"])
            .output()
            .unwrap(),
        "code_mode_call_limit",
    );
    assert!(store.publication("p", "limited.json", 1).is_err());
    store
        .publish("p", "cycle.mjs", "text/plain", None, b"while(true) {}")
        .unwrap();
    failure(
        run(&db, &runtime, "cycle.mjs@1", "timeout.json")
            .args(["--tool", &csv, "--timeout-ms", "50", "--approve"])
            .output()
            .unwrap(),
        "tool_timeout",
    );
    assert!(store.publication("p", "timeout.json", 1).is_err());

    store
        .publish(
            "p",
            "oversized.mjs",
            "text/plain",
            None,
            b"return 'x'.repeat(33000);",
        )
        .unwrap();
    failure(
        run(&db, &runtime, "oversized.mjs@1", "oversized.json")
            .args(["--tool", &csv, "--approve"])
            .output()
            .unwrap(),
        "code_mode_output_limit",
    );
    assert!(store.publication("p", "oversized.json", 1).is_err());
}
