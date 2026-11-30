//! A host can stop reading stdout while leaving its pipe open.
#![cfg(target_os = "linux")]

use athena_storage::Store;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn stalled_connection(server: &TcpListener) -> TcpStream {
    server.set_nonblocking(true).unwrap();
    let start = Instant::now();
    loop {
        if let Ok((connection, _)) = server.accept() {
            return connection;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "model request never started"
        );
        thread::sleep(Duration::from_millis(15));
    }
}

fn check_terminal(send_interrupt: bool) {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/native.db");
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut process = Process(
        Command::new(env!("CARGO_BIN_EXE_athena-native"))
            .args([
                "--endpoint",
                &format!("http://{}", server.local_addr().unwrap()),
                "run",
                "--db",
            ])
            .arg(&db)
            .args([
                "--model",
                "fixture",
                "--session",
                "stalled",
                "--timeout-seconds",
                if send_interrupt { "60" } else { "1" },
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // The first event contains the prompt and exceeds Linux's default pipe capacity.
    process
        .0
        .stdin
        .take()
        .unwrap()
        .write_all(&vec![b'a'; 800_000])
        .unwrap();
    let _stalled = stalled_connection(&server);
    if send_interrupt {
        assert!(Command::new("kill")
            .args(["-INT", &process.0.id().to_string()])
            .status()
            .unwrap()
            .success());
    }
    let start = Instant::now();
    while process.0.try_wait().unwrap().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "host stayed blocked on stdout"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let events = Store::open_existing(&db)
        .unwrap()
        .replay("stalled", 0)
        .unwrap();
    let terminal = events.last().unwrap();
    let expected = if send_interrupt {
        "cancelled"
    } else {
        "timeout"
    };
    assert_eq!(terminal.payload["code"], expected);
}

#[test]
fn deadline_works_with_an_undrained_pipe() {
    check_terminal(false);
}

#[test]
fn ctrl_c_works_with_an_undrained_pipe() {
    check_terminal(true);
}

#[test]
fn replay_pages_end_at_the_cursor_observed_when_replay_began() {
    use std::io::Read;

    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/native.db");
    let store = Store::open(&db).unwrap();
    store
        .begin_run("paged", "fixture", &"a".repeat(800_000))
        .unwrap();
    for _ in 0..150 {
        store
            .record_event(
                "paged",
                "fixture",
                "model.text_delta",
                &serde_json::json!({"text":"x"}),
            )
            .unwrap();
    }
    let snapshot = store.last_seq("paged").unwrap();
    let mut command = Process(
        Command::new(env!("CARGO_BIN_EXE_athena-native"))
            .args(["replay", "--db"])
            .arg(&db)
            .args(["--session", "paged"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stdout = command.0.stdout.take().unwrap();
    let mut first = [0; 1];
    stdout.read_exact(&mut first).unwrap();
    // The initial event is still flowing through this pipe. Its snapshot cursor
    // precedes the new terminal event, including on page two.
    store
        .finish(
            "paged",
            "fixture",
            "run.cancelled",
            &serde_json::json!({"code":"cancelled"}),
        )
        .unwrap();
    let mut output = first.to_vec();
    stdout.read_to_end(&mut output).unwrap();
    assert!(command.0.wait().unwrap().success());
    let events = serde_json::Deserializer::from_slice(&output)
        .into_iter::<athena_core::Event>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(events.len() as u64, snapshot);
    assert_eq!(events.last().unwrap().seq, snapshot);
}
