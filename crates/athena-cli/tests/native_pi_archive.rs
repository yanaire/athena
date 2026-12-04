use athena_storage::{BotDispatch, BotDraft, BotRole, DesktopStore, Store};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn invoke(db: &Path, project: &str, action: &str, flags: &[&str], input: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_athena-native"))
        .args(["migration", action, "--db"])
        .arg(db)
        .args(["--project", project])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn output(result: Output) -> Value {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn denied(result: Output, code: &str) {
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stderr).unwrap()["code"],
        code
    );
}

fn tree() -> String {
    let timestamp = "2026-01-01T00:00:00.000Z";
    let entry = |id: &str, parent: Value, message: Value| json!({"type":"message", "id":id, "parentId":parent, "timestamp":timestamp,"message":message});
    let rows = [
        json!({"type":"session","version":3,"id":"fixture-tree","cwd":"/fictional/hidden-folder","timestamp":timestamp,
            "credential":"synthetic-header-only"}),
        entry(
            "root",
            Value::Null,
            json!({"role":"user","content":[{"type":"text","text":"Shared question"},
            {"type":"image","data":"synthetic-image-data"}]}),
        ),
        entry(
            "a1",
            json!("root"),
            json!({"role":"assistant","accessToken":"synthetic-metadata-only","content":[
                {"type":"text","text":"Shared answer <thi"},
                {"type":"thinking","thinking":"synthetic-structured-thinking"},
                {"type":"text","text":"nk>synthetic-tag-thinking</think>"},
                {"type":"text","channel":"analysis","text":"synthetic-private-channel"},
                {"type":"toolCall","name":"write","arguments":{"contents":"synthetic-tool-command"}},
            ]}),
        ),
        entry(
            "tool",
            json!("a1"),
            json!({"role":"toolResult","content":[{"type":"text","text":"synthetic-tool-output"}]}),
        ),
        entry(
            "left",
            json!("tool"),
            json!({"role":"assistant","content":[{"type":"text","text":"Left answer"}]}),
        ),
        entry(
            "right",
            json!("a1"),
            json!({"role":"user","content":"Right question. Authorization: Basic abcdefgASyntheticFixture. password='synthetic-password' URL https://user:synthetic-url-password@example.test/?accessToken=synthetic-query-secret&mode=read"}),
        ),
        entry(
            "right-answer",
            json!("right"),
            json!({"role":"assistant","content":"Right answer. sk-synthetic-archive-only-20261130"}),
        ),
    ];
    rows.iter().map(|row| row.to_string() + "\n").collect()
}

#[test]
fn opt_in_projection_replays_two_read_only_branches_and_keeps_private_backup_intact() {
    let temp = tempfile::tempdir().unwrap();
    let private = temp.path().join("private");
    let db = private.join("native.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("p", "Project").unwrap();
    store.create_project("q", "Other").unwrap();
    store
        .create_session("q", "active", "Unrelated conversation")
        .unwrap();

    let tree = tree();
    // Fixture is public test data. The digest pins exact JSONL serialization.
    let sha = format!("{:x}", Sha256::digest(tree.as_bytes()));
    let receipt = output(invoke(
        &db,
        "p",
        "import-pi-tree",
        &["--sha256", &sha],
        Some(&tree),
    ));
    assert_eq!(receipt["leaves"], 2);

    let opts = ["--source-session-id", "fixture-tree", "--sha256", &sha];
    denied(
        invoke(&db, "p", "import-pi-archive", &opts, None),
        "pi_archive_approval_required",
    );
    let approve = [opts.as_slice(), &["--approve"]].concat();
    denied(
        invoke(&db, "q", "import-pi-archive", &approve, None),
        "pi_tree_missing",
    );
    let imported = output(invoke(&db, "p", "import-pi-archive", &approve, None));
    assert_eq!(
        imported,
        output(invoke(&db, "p", "import-pi-archive", &approve, None))
    );
    assert_eq!(imported["sourceSha256"], sha);
    assert_eq!(
        store.selection().unwrap().selected_session_id.as_deref(),
        Some("active")
    );
    let branches = imported["branches"].as_array().unwrap();
    assert_eq!(branches.len(), 2);
    let id = |n: usize| branches[n]["sessionId"].as_str().unwrap();
    assert_ne!(id(0), id(1));

    let read = |i, extra: &[&str]| {
        let flags = [&["--session-id", id(i)][..], extra].concat();
        output(invoke(&db, "p", "read-pi-archive", &flags, None))
    };
    let left = read(0, &[]);
    let right = read(1, &[]);
    assert!(left["readOnly"] == true && right["readOnly"] == true);
    let texts = |page: &Value| -> Vec<String> {
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                assert!(entry.get("runId").is_none() && entry.get("taskId").is_none());
                assert_eq!(entry["timestamp"], "2026-01-01T00:00:00.000Z");
                assert!(matches!(entry["role"].as_str(), Some("user" | "assistant")));
                entry["text"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    assert_eq!(
        texts(&left),
        ["Shared question", "Shared answer ", "Left answer"]
    );
    assert_eq!(texts(&right),[
        "Shared question","Shared answer ",
        "Right question. Authorization: Basic [redacted credential]. password=[redacted credential] URL https://[redacted credential]@example.test/?accessToken=[redacted credential]&mode=read",
        "Right answer. [redacted credential]",
    ]);
    let inline = serde_json::to_string(&json!([left, right])).unwrap();
    assert!(!inline.contains("synthetic-") && !inline.contains("hidden-folder"));
    let first = read(0, &["--limit", "1"]);
    let tail = read(0, &["--after", "1"]);
    assert_eq!(first["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        tail["entries"].as_array().unwrap().len() + 1,
        first["highWater"].as_u64().unwrap() as usize
    );
    denied(
        invoke(&db, "q", "read-pi-archive", &["--session-id", id(0)], None),
        "session_not_found",
    );

    let archive = id(0);
    let raw = Store::open_existing(&db).unwrap();
    assert_eq!(
        raw.last_seq(archive).unwrap_err().code,
        "pi_archive_scope_required"
    );
    assert_eq!(
        raw.replay(archive, 0).unwrap_err().code,
        "pi_archive_scope_required"
    );
    assert_eq!(
        raw.begin_run(archive, "run", "blocked user message")
            .unwrap_err()
            .code,
        "pi_archive_read_only"
    );
    assert_eq!(
        store.session_model("p", archive).unwrap_err().code,
        "pi_archive_read_only"
    );
    store
        .create_bot(
            "p",
            "worker",
            BotDraft {
                name: "Worker",
                role: BotRole::Worker,
                instructions: "",
                enabled: true,
            },
        )
        .unwrap();
    assert_eq!(
        store
            .dispatch_bot(BotDispatch {
                project: "p",
                session: archive,
                bot: "worker",
                task: "blocked",
                body: "blocked",
                source_run: None
            })
            .unwrap_err()
            .code,
        "pi_archive_read_only"
    );
    assert!(store.journal().history(archive).unwrap().is_empty());
    let scope = store.select_session("p", archive).unwrap();
    assert_eq!(scope.selected_session_id.as_deref(), Some(archive));
    assert_eq!(scope.sessions.len(), 2);
    assert_eq!(
        store
            .rename_session("p", archive, "Changed archive")
            .unwrap_err()
            .code,
        "pi_archive_read_only"
    );
    assert_eq!(
        store.journal().replay(archive, 0).unwrap_err().code,
        "pi_archive_scope_required"
    );
    let shared = DesktopStore::open_existing(&db).unwrap();
    shared.select_project("q").unwrap();
    assert_eq!(
        shared
            .journal()
            .replay_page(archive, 0, 1)
            .unwrap_err()
            .code,
        "pi_archive_scope_required"
    );
    assert_eq!(
        shared.journal().last_seq(archive).unwrap_err().code,
        "pi_archive_scope_required"
    );
    assert_eq!(
        shared
            .replay_pi_archive("q", archive, 0, None, 128)
            .unwrap_err()
            .code,
        "session_not_found"
    );
    let archive_page = shared
        .replay_pi_archive("p", archive, 0, None, 128)
        .unwrap()
        .unwrap();
    assert_eq!(
        archive_page.entries.len(),
        first["highWater"].as_u64().unwrap() as usize
    );
    assert_eq!(
        shared
            .replay_pi_archive("p", archive, archive_page.high_water + 1, None, 128)
            .unwrap_err()
            .code,
        "invalid_cursor"
    );
    let saved = private.join("verified-source.jsonl");
    output(invoke(
        &db,
        "p",
        "restore-pi-tree",
        &[
            "--session-id",
            "fixture-tree",
            "--sha256",
            &sha,
            "--destination",
            saved.to_str().unwrap(),
        ],
        None,
    ));
    assert_eq!(std::fs::read_to_string(saved).unwrap(), tree);
}

#[test]
fn preserves_unanswered_and_unsuccessful_history_without_inventing_runs() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private").join("native.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("p", "Project").unwrap();
    let source = r#"{"type":"session","version":3,"id":"statuses","cwd":"/fictional","timestamp":"2026-01-01T00:00:00.000Z"}
{"type":"message","id":"unanswered","parentId":null,"timestamp":"2026-01-01T00:01:00.000Z","message":{"role":"user","content":"Still waiting."}}
{"type":"message","id":"question","parentId":null,"timestamp":"2026-01-01T00:02:00.000Z","message":{"role":"user","content":"A question."}}
{"type":"message","id":"error","parentId":"question","timestamp":"2026-01-01T00:03:00.000Z","message":{"role":"assistant","content":"A partial response.","stopReason":"error","errorMessage":"SYNTHETIC_ERROR_AUTH_DATA"}}
{"type":"message","id":"aborted","parentId":"question","timestamp":"2026-01-01T00:04:00.000Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"SYNTHETIC_ABORTED_PRIVATE_TEXT"}],"stopReason":"aborted"}}
"#;
    let sha = format!("{:x}", Sha256::digest(source.as_bytes()));
    output(invoke(
        &db,
        "p",
        "import-pi-tree",
        &["--sha256", &sha],
        Some(source),
    ));
    let imported = output(invoke(
        &db,
        "p",
        "import-pi-archive",
        &[
            "--source-session-id",
            "statuses",
            "--sha256",
            &sha,
            "--approve",
        ],
        None,
    ));
    let page = |branch: usize| {
        let session = imported["branches"][branch]["sessionId"].as_str().unwrap();
        output(invoke(
            &db,
            "p",
            "read-pi-archive",
            &["--session-id", session],
            None,
        ))
    };
    let unanswered = page(0);
    assert_eq!(unanswered["highWater"], 1);
    assert_eq!(unanswered["entries"][0]["role"], "user");
    assert_eq!(unanswered["entries"][0]["stopReason"], Value::Null);
    let error = page(1);
    assert_eq!(error["entries"][1]["stopReason"], "error");
    assert_eq!(error["entries"][1]["text"], "A partial response.");
    let aborted = page(2);
    assert_eq!(aborted["entries"][1]["stopReason"], "aborted");
    assert_eq!(aborted["entries"][1]["text"], "");
    assert_eq!(
        aborted["entries"][1]["timestamp"],
        "2026-01-01T00:04:00.000Z"
    );
    assert!(!json!([unanswered, error, aborted])
        .to_string()
        .contains("SYNTHETIC"));
}

#[test]
fn approved_complete_text_branch_can_continue_or_undo_without_reviving_side_effects() {
    use athena_core::{Message, Role};
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/native.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("p", "First").unwrap();
    store.create_project("q", "Second").unwrap();
    let when = "2026-01-01T00:00:00.000Z";
    let user = "Our control sample is cobalt.";
    let answer = "The control sample is cobalt.";
    let rows = [
        json!({"type":"session","version":3,"id":"original","cwd":"/private-fixture","timestamp":when}),
        json!({"type":"model_change","id":"model","parentId":null,"provider":"old","modelId":"old","timestamp":when}),
        json!({"type":"message","id":"a","parentId":"model","timestamp":when,"message":{"role":"user","content":[{"type":"text","text":user}],"timestamp":1}}),
        json!({"type":"message","id":"good","parentId":"a","timestamp":when,"message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":answer}],"model":"old","api":"old","timestamp":2}}),
        json!({"type":"message","id":"tool","parentId":"a","timestamp":when,"message":{"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","name":"legacy","arguments":{}}]}}),
        json!({"type":"message","id":"image","parentId":"a","timestamp":when,"message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"image"},{"type":"image","data":"fixture"}]}}),
        json!({"type":"message","id":"auth","parentId":"a","timestamp":when,"message":{"role":"assistant","stopReason":"stop","content":"password=synthetic-secret-value"}}),
        json!({"type":"message","id":"hidden","parentId":"a","timestamp":when,"message":{"role":"assistant","stopReason":"stop","content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"answer"}]}}),
        json!({"type":"message","id":"pending","parentId":"a","timestamp":when,"message":{"role":"assistant","stopReason":"aborted","content":"unfinished"}}),
    ];
    let original = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let sha = format!("{:x}", Sha256::digest(original.as_bytes()));
    output(invoke(
        &db,
        "p",
        "import-pi-tree",
        &["--sha256", &sha],
        Some(&original),
    ));
    let mapping = output(invoke(
        &db,
        "p",
        "import-pi-archive",
        &[
            "--source-session-id",
            "original",
            "--sha256",
            &sha,
            "--approve",
        ],
        None,
    ));
    let choices = mapping["continuationEligibility"].as_array().unwrap();
    assert_eq!(mapping["project"], "p");
    assert_eq!(choices.len(), 6);
    let good = choices.iter().find(|b| b["supported"] == true).unwrap()["archiveSession"]
        .as_str()
        .unwrap();
    for blocked in choices.iter().filter(|b| b["supported"] == false) {
        assert!(blocked["unsupportedEntries"].as_u64().unwrap() > 0);
        denied(
            invoke(
                &db,
                "p",
                "continue-pi-archive",
                &[
                    "--session-id",
                    blocked["archiveSession"].as_str().unwrap(),
                    "--sha256",
                    &sha,
                    "--approve",
                ],
                None,
            ),
            "pi_continuation_unsupported",
        );
    }
    let opts = ["--session-id", good, "--sha256", &sha];
    denied(
        invoke(&db, "p", "continue-pi-archive", &opts, None),
        "pi_continuation_approval_required",
    );
    let approve = [opts.as_slice(), &["--approve"]].concat();
    denied(
        invoke(&db, "q", "continue-pi-archive", &approve, None),
        "session_not_found",
    );
    denied(
        invoke(
            &db,
            "p",
            "continue-pi-archive",
            &[
                "--session-id",
                good,
                "--sha256",
                &"0".repeat(64),
                "--approve",
            ],
            None,
        ),
        "pi_archive_not_found",
    );
    let receipt = output(invoke(&db, "p", "continue-pi-archive", &approve, None));
    let fork = receipt["session"].as_str().unwrap();
    assert_ne!(good, fork);
    assert_eq!(receipt["messages"], 2);
    assert_eq!(
        receipt,
        output(invoke(&db, "p", "continue-pi-archive", &approve, None))
    );
    let scope = ["--session-id", fork, "--sha256", &sha, "--approve"];
    let journal = store.journal();
    assert_eq!(journal.last_seq(fork).unwrap(), 0);
    assert!(journal
        .bot_history_bounded(fork, "worker", 8192)
        .unwrap()
        .is_empty());
    assert_eq!(
        journal.history_bounded(fork, 1).unwrap_err().code,
        "context_limit"
    );
    output(invoke(&db, "p", "undo-pi-continuation", &scope, None));
    assert!(store.require_session("p", fork).is_err());
    assert_eq!(
        store
            .read_pi_archive("p", good, 0, 8)
            .unwrap()
            .entries
            .len(),
        2
    );
    assert_eq!(
        receipt,
        output(invoke(&db, "p", "continue-pi-archive", &approve, None))
    );
    drop(store);
    let reopened = DesktopStore::open_existing(&db).unwrap();
    let journal = reopened.journal();
    journal
        .begin_run(fork, "new", "What was the control?")
        .unwrap();
    assert_eq!(
        journal.history(fork).unwrap(),
        [
            Message::text(Role::User, user),
            Message::text(Role::Assistant, answer),
            Message::text(Role::User, "What was the control?")
        ]
    );
    journal
        .complete(
            fork,
            "new",
            &[Message::text(Role::Assistant, "Cobalt.")],
            &json!({}),
        )
        .unwrap();
    assert_eq!(journal.replay(fork, 0).unwrap().len(), 2);
    denied(
        invoke(&db, "p", "undo-pi-continuation", &scope, None),
        "pi_continuation_in_use",
    );
    assert_eq!(
        receipt,
        output(invoke(&db, "p", "continue-pi-archive", &approve, None))
    );
    assert_eq!(journal.history(fork).unwrap().len(), 4);
}

#[tokio::test]
async fn continuation_uses_encoded_history_and_guards_undo_before_run_admission() {
    use athena_runtime::{CancellationToken, Limits, RunInput};
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/native.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("p", "Study").unwrap();
    let when = "2026-01-01T00:00:00.000Z";
    let escaped = format!("Measurement {}", "\t".repeat(30_000));
    let mut rows =
        vec![json!({"type":"session","version":3,"id":"s","cwd":"/study","timestamp":when})];
    for (id, parent, role, text) in [
        ("u", None, "user", "Control?"),
        ("short", Some("u"), "assistant", "Cobalt."),
        ("answer", Some("u"), "assistant", "Long trial."),
        ("data", Some("answer"), "user", escaped.as_str()),
        ("long", Some("data"), "assistant", escaped.as_str()),
    ] {
        let mut message = json!({"role":role,"content":text});
        if role == "assistant" {
            message["stopReason"] = json!("stop");
        }
        rows.push(
            json!({"type":"message","id":id,"parentId":parent,"timestamp":when,"message":message}),
        );
    }
    let source = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let sha = format!("{:x}", Sha256::digest(source.as_bytes()));
    output(invoke(
        &db,
        "p",
        "import-pi-tree",
        &["--sha256", &sha],
        Some(&source),
    ));
    let mapping = store.import_pi_archive("p", "s", &sha).unwrap();
    let long = mapping
        .continuation_eligibility
        .iter()
        .find(|b| !b.supported)
        .unwrap();
    assert!(long.complete_dialogue && long.unsupported_entries == 0);
    assert!(long.encoded_history_bytes > long.max_history_bytes);
    let before = store.selection().unwrap().sessions.len();
    denied(
        invoke(
            &db,
            "p",
            "continue-pi-archive",
            &[
                "--session-id",
                &long.archive_session,
                "--sha256",
                &sha,
                "--approve",
            ],
            None,
        ),
        "pi_continuation_context_limit",
    );
    assert_eq!(store.selection().unwrap().sessions.len(), before);
    assert_eq!(
        store
            .read_pi_archive("p", &long.archive_session, 0, 10)
            .unwrap()
            .entries
            .len(),
        4
    );

    let short = mapping
        .continuation_eligibility
        .iter()
        .find(|b| b.supported)
        .unwrap();
    let fork = store
        .continue_pi_archive("p", &short.archive_session, &sha)
        .unwrap();
    let journal = store.journal();
    let expected = serde_json::to_vec(&journal.history(&fork.session).unwrap()).unwrap();
    assert_eq!(expected.len(), short.encoded_history_bytes);
    // Model a fork created before the installed runtime's context limit tightened.
    let limits = Limits {
        max_context_bytes: short.encoded_history_bytes,
        ..Limits::default()
    };
    let provider = athena_providers::Ollama::new("http://127.0.0.1:1").unwrap();
    for desktop in [false, true] {
        let input = RunInput {
            session: &fork.session,
            run: "new",
            model: "fixture",
            prompt: "Continue.",
        };
        let next = if desktop {
            athena_runtime::run_project(
                &store,
                "p",
                &provider,
                input,
                &limits,
                CancellationToken::new(),
                |_| {},
            )
            .await
        } else {
            athena_runtime::run(
                journal,
                &provider,
                input,
                &limits,
                CancellationToken::new(),
                |_| {},
            )
            .await
        };
        assert_eq!(next.unwrap_err().code, "context_limit");
        assert_eq!(journal.last_seq(&fork.session).unwrap(), 0);
    }
    store
        .undo_pi_continuation("p", &fork.session, &sha)
        .unwrap();
}
