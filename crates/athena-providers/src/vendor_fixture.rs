use athena_core::{
    image::normalize_image, ImagePart, Message, ModelRequest, Role, ToolCall, ToolDefinition,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Duration,
};

pub(crate) struct Request {
    pub line: String,
    pub headers: HashMap<String, String>,
    pub body: Value,
}

type Handler = Box<dyn FnOnce(TcpStream) + Send>;

pub(crate) fn fixture(handlers: Vec<Handler>) -> (String, JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        handlers
            .into_iter()
            .map(|reply| {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut headers = HashMap::new();
                loop {
                    let mut header = String::new();
                    assert_ne!(reader.read_line(&mut header).unwrap(), 0);
                    if header == "\r\n" {
                        break;
                    }
                    let (key, value) = header.split_once(':').unwrap();
                    headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
                }
                let mut body = vec![
                    0;
                    headers
                        .get("content-length")
                        .map_or(0, |len| len.parse().unwrap())
                ];
                reader.read_exact(&mut body).unwrap();
                reply(socket);
                let body = if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                };
                Request {
                    line: line.trim().to_owned(),
                    headers,
                    body,
                }
            })
            .collect()
    });
    (base, worker)
}

pub(crate) fn response(status: &'static str, mime: &'static str, body: String) -> Handler {
    Box::new(move |mut socket| {
        write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    })
}

pub(crate) fn event(frame: Value) -> String {
    format!("data: {frame}\r\n\r\n")
}

pub(crate) fn model(model: &str) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        messages: vec![
            Message::text(Role::System, "Guide"),
            Message::text(Role::User, "What is twice two?"),
        ],
        tools: vec![ToolDefinition {
            name: "double".into(),
            description: "Double a value".into(),
            parameters: json!({"type":"object","properties":{"value":{"type":"number"}}}),
        }],
    }
}

pub(crate) fn image() -> ImagePart {
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x01\x08\x02\0\0\0{@\xe8\xdd\0\0\0\x0fIDATx\x9cc\xf8\xcf\xc0\xc0P\xff\x1f\0\x07\xfe\x02~\xa9\x08\xcbg\0\0\0\0IEND\xaeB\x60\x82";
    normalize_image(png).unwrap().into_image_part()
}

pub(crate) fn history(request: &mut ModelRequest, call: ToolCall) {
    let mut assistant = Message::text(Role::Assistant, "Checking.");
    let mut result = Message::text(Role::Tool, r#"{"value":4}"#);
    result.tool_call_id = Some(call.id.clone());
    result.tool_name = Some(call.name.clone());
    assistant.tool_calls.push(call);
    request.messages.extend([assistant, result]);
}
