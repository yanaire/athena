use super::test_http::{reply, request, request_any};
use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

#[test]
fn text_only_run_is_admitted_streamed_cancelled_and_replayed() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        let tags =
            r#"{"models":[{"name":"fixture:1"},{"name":"fixture:1"},{"name":"cloud:cloud"}]}"#;
        reply(request(&listener, "/api/tags").0, tags);
        reply(request(&listener, "/api/tags").0, tags);
        for _ in 0..2 {
            reply(
                request(&listener, "/api/show").0,
                r#"{"capabilities":["completion"]}"#,
            );
        }
        let (mut chat, request) = request(&listener, "/api/chat");
        let body: Value = serde_json::from_slice(&request).unwrap();
        assert_eq!(body["model"], "fixture:1");
        assert!(body.get("tools").is_none());
        let partial = r#"{"message":{"role":"assistant","content":"Partial"},"done":false}"#;
        write!(
            chat,
            "HTTP/1.1 200 OK\r\nContent-Length: 8192\r\nConnection: close\r\n\r\n{partial}\n"
        )
        .unwrap();
        assert_eq!(chat.read(&mut [0]).unwrap(), 0);
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/workspace.sqlite");
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(8), async {
            let host = NativeHost::open(&path, None, &endpoint).unwrap();
            host.store.create_project("p", "Project").unwrap();
            host.store.create_project("other", "Other").unwrap();
            host.store.create_session("p", "s", "Conversation").unwrap();
            assert_eq!(host.models().await.unwrap(), ["fixture:1"]);
            let selected = host.select_model("p", "fixture:1").await.unwrap();
            assert!(!selected.projects[0].model_tools);

            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let started = host
                .send(
                    "p".into(),
                    "s".into(),
                    "Prompt".into(),
                    move |project, event| {
                        assert_eq!(project, "p");
                        tx.send(event.clone()).unwrap();
                    },
                )
                .await
                .unwrap();
            for (index, kind) in ["run.started", "model.requested", "model.text_delta"]
                .iter()
                .enumerate()
            {
                let event = events.recv().await.unwrap();
                assert_eq!(event.seq, index as u64 + 1);
                assert_eq!(&event.kind, kind);
                assert_eq!(event.run_id, started.run_id);
            }
            let duplicate = host
                .send("p".into(), "s".into(), "Duplicate".into(), |_, _| {})
                .await;
            assert_eq!(duplicate.err().unwrap().code, "session_busy");
            assert!(!host.cancel("p", "s", "other-run").unwrap());
            assert_eq!(
                host.cancel("other", "s", &started.run_id).unwrap_err().code,
                "session_not_found"
            );
            assert!(host.cancel("p", "s", &started.run_id).unwrap());
            let terminal = events.recv().await.unwrap();
            assert_eq!(terminal.kind, "run.cancelled");
            assert_eq!(terminal.seq, 4);
            assert!(!host.cancel("p", "s", &started.run_id).unwrap());
            drop(host);

            let reopened = NativeHost::open(&path, None, &endpoint).unwrap();
            let snapshot = reopened.store.selection().unwrap();
            assert_eq!(snapshot.selected_session_id.as_deref(), Some("s"));
            assert_eq!(snapshot.projects[0].model.as_deref(), Some("fixture:1"));
            let replayed = reopened.replay("p", "s", 2, None).unwrap();
            assert_eq!(replayed.high_water, 4);
            assert_eq!(replayed.events[1], terminal);
            assert_eq!(replayed.events[0].payload["text"], "Partial");
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}

#[test]
fn pinned_image_reaches_vision_model_and_replay_contains_only_metadata() {
    use athena_core::image::normalize_image;

    let bytes =
        include_bytes!("../../../athena-backend-handoff/athena-codex-ui/assets/athena-icon-32.png");
    let image = normalize_image(bytes).unwrap().into_image_part();
    let wire_data = image.base64_data().to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        reply(
            request(&listener, "/api/show").0,
            r#"{"capabilities":["completion"]}"#,
        );
        for _ in 0..3 {
            reply(
                request(&listener, "/api/show").0,
                r#"{"capabilities":["completion","vision"]}"#,
            );
        }
        let (chat, payload) = request(&listener, "/api/chat");
        let body: Value = serde_json::from_slice(&payload).unwrap();
        let messages = body["messages"].as_array().unwrap();
        let user = messages.last().unwrap();
        assert_eq!(user["content"], "Describe the image.");
        assert!(user["images"][0].as_str() == Some(wire_data.as_str()));
        assert!(messages[..messages.len() - 1]
            .iter()
            .all(|msg| !msg.as_object().unwrap().contains_key("images")));
        reply(
            chat,
            r#"{"message":{"role":"assistant","content":"Image received."},"done":true}"#,
        );
    });
    let temp = tempfile::tempdir().unwrap();
    let host = NativeHost::open(
        &temp.path().join("private/workspace.sqlite"),
        None,
        &endpoint,
    )
    .unwrap();
    host.store.create_project("p", "Project").unwrap();
    host.store.create_session("p", "s", "Conversation").unwrap();
    host.store.select_model("p", "fixture:1", false).unwrap();
    let receipt = host
        .store
        .publish("p", "sample.png", "image/png", None, bytes)
        .unwrap();
    let pin = multimodal::ImageEditionInput {
        name: receipt.name,
        version: receipt.version,
        sha256: receipt.sha256,
    };

    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(8), async {
            let send = |pins| {
                host.send_with_images(
                    "p".into(),
                    "s".into(),
                    "Describe the image.".into(),
                    Some(pins),
                    |_, _| {},
                )
            };
            assert_eq!(
                send(vec![pin.clone(); 3]).await.err().unwrap().code,
                "too_many_images"
            );
            assert_eq!(
                send(vec![pin.clone()]).await.err().unwrap().code,
                "unsupported_capability"
            );
            let mismatched = multimodal::ImageEditionInput {
                sha256: "0".repeat(64),
                ..pin.clone()
            };
            assert_eq!(
                send(vec![mismatched]).await.err().unwrap().code,
                "integrity_error"
            );
            assert!(host.replay("p", "s", 0, None).unwrap().events.is_empty());

            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let started = host
                .send_with_images(
                    "p".into(),
                    "s".into(),
                    "Describe the image.".into(),
                    Some(vec![pin]),
                    move |_, event| {
                        tx.send(event.clone()).unwrap();
                    },
                )
                .await
                .unwrap();
            assert_eq!(events.recv().await.unwrap().kind, "run.started");
            let attached = events.recv().await.unwrap();
            assert_eq!(attached.kind, "run.images_attached");
            assert_eq!(attached.run_id, started.run_id);
            assert_eq!(
                attached.payload,
                json!({"images": [{
                    "name": "sample.png", "version": 1, "sha256": image.sha256,
                    "mimeType": image.mime_type, "width": 32, "height": 32,
                }]})
            );
            loop {
                let event = events.recv().await.unwrap();
                if event.kind == "run.completed" {
                    break;
                }
                assert!(
                    !matches!(event.kind.as_str(), "run.failed" | "run.cancelled"),
                    "{:?}",
                    event.payload
                );
            }
            let replay = host.replay("p", "s", 0, None).unwrap();
            assert_eq!(replay.events[1], attached);
            assert!(!serde_json::to_string(&replay.events)
                .unwrap()
                .contains(image.base64_data()));
            assert!(
                !serde_json::to_string(&host.store.journal().history("s").unwrap())
                    .unwrap()
                    .contains(image.base64_data())
            );
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}

#[test]
fn replay_keeps_its_first_high_water_when_a_session_continues() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/workspace.sqlite");
    let host = NativeHost::open(&path, None, "http://127.0.0.1:11434").unwrap();
    host.store.create_project("p", "Project").unwrap();
    host.store.create_session("p", "s", "Conversation").unwrap();
    let journal = host.store.journal();
    journal.begin_run("s", "r", "Prompt").unwrap();
    for _ in 0..REPLAY_PAGE_SIZE {
        journal
            .record_event("s", "r", "model.text_delta", &json!({"text":"x"}))
            .unwrap();
    }
    let initial = host.replay("p", "s", 0, None).unwrap();
    assert_eq!(initial.high_water, 129);
    assert_eq!(initial.events.len(), 128);
    journal
        .finish("s", "r", "run.cancelled", &json!({}))
        .unwrap();
    let prefix = host
        .replay("p", "s", 128, Some(initial.high_water))
        .unwrap();
    assert_eq!(prefix.high_water, 129);
    assert_eq!(prefix.events.len(), 1);
    assert_eq!(prefix.events[0].seq, 129);
    let latest = host.replay("p", "s", 129, None).unwrap();
    assert_eq!(latest.events[0].kind, "run.cancelled");
}

#[test]
fn archive_replay_is_project_scoped_and_never_admits_a_native_run() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let host = NativeHost::open(&path, None, "http://127.0.0.1:11434").unwrap();
    host.store.create_project("p", "Project").unwrap();
    host.store.create_project("other", "Other").unwrap();
    let source = r#"{"type":"session","version":3,"id":"archive","cwd":"/synthetic","timestamp":"2026-01-01T00:00:00.000Z"}
{"type":"message","id":"question","parentId":null,"timestamp":"2026-01-01T00:00:01.000Z","message":{"role":"user","content":"Question"}}
{"type":"message","id":"reply","parentId":"question","timestamp":"2026-01-01T00:00:02.000Z","message":{"role":"assistant","content":"Public partial reply","stopReason":"error","errorMessage":"fixture private error"}}
"#;
    let sha = "ee2ce36eb27d9b3b7bac13835b4d49b8a86505ccb1128feda503d000d6a2b116";
    host.store
        .import_pi_tree("p", sha, source.as_bytes())
        .unwrap();
    let projection = host.store.import_pi_archive("p", "archive", sha).unwrap();
    let session = &projection.branches[0].session_id;
    let replay = host.replay("p", session, 0, None).unwrap();
    assert!(replay.events.is_empty());
    assert_eq!(replay.high_water, 2);
    let archive = replay.archive.unwrap();
    assert!(archive.read_only);
    assert_eq!(archive.entries[0].message.text, "Question");
    assert_eq!(archive.entries[1].message.text, "Public partial reply");
    assert_eq!(
        archive.entries[1].message.stop_reason,
        Some(athena_core::pi_archive::PiStopReason::Error)
    );
    assert_eq!(
        host.replay("other", session, 0, None).err().unwrap().code,
        "session_not_found"
    );
    assert_eq!(
        host.replay("p", session, 0, Some(3)).err().unwrap().code,
        "invalid_cursor"
    );
    assert_eq!(
        host.replay("p", session, 1, Some(2))
            .unwrap()
            .archive
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(host.store.journal().history(session).unwrap().is_empty());
    tauri::async_runtime::block_on(async {
        let direct = host.send("p".into(), session.clone(), "Blocked".into(), |_, _| {
            panic!("no archive events")
        });
        assert_eq!(direct.await.err().unwrap().code, "pi_archive_read_only");
        let bot = host.send_bot(
            "p".into(),
            session.clone(),
            "bot".into(),
            1,
            "Blocked".into(),
            |_, _| panic!("no archive events"),
        );
        assert_eq!(bot.await.err().unwrap().code, "pi_archive_read_only");
    });
    assert!(!host.cancel("p", session, "run").unwrap());
}

#[test]
fn reminder_ticks_stop_with_the_native_host() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/workspace.sqlite");
    let host = NativeHost::open(&path, None, "http://127.0.0.1:11434").unwrap();
    host.store.create_project("p", "Project").unwrap();
    host.store
        .create_reminder("p", "schedule", "Review notes", 10, 0)
        .unwrap();
    assert_eq!(host.tick_reminders(10).unwrap().unwrap().len(), 1);
    host.stop();
    assert!(host.tick_reminders(20).unwrap().is_none());
    let reopened = NativeHost::open(&path, None, "http://127.0.0.1:11434").unwrap();
    let receipts = reopened.tick_reminders(45).unwrap().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].due_at, 20);
    assert!(reopened.tick_reminders(45).unwrap().unwrap().is_empty());
}

#[test]
fn directed_bot_uses_persisted_profile_model_and_scoped_journal() {
    use super::bots::ProfileInput;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        for _ in 0..2 {
            reply(
                request(&listener, "/api/tags").0,
                r#"{"models":[{"name":"fixture:1"}]}"#,
            );
            reply(
                request(&listener, "/api/show").0,
                r#"{"capabilities":["completion"]}"#,
            );
        }
        reply(
            request(&listener, "/api/show").0,
            r#"{"capabilities":["completion"]}"#,
        );
        let (chat, payload) = request(&listener, "/api/chat");
        let body: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(body["model"], "fixture:1");
        assert!(body.get("tools").is_none());
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Verify independently."));
        assert!(body["messages"]
            .to_string()
            .contains("Review this measurement."));
        assert!(!body["messages"]
            .to_string()
            .contains("Unrelated Chief context"));
        reply(
            chat,
            r#"{"message":{"role":"assistant","content":"Recorded review."},"done":true,"prompt_eval_count":40,"eval_count":4}"#,
        );
    });
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("private/workspace.sqlite");
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(8), async {
            let host = NativeHost::open(&path, None, &endpoint).unwrap();
            host.store.create_project("p", "Project").unwrap();
            host.store.create_project("other", "Other").unwrap();
            host.store.create_session("p", "s", "Conversation").unwrap();
            let profile = |name: &str, model: Option<&str>| ProfileInput {
                name: name.into(),
                role: "reviewer".into(),
                instructions: "Verify independently.".into(),
                enabled: true,
                model: model.map(str::to_owned),
                provider_profile_id: None,
                reasoning_level: None,
            };
            let bot = host
                .save_bot("p", None, profile("First name", Some("fixture:1")))
                .await
                .unwrap();
            let renamed = host
                .save_bot(
                    "p",
                    Some((&bot.id, bot.revision)),
                    profile("Reviewer", None),
                )
                .await
                .unwrap();
            assert_eq!(renamed.id, bot.id);
            assert_eq!(renamed.revision, bot.revision + 1);
            assert_eq!(renamed.model.as_deref(), Some("fixture:1"));
            assert!(host.store.bots("other").unwrap().is_empty());
            let err = host
                .send_bot(
                    "p".into(),
                    "s".into(),
                    bot.id.clone(),
                    bot.revision,
                    "Stale".into(),
                    |_, _| {},
                )
                .await
                .err()
                .unwrap();
            assert_eq!(err.code, "bot_revision_changed");
            let err = host
                .send_bot(
                    "other".into(),
                    "s".into(),
                    bot.id.clone(),
                    renamed.revision,
                    "Foreign project".into(),
                    |_, _| {},
                )
                .await
                .err()
                .unwrap();
            assert_eq!(err.code, "session_not_found");

            host.store
                .journal()
                .begin_run("s", "chief-old", "Unrelated Chief context")
                .unwrap();
            host.store
                .journal()
                .finish("s", "chief-old", "run.failed", &json!({}))
                .unwrap();
            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let admitted = host
                .send_bot(
                    "p".into(),
                    "s".into(),
                    bot.id.clone(),
                    renamed.revision,
                    "Review this measurement.".into(),
                    move |project, event| {
                        assert_eq!(project, "p");
                        tx.send(event.clone()).unwrap();
                    },
                )
                .await
                .unwrap();
            let start = events.recv().await.unwrap();
            assert_eq!(start.run_id, admitted.run_id);
            assert_ne!(start.task_id, start.run_id);
            assert_eq!(start.bot_id, bot.id);
            assert_eq!(
                start.payload["message"]["content"],
                "Review this measurement."
            );
            loop {
                let event = events.recv().await.unwrap();
                if event.kind.starts_with("run.") {
                    assert_eq!(event.kind, "run.completed", "{:?}", event.payload);
                    break;
                }
            }
            drop(host);

            let reopened = NativeHost::open(&path, None, &endpoint).unwrap();
            let replay = reopened.replay("p", "s", 2, None).unwrap();
            assert_eq!(replay.events.first().unwrap(), &start);
            assert_eq!(replay.events.last().unwrap().kind, "run.completed");
            let persisted = reopened.store.bot("p", &bot.id).unwrap();
            assert_eq!(persisted.name, "Reviewer");
            assert_eq!(persisted.model.as_deref(), Some("fixture:1"));
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}

#[test]
fn native_team_delivers_real_children_and_emits_terminal_replay() {
    use athena_storage::{BotDraft, BotRole};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        let mut chats = 0;
        while chats < 4 {
            let (socket, path, body) = request_any(&listener);
            match path.as_str() {
                "/api/tags" => reply(socket, r#"{"models":[{"name":"fixture:1"}]}"#),
                "/api/show" => reply(socket, r#"{"capabilities":["completion","tools"]}"#),
                "/api/chat" => {
                    chats += 1;
                    let data: Value = serde_json::from_slice(&body).unwrap();
                    let messages = data["messages"].as_array().unwrap();
                    let message = if data["tools"][0]["function"]["name"] == "delegate_team" {
                        assert_eq!(messages.last().unwrap()["content"], "Team request.");
                        json!({"role":"assistant", "tool_calls":[{
                            "id":"members-1","function":{"name":"delegate_team","arguments":{
                                "tasks":[{"bot_id":"a","instruction":"Say alpha."},
                                         {"bot_id":"b","instruction":"Say beta."}]
                            }}
                        }]})
                    } else if let Some(tool) = messages.iter().find(|msg| msg["role"] == "tool") {
                        let delivered: Value =
                            serde_json::from_str(tool["content"].as_str().unwrap()).unwrap();
                        assert_eq!(tool["tool_call_id"], "members-1");
                        assert_eq!(delivered["children"][0]["result"]["text"], "ALPHA");
                        assert_eq!(delivered["children"][1]["result"]["text"], "BETA");
                        json!({"role":"assistant","content":"ALPHA and BETA"})
                    } else {
                        assert!(data.get("tools").is_none());
                        let prompt = messages.last().unwrap()["content"].as_str().unwrap();
                        assert!(!prompt.contains("Hidden profile notes"));
                        let text = if prompt.contains("Say alpha.") {
                            "ALPHA"
                        } else {
                            assert!(prompt.contains("Say beta."));
                            "BETA"
                        };
                        json!({"role":"assistant","content":text})
                    };
                    reply(
                        socket,
                        &json!({"done":true,"done_reason":"stop","message":message,
                        "prompt_eval_count":24,"eval_count":8})
                        .to_string(),
                    );
                }
                _ => panic!("Unexpected fixture path {path}"),
            }
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/workspace.sqlite");
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(8), async {
            let host = NativeHost::open(&path, None, &endpoint).unwrap();
            host.store.create_project("p", "Project").unwrap();
            host.store.create_session("p", "s", "Conversation").unwrap();
            host.store.select_model("p", "fixture:1", true).unwrap();
            for bot in ["a", "b"] {
                host.store
                    .create_bot(
                        "p",
                        bot,
                        BotDraft {
                            name: bot,
                            role: BotRole::Worker,
                            instructions: "Hidden profile notes",
                            enabled: true,
                        },
                    )
                    .unwrap();
            }
            let snapshot =
                serde_json::to_value(host.snapshot(host.store.selection().unwrap()).unwrap())
                    .unwrap();
            assert_eq!(snapshot["capabilities"]["team_mode"], true);
            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let started = host
                .send_team(
                    "p".into(),
                    "s".into(),
                    "Team request.".into(),
                    vec![
                        team::MemberInput {
                            bot_id: "a".into(),
                            revision: 1,
                        },
                        team::MemberInput {
                            bot_id: "b".into(),
                            revision: 1,
                        },
                    ],
                    move |project, event| {
                        assert_eq!(project, "p");
                        tx.send(event.clone()).unwrap();
                    },
                )
                .await
                .unwrap();
            let mut live = Vec::new();
            loop {
                let event = events.recv().await.unwrap();
                assert_eq!(event.run_id, started.run_id);
                let terminal = event.kind == "run.completed";
                live.push(event);
                if terminal {
                    break;
                }
            }
            assert_eq!(host.replay("p", "s", 0, None).unwrap().events, live);
            let delivered = live
                .iter()
                .find(|event| event.kind == "tool.completed")
                .unwrap();
            let children = delivered.payload["result"]["children"].as_array().unwrap();
            assert_eq!(children.len(), 2);
            for child in children {
                let recorded = host
                    .store
                    .bot_run(
                        "p",
                        child["session_id"].as_str().unwrap(),
                        child["run_id"].as_str().unwrap(),
                    )
                    .unwrap();
                assert_eq!(recorded.state, "run.completed");
                assert_eq!(recorded.bot_id, child["bot_id"]);
            }
            assert_eq!(
                host.store
                    .selection()
                    .unwrap()
                    .selected_session_id
                    .as_deref(),
                Some("s")
            );
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}

#[test]
fn team_reservation_accounts_for_both_inference_slots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/workspace.sqlite");
    let host = NativeHost::open(&path, None, "http://127.0.0.1:11434").unwrap();
    let team = host.reserve_with_slots("team", 2).unwrap();
    let _direct_one = host.reserve("one").unwrap();
    let _direct_two = host.reserve("two").unwrap();
    assert_eq!(host.reserve("three").err().unwrap().code, "run_limit");
    drop(team);
    assert!(host.reserve("three").is_ok());
}

#[test]
fn configured_desktop_chat_requires_a_bound_selection_and_uses_the_selected_transport() {
    use athena_providers::ProviderKind;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        let catalog = r#"{"data":[{"id":"fixture-chat"}]}"#;
        reply(request(&listener, "/v1/models").0, catalog);
        reply(request(&listener, "/v1/models").0, catalog);
        let (mut socket, body) = request(&listener, "/v1/chat/completions");
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["model"], "fixture-chat");
        assert!(request.get("tools").is_none());
        let data="data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Transport confirmed.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",data.len(),data).unwrap();
    });
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/native.db");
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(12), async {
            let provider = ConfiguredProvider::new(
                ProviderKind::OpenAiCompatible,
                Some(&endpoint),
                None,
                None,
            )
            .unwrap();
            let owner = NativeHost::with_provider(&path, None, provider).unwrap();
            owner.store.create_project("p", "Project").unwrap();
            owner.store.create_session("p", "s", "Session").unwrap();
            owner.store.select_model("p", "fixture-chat", true).unwrap();
            let boot = owner.snapshot(owner.store.selection().unwrap()).unwrap();
            assert_eq!(boot.provider_id, "openai-compatible");
            assert!(boot.selection.projects[0].model.is_none());
            assert!(!boot.capabilities.numeric_mission && !boot.capabilities.paper_writing);
            assert!(!boot.capabilities.team_mode && !boot.capabilities.descriptive_stats);
            assert_eq!(
                owner
                    .session_model(&owner.active_provider().unwrap(), "p", "s")
                    .unwrap_err()
                    .code,
                "model_binding_changed"
            );
            assert_eq!(owner.models().await.unwrap(), ["fixture-chat"]);
            owner.select_model("p", "fixture-chat").await.unwrap();
            let engineering = owner
                .prepare_engineering_chat("p", "s", "Check a circuit.")
                .await;
            assert_eq!(engineering.err().unwrap().code, "unsupported_capability");
            let (tx, done) = tokio::sync::oneshot::channel();
            let mut tx = Some(tx);
            let started = owner
                .send(
                    "p".into(),
                    "s".into(),
                    "Check the configured transport.".into(),
                    move |_, e| {
                        if matches!(e.kind.as_str(), "run.completed" | "run.failed") {
                            if let Some(chan) = tx.take() {
                                let _ = chan.send(e.kind.clone());
                            }
                        }
                    },
                )
                .await
                .unwrap();
            assert_eq!(done.await.unwrap(), "run.completed");
            assert!(!started.run_id.is_empty());
            let page = owner.replay("p", "s", 0, None).unwrap();
            assert!(page.events.iter().any(
                |e| e.kind == "model.text_delta" && e.payload["text"] == "Transport confirmed."
            ));
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}

#[test]
fn openai_compatible_tool_model_runs_engineering_chat() {
    use athena_providers::ProviderKind;
    use athena_runtime::engineering::{bot::Approver, ApprovalPreview};

    struct NoLocalProcess;
    impl Approver for NoLocalProcess {
        fn confirm(
            &self,
            _: ApprovalPreview<'_>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + '_>> {
            panic!("This fixture performs no local engineering action");
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        let advertise = || {
            reply(
                request(&listener, "/v1/models").0,
                r#"{"data":[{"id":"fixture-tools"}]}"#,
            );
            let (props, target, _) = request_any(&listener);
            assert!(target.starts_with("/props?"));
            reply(
                props,
                r#"{"chat_template_caps":{"supports_tools":true,"supports_tool_calls":true}}"#,
            );
        };
        advertise();
        advertise();
        let (mut socket, bytes) = request(&listener, "/v1/chat/completions");
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["model"], "fixture-tools");
        assert!(body["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty()));
        assert!(body["messages"]
            .to_string()
            .contains("Engineering fixture request."));
        let message = json!({"choices":[{"index":0,"delta":{"content":"Engineering transport confirmed."},"finish_reason":"stop"}]});
        let data = format!("data: {message}\n\ndata: [DONE]\n\n");
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
    });

    let root = tempfile::tempdir().unwrap();
    let owner = NativeHost::with_provider(
        &root.path().join("private/native.db"),
        None,
        ConfiguredProvider::new(ProviderKind::LlamaCpp, Some(&endpoint), None, None).unwrap(),
    )
    .unwrap();
    owner.store.create_project("p", "Project").unwrap();
    owner.store.create_session("p", "s", "Session").unwrap();
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(12), async {
            owner.select_model("p", "fixture-tools").await.unwrap();
            let snapshot = owner.snapshot(owner.store.selection().unwrap()).unwrap();
            assert!(snapshot.capabilities.team_mode && snapshot.capabilities.descriptive_stats);
            let scope = owner.research_scope("p", "s", None).unwrap();
            for requires_tools in [false, true] {
                let research = research_api::workflow::prepare_research_provider(
                    &owner,
                    "p",
                    "s",
                    &scope,
                    requires_tools,
                )
                .await;
                assert_eq!(
                    research.err().unwrap().code,
                    "research_receipt_provider_unsupported"
                );
            }
            let prompt = "Engineering fixture request.";
            let (route, selected, limits) = owner
                .prepare_engineering_chat("p", "s", prompt)
                .await
                .unwrap();
            let mut events = Vec::new();
            run_engineering_project(
                Access {
                    store: &owner.store,
                    project: "p",
                    approver: &NoLocalProcess,
                },
                route.provider().adapter(),
                RunInput {
                    session: "s",
                    run: "engineering-fixture",
                    model: &selected.model,
                    prompt,
                },
                &limits,
                CancellationToken::new(),
                |event| events.push(event.clone()),
            )
            .await
            .unwrap();
            assert!(events
                .iter()
                .any(|event| event.payload["text"] == "Engineering transport confirmed."));
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}
