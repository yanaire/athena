//! Simulates Claude's stream-json conversation, using T3's own per-turn MCP
//! config. This binary is built only in the temporary smoke test tree.
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

fn rpc(server: &Value, id: u32, method: &str, params: Value) -> Value {
    let address: SocketAddr = server["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap()
        .parse()
        .unwrap();
    assert!(address.ip().is_loopback());
    let authorization = server["headers"]["Authorization"].as_str().unwrap();
    let mut channel = TcpStream::connect(address).unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let payload = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string();
    write!(channel,"POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: {authorization}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len()).unwrap();
    let mut response = String::new();
    channel
        .take(4 * 1024 * 1024)
        .read_to_string(&mut response)
        .unwrap();
    let data = response.split_once("\r\n\r\n").unwrap().1;
    let record: Value = serde_json::from_str(data).unwrap();
    assert_eq!(record["id"], id);
    record
}

pub fn run() {
    let args = std::env::args().collect::<Vec<_>>();
    let flag = |name| {
        args.windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| pair[1].as_str())
    };
    let document: Value =
        serde_json::from_slice(&std::fs::read(flag("--mcp-config").unwrap()).unwrap()).unwrap();
    let server = &document["mcpServers"]["t3-code"];
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let message: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(message["type"], "user");
    let session = "local-claude-session";
    super::send(json!({"type":"system","subtype":"init","session_id":session}));
    let plan = flag("--permission-mode") == Some("plan");
    let listed = rpc(server, 1, "tools/list", json!({}));
    let found = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["name"] == "athena_research")
        .collect::<Vec<_>>();
    let call = |id, args| {
        rpc(
            server,
            id,
            "tools/call",
            json!({"name":"athena_research","arguments":args}),
        )
    };
    let reply = if plan {
        assert!(found.is_empty() && flag("--append-system-prompt").is_none());
        assert!(call(2, json!({"action":"status","input":{}}))["error"].is_object());
        "계획 모드"
    } else {
        assert!(
            flag("--append-system-prompt")
                .unwrap()
                .contains("athena_research")
        );
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0]["inputSchema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            16
        );
        assert!(
            call(2, json!({"action":"status","input":{"threadId":"other"}}))["error"].is_object()
        );
        if line.contains("이전 결과") {
            let r = call(3, json!({"action":"status","input":{}}));
            assert_eq!(r["result"]["structuredContent"]["experiments"], 1);
            "기존 측정 확인"
        } else {
            let r = call(3, json!({"action":"rc","input":{"targetHz":1000.0}}));
            if r["result"]["isError"] == true {
                assert!(
                    r["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("declined")
                );
                "실행 거절"
            } else {
                assert_eq!(
                    r["result"]["structuredContent"]["measurements"]["verified"],
                    true
                );
                "필터 측정 완료"
            }
        }
    };
    super::send(
        json!({"type":"result","subtype":"success","is_error":false,"session_id":session,"result":reply}),
    );
}
