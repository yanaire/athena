use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

fn request(listener: &TcpListener, target: &str) -> (TcpStream, Vec<u8>) {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains(&format!(" {target} ")), "{line}");
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (stream, body)
}

fn reply(mut stream: TcpStream, body: &str) {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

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
