use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

const MODEL: &str = "fixture:latest";
const SESSION: &str = "lab-notes";
const PROMPT: &str = "Calculate summary statistics for 2, 4 and 6.";
const FOLLOW_UP: &str = "Which values did I ask about?";

fn cli(directory: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_athena-native"));
    // No Node, Pi executable, node_modules, or working project is available on this path.
    cmd.current_dir(directory).env("PATH", directory);
    cmd
}

fn turn(directory: &Path, endpoint: &str, db: &Path, prompt: &str) -> Command {
    let mut cmd = cli(directory);
    cmd.args(["--endpoint", endpoint, "run", "--db"])
        .arg(db)
        .args(["--session", SESSION, "--model", MODEL, "--prompt", prompt])
        .args(["--timeout-seconds", "30"]);
    cmd
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn replay(directory: &Path, db: &Path, after: u64) -> String {
    stdout(
        cli(directory)
            .args(["replay", "--db"])
            .arg(db)
            .args(["--session", SESSION, "--after", &after.to_string()])
            .output()
            .unwrap(),
    )
}

fn request(socket: &mut TcpStream) -> (String, Value) {
    let mut reader = BufReader::new(socket);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut length = None;
    loop {
        let mut header = String::new();
        assert_ne!(reader.read_line(&mut header).unwrap(), 0);
        if header == "\r\n" {
            break;
        }
        if let Some((key, value)) = header.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
    }
    let mut body = vec![0; length.unwrap()];
    reader.read_exact(&mut body).unwrap();
    (request_line, serde_json::from_slice(&body).unwrap())
}

fn fixture(listener: TcpListener, streamed: mpsc::Receiver<()>) -> thread::JoinHandle<Vec<Value>> {
    thread::spawn(move || {
        let mut chats = Vec::new();
        while chats.len() < 3 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(15)))
                .unwrap();
            let (line, body) = request(&mut socket);
            assert_eq!(body["model"], MODEL);
            if line.starts_with("POST /api/show ") {
                let info = r#"{"capabilities":["completion","tools"]}"#;
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{info}",
                    info.len()
                )
                .unwrap();
                continue;
            }
            assert!(line.starts_with("POST /api/chat "), "{line}");
            assert_eq!(body["stream"], true);
            chats.push(body);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n").unwrap();
            let message = match chats.len() {
                1 => {
                    writeln!(
                        socket,
                        "{}",
                        json!({"message":{"role":"assistant","content":"Computing."},"done":false})
                    )
                    .unwrap();
                    socket.flush().unwrap();
                    // Withhold the final frame until the user-facing CLI has flushed the delta.
                    streamed.recv_timeout(Duration::from_secs(15)).unwrap();
                    json!({"role":"assistant","tool_calls":[{"function":{"name":"descriptive_stats","arguments":{"values":[2,4,6]}}}]})
                }
                2 => json!({"role":"assistant","content":"The mean was 4."}),
                _ => json!({"role":"assistant","content":"Your values were 2, 4 and 6."}),
            };
            writeln!(socket,"{}",json!({"message":message,"done":true,"done_reason":"stop","prompt_eval_count":12,"eval_count":4})).unwrap();
        }
        chats
    })
}

#[test]
fn cli_streams_executes_replays_and_restores_the_tool_conversation() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    // The CLI creates this private directory with platform-specific protection.
    let db = root.join("native").join("sessions.sqlite");
    let help = stdout(cli(root).arg("--help").output().unwrap());
    assert!(help.contains("run") && help.contains("replay"));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (observed, streamed) = mpsc::channel();
    let server = fixture(listener, streamed);

    let mut child = turn(root, &endpoint, &db, PROMPT)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut live = String::new();
    let mut events = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        let event: Value = serde_json::from_str(&line).unwrap();
        if event["kind"] == "model.text_delta" && event["payload"]["text"] == "Computing." {
            observed.send(()).unwrap();
        }
        live.push_str(&line);
        live.push('\n');
        events.push(event);
    }
    stdout(child.wait_with_output().unwrap());
    assert_eq!(events.first().unwrap()["kind"], "run.started");
    let terminal = events.last().unwrap();
    assert_eq!(terminal["kind"], "run.completed");
    let cursor = terminal["seq"].as_u64().unwrap();
    assert_eq!(replay(root, &db, 0), live);

    let result = json!({"count":3,"min":2.0,"max":6.0,"mean":4.0});
    let tool = &events
        .iter()
        .find(|e| e["kind"] == "tool.completed")
        .unwrap()["payload"];
    assert_eq!(tool["name"], "descriptive_stats");
    assert_eq!(tool["result"], result);
    assert!(events
        .iter()
        .any(|e| e["kind"] == "tool.started" && e["payload"]["id"] == tool["id"]));

    let second = stdout(turn(root, &endpoint, &db, FOLLOW_UP).output().unwrap());
    assert_eq!(replay(root, &db, cursor), second);
    live.push_str(&second);
    assert_eq!(replay(root, &db, 0), live);

    let chats = server.join().unwrap();
    assert_eq!(
        chats[0]["tools"][0]["function"]["name"],
        "descriptive_stats"
    );
    let history = chats[1]["messages"].as_array().unwrap();
    let call = &history[history.len() - 2]["tool_calls"][0];
    assert_eq!(call["function"]["arguments"], json!({"values":[2,4,6]}));
    assert_eq!(call["id"], tool["id"]);
    let reply = history.last().unwrap();
    assert_eq!(reply["role"], "tool");
    assert_eq!(reply["tool_call_id"], tool["id"]);
    assert_eq!(reply["tool_name"], "descriptive_stats");
    assert_eq!(
        serde_json::from_str::<Value>(reply["content"].as_str().unwrap()).unwrap(),
        result
    );

    let resumed = chats[2]["messages"].as_array().unwrap();
    assert_eq!(&resumed[..history.len()], history);
    assert_eq!(
        &resumed[history.len()..],
        &[
            json!({"role":"assistant","content":"The mean was 4."}),
            json!({"role":"user","content":FOLLOW_UP})
        ]
    );
    assert!(history
        .iter()
        .any(|m| m["role"] == "user" && m["content"] == PROMPT));
    for (index, line) in live.lines().enumerate() {
        let event: Value = serde_json::from_str(line).unwrap();
        assert_eq!(event["seq"], (index + 1) as u64);
        assert_eq!(event["session_id"], SESSION);
        assert_eq!(event["bot_id"], "chief");
        assert_eq!(event["task_id"], event["run_id"]);
    }
}
