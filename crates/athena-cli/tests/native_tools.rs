use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use athena_storage::DesktopStore;
use serde_json::{json, Value};

fn native() -> Command {
    Command::new(env!("CARGO_BIN_EXE_athena-native"))
}

fn tool(db: &Path, project: &str, subcommand: &str) -> Command {
    let mut command = native();
    command
        .args(["tool", subcommand, "--db"])
        .arg(db)
        .args(["--project", project]);
    command
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn error(output: Output) -> String {
    assert!(!output.status.success());
    serde_json::from_slice::<Value>(&output.stderr).unwrap()["code"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn mcp_worker_reads_a_scoped_edition_and_publishes_validated_csv_output() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/study.db");
    let store = DesktopStore::open(&db, None).unwrap();
    store
        .create_project("measurements", "Measurements")
        .unwrap();
    store.create_project("other", "Other").unwrap();
    let input = temp.path().join("input.csv");
    fs::write(
        &input,
        "condition,voltage\ncontrol,2\ntrial,4\nmissing,\ninvalid,text\n",
    )
    .unwrap();

    let catalog = success(native().args(["tool", "catalog"]).output().unwrap());
    assert_eq!(catalog["mcp"][0]["protocol"], "2025-06-18");
    assert_eq!(catalog["mcp"][0]["tool"]["name"], "calculate_csv");
    let pin = catalog["read"][0]["hash"].as_str().unwrap();

    let input_receipt = success(
        tool(&db, "measurements", "import")
            .arg("--file")
            .arg(&input)
            .args(["--name", "granted.csv", "--format", "csv"])
            .output()
            .unwrap(),
    );
    let input_sha = input_receipt["sha256"].as_str().unwrap();
    fs::write(&input, "mutation,after grant\n9,9\n").unwrap();
    let output = success(
        tool(&db, "measurements", "csv")
            .args(["--edition", "granted.csv@1", "--column", "voltage"])
            .output()
            .unwrap(),
    );
    assert_eq!(output["input"], input_receipt);
    assert_eq!(output["worker"]["sha256"], output["output"]["sha256"]);
    assert_eq!(output["worker"]["rowCount"], 4);
    let (_, bytes) = store
        .publication("measurements", "statistics.json", 1)
        .unwrap();
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["rowCount"], 4);
    assert_eq!(
        summary["statistics"][0],
        json!({
            "column":"voltage","count":2,"missing":1,"nonNumeric":1,"min":2.0,"max":4.0,"mean":3.0
        })
    );
    assert_eq!(
        error(
            tool(&db, "other", "csv")
                .args(["--edition", "granted.csv@1"])
                .output()
                .unwrap()
        ),
        "publication_not_found"
    );
    assert_eq!(
        error(
            tool(&db, "measurements", "csv")
                .args(["--edition", "granted.csv@1", "--column", "absent"])
                .output()
                .unwrap()
        ),
        "invalid_csv"
    );
    assert!(store
        .publication("measurements", "statistics.json", 2)
        .is_err());

    assert_eq!(
        error(
            tool(&db, "measurements", "read")
                .args([
                    "--edition",
                    "granted.csv@1",
                    "--contract",
                    "old",
                    "--sha256",
                    input_sha
                ])
                .output()
                .unwrap()
        ),
        "stale_contract"
    );
    let read = success(
        tool(&db, "measurements", "read")
            .args([
                "--edition",
                "granted.csv@1",
                "--contract",
                pin,
                "--sha256",
                input_sha,
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(read["receipt"], input_receipt);
    assert!(read["text"].as_str().unwrap().contains("control,2"));
}

#[test]
#[ignore = "requires the shipped staged Python and QuickJS Wasmtime runtime"]
fn wasm_guests_run_with_pinned_files_and_publish_only_the_declared_output() {
    let runtime = std::env::var_os("ATHENA_TEST_ANALYSIS_RUNTIME")
        .expect("Set ATHENA_TEST_ANALYSIS_RUNTIME to the prepared analysis runtime directory.");
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/study.db");
    let store = DesktopStore::open(&db, None).unwrap();
    store
        .create_project("measurements", "Measurements")
        .unwrap();
    store
        .publish("measurements", "input.txt", "text/plain", None, b"2,4,6")
        .unwrap();
    let python = br#"
import json
from pathlib import Path
try:
    Path('/outputs/undeclared.txt').write_text('unexpected')
except OSError:
    pass
else:
    raise RuntimeError('undeclared output reached the filesystem')
values = [float(value) for value in Path('input.txt').read_text().split(',')]
Path('/outputs/python.json').write_text(json.dumps({'mean': sum(values) / len(values)}))
"#;
    let javascript = br#"
import * as std from 'qjs:std';
if (std.open('/outputs/undeclared.txt', 'w')) throw Error('unexpected capability');
const samples = std.loadFile('input.txt').split(',').map(Number);
const f = std.open('/outputs/quickjs.json', 'w');
f.puts(JSON.stringify({mean: samples.reduce((x, y) => x + y, 0) / samples.length}));
f.close();
"#;
    for (language, script, program, output) in [
        ("python", "mean.py", python.as_slice(), "python.json"),
        ("quickjs", "mean.mjs", javascript.as_slice(), "quickjs.json"),
    ] {
        store
            .publish("measurements", script, "text/plain", None, program)
            .unwrap();
        let receipt = success(
            tool(&db, "measurements", "analyze")
                .arg("--runtime-dir")
                .arg(&runtime)
                .args([
                    "--language",
                    language,
                    "--script",
                    &format!("{script}@1"),
                    "--input",
                    "input.txt@1",
                    "--output",
                    output,
                    "--format",
                    "json",
                    "--timeout-ms",
                    "10000",
                ])
                .output()
                .unwrap(),
        );
        assert_eq!(receipt["worker"]["sha256"], receipt["output"]["sha256"]);
        assert_eq!(receipt["inputs"][0]["name"], "input.txt");
        let (_, bytes) = store.publication("measurements", output, 1).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["mean"],
            4.0
        );
    }
    store
        .publish(
            "measurements",
            "loop.mjs",
            "text/plain",
            None,
            b"for (;;) {}",
        )
        .unwrap();
    assert_eq!(
        error(
            tool(&db, "measurements", "analyze")
                .arg("--runtime-dir")
                .arg(&runtime)
                .args([
                    "--language",
                    "quickjs",
                    "--script",
                    "loop.mjs@1",
                    "--output",
                    "timed-out.json",
                    "--format",
                    "json",
                    "--timeout-ms",
                    "20",
                ])
                .output()
                .unwrap()
        ),
        "tool_timeout"
    );
    assert!(store
        .publication("measurements", "timed-out.json", 1)
        .is_err());
}
