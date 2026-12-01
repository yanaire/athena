use serde_json::Value;
use std::process::{Command, Output};

const SYNTHETIC_KEY_NAME: &str = "ATHENA_TEST_OPENAI_RESPONSES";
const SYNTHETIC_KEY: &str = "synthetic-responses-key";

fn cli() -> Command {
    let mut child = Command::new(env!("CARGO_BIN_EXE_athena-native"));
    child
        .env_remove(SYNTHETIC_KEY_NAME)
        .args(["--provider", "openai-responses"]);
    child
}

fn denied(result: Output, code: &str) {
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let message: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(message["code"], code);
    assert!(!String::from_utf8_lossy(&result.stderr).contains(SYNTHETIC_KEY));
}

#[test]
fn responses_capabilities_are_local_and_require_an_explicit_env_key() {
    let args = ["capabilities", "--model", "synthetic-model"];
    denied(
        cli()
            .env("OPENAI_API_KEY", SYNTHETIC_KEY)
            .args(args)
            .output()
            .unwrap(),
        "invalid_credentials",
    );
    denied(
        cli()
            .args(["--api-key-env", SYNTHETIC_KEY_NAME])
            .args(args)
            .output()
            .unwrap(),
        "invalid_credentials",
    );
    denied(
        cli()
            .env(SYNTHETIC_KEY_NAME, "invalid bearer whitespace")
            .args(["--api-key-env", SYNTHETIC_KEY_NAME])
            .args(args)
            .output()
            .unwrap(),
        "invalid_credentials",
    );
    let result = cli()
        .env(SYNTHETIC_KEY_NAME, SYNTHETIC_KEY)
        .args(["--api-key-env", SYNTHETIC_KEY_NAME])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let info: Value = serde_json::from_slice(&result.stdout).unwrap();
    for feature in ["tools", "streaming", "token_usage", "multi_turn"] {
        assert_eq!(info[feature], true);
    }
    assert_eq!(info["model"], "synthetic-model");
    assert_eq!(info["model_capabilities_verified"], false);
    assert!(!String::from_utf8_lossy(&result.stdout).contains(SYNTHETIC_KEY));
}

#[test]
fn responses_run_rejects_origins_before_creating_any_journal() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private").join("athena.sqlite");
    for extra in [
        ["--endpoint", "http://127.0.0.1:9/"],
        ["--endpoint", "https://api.openai.com/v1/"],
        ["--api-key-origin", "https://api.openai.com"],
    ] {
        denied(
            cli()
                .env(SYNTHETIC_KEY_NAME, SYNTHETIC_KEY)
                .args(["--api-key-env", SYNTHETIC_KEY_NAME])
                .args(extra)
                .args([
                    "run",
                    "--session",
                    "fixture",
                    "--model",
                    "synthetic-model",
                    "--prompt",
                    "fixture",
                    "--db",
                ])
                .arg(&db)
                .output()
                .unwrap(),
            "invalid_endpoint",
        );
        assert!(!db.exists());
    }
}
