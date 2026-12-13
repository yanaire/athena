//! Offline peer for rendering a real approval and a finished turn in the UI.
//! Each protocol fixture checks the actual request and never uses the network.
mod acp;
mod native;
use serde_json::{Value, json};
use std::io::{self, BufRead};

fn send(message: Value) {
    println!("{message}");
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("acp") => return acp::serve(),
        Some("serve") => return native::muse(),
        Some("--mode") => return native::pi(),
        Some("app-server") if std::env::var("T3_FIXTURE_LEVEL").as_deref() == Ok("test") => {
            return native::codex();
        }
        _ => {}
    }
    assert_eq!(std::env::args().nth(1).as_deref(), Some("app-server"));
    if std::env::var_os("T3_SMOKE_WIDGETS").is_some() {
        return widget_turn();
    }
    let mut approved = false;
    let mut endpoint = Value::Null;
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &frame["id"];
        match frame["method"].as_str() {
            Some("initialize") => send(json!({"id":id,"result":{"userAgent":"offline"}})),
            Some("initialized") => {}
            Some("thread/start" | "thread/resume") => {
                endpoint = frame["params"]["config"]["mcp_servers.t3-code"].clone();
                assert_eq!(frame["params"]["sandbox"], "read-only");
                send(json!({"id":id,"result":{"thread":{"id":"isolated"}}}));
            }
            Some("turn/start") => {
                send(json!({"id":id,"result":{"turn":{"id":"local-1","status":"inProgress"}}}));
                let input = &frame["params"]["input"][0]["text"];
                if input == "이번 주 테스트 결과를 시각화해 주세요." {
                    let html = r#"<style>.metrics{display:flex;gap:18px}.metric{flex:1;padding:16px;background:var(--muted);border-radius:var(--radius)}b{font-size:28px;display:block}small{color:var(--muted-foreground)}i{display:block;height:9px;margin-top:12px;border-radius:6px;background:var(--success)}div+div i{background:var(--primary)}button{background:var(--card);color:var(--foreground);border:1px solid var(--border);padding:6px 10px;border-radius:6px;margin-top:10px}</style><div class="metrics"><div class="metric"><small>테스트 통과율</small><b>96%</b><i style="width:96%"></i></div><div class="metric"><small>코드 커버리지</small><b>82%</b><i style="width:82%"></i></div></div><button onclick="this.textContent='전체 100개 중 96개 통과'">세부 결과 보기</button>"#;
                    let output = call(
                        endpoint.clone(),
                        "html_render",
                        json!({"html":html,"title":"테스트 요약","height":190}),
                    );
                    assert!(output.contains("htmlRender"));
                    complete();
                    approved = true;
                    continue;
                }
                if input == "테스트 이력을 열어 주세요." {
                    send(
                        json!({"method":"item/completed","params":{"threadId":"isolated","item":{"id":"demo-app","type":"mcpToolCall",
                        "server":"local","tool":"history","mcpAppUi":{"resourceUri":"ui://local/history"},"arguments":{"name":"example"},
                        "result":{"content":[{"type":"text","text":"워크스페이스 검사"}]},"status":"completed"}}}),
                    );
                    complete();
                    approved = true;
                    continue;
                }
                if frame["params"]["input"][0]["text"] == "비공개 입력을 요청해 주세요."
                {
                    ask_secret(&endpoint);
                    send(
                        json!({"method":"turn/completed","params":{"threadId":"isolated","turn":{"id":"local-1","status":"completed"}}}),
                    );
                    approved = true;
                    continue;
                }
                send(
                    json!({"id":99,"method":"item/commandExecution/requestApproval",
                    "params":{"command":"cargo test --workspace","availableDecisions":["accept","decline"]}}),
                );
            }
            None if id == 99 => {
                assert_eq!(frame["result"]["decision"], "accept");
                approved = true;
                let text = "## 프로젝트 구성\n\n두 개의 진입점을 확인했습니다.\n\n| 파일 | 역할 |\n| --- | --- |\n| \x60src/main.rs\x60 | 앱 시작 |\n| [README.md](README.md) | 사용 안내 |\n\n- [x] 실행 경로 확인\n- [ ] 변경 사항 검토\n\n\x60\x60\x60rust\nfn main() {\n    println!(\"Hello, Rust!\");\n}\n\x60\x60\x60\n\n테스트용 로컬 응답입니다.";
                send(
                    json!({"method":"item/agentMessage/delta","params":{"threadId":"isolated","delta":text}}),
                );
                send(
                    json!({"method":"item/completed","params":{"threadId":"isolated","item":{"type":"agentMessage","id":"local-answer","text":text}}}),
                );
                send(
                    json!({"method":"turn/completed","params":{"threadId":"isolated","turn":{"id":"local-1","status":"completed"}}}),
                );
            }
            Some("mcpServer/resource/read") => {
                let html = r#"<style>p{color:var(--muted-foreground)}h3{margin:6px 0}button{font:inherit;padding:7px 12px;border-radius:7px;background:var(--accent);color:var(--accent-foreground);border:0}</style><h3 id="title">불러오는 중</h3><p id="status">서버 연결 중</p><button onclick="ask(5,'ui/message',{role:'user',content:[{type:'text',text:'최근 실패한 테스트를 찾아주세요.'}]})">실패 원인 질문하기</button>
                  <script>
                  function ask(id,method,params){parent.postMessage({jsonrpc:'2.0',id,method,params},'*')}
                  addEventListener('message',({data})=>{
                    if(data.id===1)ask(undefined,'ui/notifications/initialized',{});
                    if(data.method==='ui/notifications/tool-result'){
                      document.querySelector('h3').textContent=data.params.content[0].text;
                      ask(2,'tools/call',{name:'read',arguments:{}});
                    }
                    if(data.id===2){
                      document.querySelector('p').textContent=data.result.content[0].text;
                      ask(undefined,'ui/notifications/size-changed',{height:148});
                    }
                  });
                  ask(1,'ui/initialize',{});
                  </script>"#;
                send(
                    json!({"id":id,"result":{"contents":[{"uri":"ui://local/history","mimeType":"text/html;profile=mcp-app","text":html}]}}),
                );
            }
            Some("mcpServerStatus/list") => send(
                json!({"id":id,"result":{"data":[{"name":"local","tools":{"read":{"name":"read","annotations":{"readOnlyHint":true}}}}]}}),
            ),
            Some("mcpServer/tool/call") => send(
                json!({"id":id,"result":{"content":[{"type":"text","text":"마지막 실행 · 성공 96개    실패 4개"}]}}),
            ),
            _ => panic!("Unexpected request"),
        }
    }
    assert!(approved);
}

// Deliberately separate from the tool/approval fixtures: reject any other
// method, extra turn, attachment, session resume or request for write access.
fn widget_turn() {
    let mut input = io::stdin().lock().lines();
    let mut receive = |method: &str| {
        let frame: Value = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
        assert_eq!(frame["method"], method);
        frame
    };
    let init = receive("initialize");
    send(json!({"id":init["id"],"result":{"userAgent":"offline"}}));
    receive("initialized");
    let start = receive("thread/start");
    assert_eq!(start["params"]["sandbox"], "read-only");
    assert_eq!(start["params"]["approvalPolicy"], "untrusted");
    send(json!({"id":start["id"],"result":{"thread":{"id":"isolated"}}}));
    let turn = receive("turn/start");
    let root = std::path::PathBuf::from(std::env::var_os("T3_TEST_PROVIDER").unwrap());
    std::fs::create_dir(root.join(format!("widget-turn-{}", uuid::Uuid::new_v4()))).unwrap();
    let params = &turn["params"];
    assert_eq!(params["threadId"], "isolated");
    assert_eq!(params["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(params["approvalPolicy"], "untrusted");
    assert_eq!(
        params["input"],
        json!([{"type":"text","text":"로컬 예시로 한 문장만 답해 주세요.","text_elements":[]}])
    );
    send(json!({"id":turn["id"],"result":{"turn":{"id":"local-1","status":"inProgress"}}}));
    let text = "이 답변은 오프라인 예시입니다.";
    send(json!({"method":"item/agentMessage/delta","params":{"threadId":"isolated","delta":text}}));
    send(
        json!({"method":"item/completed","params":{"threadId":"isolated","item":{"type":"agentMessage","id":"local-answer","text":text}}}),
    );
    complete();
    assert!(
        input.next().is_none(),
        "unexpected request after offline widget turn"
    );
}

fn complete() {
    send(
        json!({"method":"turn/completed","params":{"threadId":"isolated","turn":{"id":"local-1","status":"completed"}}}),
    );
}

fn call(endpoint: Value, name: &str, args: Value) -> String {
    use std::{
        io::{Read, Write},
        net::{SocketAddr, TcpStream},
    };
    let addr = endpoint["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let host: SocketAddr = addr.parse().unwrap();
    assert!(host.ip().is_loopback());
    let mut stream = TcpStream::connect(host).unwrap();
    let bearer = endpoint["http_headers"]["Authorization"].as_str().unwrap();
    let payload=json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
    write!(stream,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}
fn ask_secret(endpoint: &Value) {
    let reply = call(
        endpoint.clone(),
        "request_secret",
        json!({"label":"로컬 테스트 계정","reason":"테스트 서버에 연결할 로그인 정보를 입력해 주세요.",
        "delivery":"file","fields":[{"name":"login","label":"이메일","secret":false,"placeholder":"user@example.org"},
            {"name":"password","label":"비밀번호","placeholder":"비밀번호를 입력하세요"}]}),
    );
    assert!(reply.contains("declined"));
}
