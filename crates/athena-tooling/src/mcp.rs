//! Bounded client for the bundled stdio MCP worker.

pub(crate) mod content;

use std::{
    fs::{self, File},
    io::{BufRead, Read, Write},
    path::Path,
    process::Stdio,
    time::Duration,
};

use athena_core::EngineError;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};
use tokio_util::sync::CancellationToken;

use crate::{cancelled, csv, digest, http_mcp, io_error, timeout};

const PROTOCOL: &str = "2025-06-18";
const SERVER: &str = "athena-measurements";
const VERSION: &str = "1.0.0";
const TOOL: &str = "calculate_csv";
const INPUT: &str = "input.csv";
const OUTPUT: &str = "statistics.json";
const MAX_FRAME: usize = 8192;
const RESOURCE_URI: &str = "athena://measurements/csv-contract";
const PROMPT: &str = "interpret_csv_statistics";

pub struct CsvRun {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub row_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileReceipt {
    filename: String,
    row_count: u64,
    sha256: String,
}

fn tool() -> Value {
    json!({
        "name": TOOL,
        "description": "Summarize numeric measurements in the granted CSV.",
        "inputSchema": {
            "type":"object",
            "properties":{"column":{"type":"string","minLength":1,"maxLength":256}},
            "additionalProperties":false
        },
        "outputSchema": {
            "type":"object",
            "properties":{
                "filename":{"type":"string","enum":[OUTPUT]},
                "rowCount":{"type":"integer","minimum":0},
                "sha256":{"type":"string","minLength":64,"maxLength":64}
            },
            "required":["filename","rowCount","sha256"],
            "additionalProperties":false
        }
    })
}

pub fn csv_catalog() -> Value {
    let tool = tool();
    json!({
        "registryVersion":1, "protocol":PROTOCOL, "server":SERVER, "version":VERSION,
        "transport":"stdio", "resource":"immutable project CSV edition", "tool":tool,
        "schemaSha256":http_mcp::tool_schema_sha256(&tool["inputSchema"], tool.get("outputSchema"))
    })
}

fn protocol_error() -> EngineError {
    EngineError::new(
        "mcp_protocol",
        "The MCP peer returned an invalid frame or response.",
    )
}

fn worker_error() -> EngineError {
    EngineError::new(
        "mcp_worker",
        "The bundled MCP worker did not complete successfully.",
    )
}

fn integrity_error() -> EngineError {
    EngineError::new(
        "tool_integrity",
        "The MCP output did not match its result contract and digest.",
    )
}

fn frame(bytes: &[u8]) -> Result<Value, EngineError> {
    let line = bytes.strip_suffix(b"\n").ok_or_else(protocol_error)?;
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if bytes.len() > MAX_FRAME || line.iter().any(|byte| byte.is_ascii_control()) {
        return Err(protocol_error());
    }
    serde_json::from_slice(line).map_err(|_| protocol_error())
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    pending: Option<u64>,
}

impl Client {
    fn spawn(executable: &Path, work: &Path) -> Result<Self, EngineError> {
        let mut child = Command::new(executable)
            .arg("internal-csv-mcp")
            .current_dir(work)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(io_error)?;
        let input = child.stdin.take().ok_or_else(worker_error)?;
        let output = child.stdout.take().ok_or_else(worker_error)?;
        Ok(Self {
            child,
            input: Some(input),
            output: BufReader::new(output),
            pending: None,
        })
    }

    async fn send(&mut self, value: Value) -> Result<(), EngineError> {
        let mut bytes = serde_json::to_vec(&value).map_err(|_| protocol_error())?;
        bytes.push(b'\n');
        if bytes.len() > MAX_FRAME {
            return Err(protocol_error());
        }
        self.input
            .as_mut()
            .ok_or_else(worker_error)?
            .write_all(&bytes)
            .await
            .map_err(io_error)
    }

    async fn request(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, EngineError> {
        self.pending = Some(id);
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        let mut bytes = Vec::new();
        (&mut self.output)
            .take(MAX_FRAME as u64)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(io_error)?;
        self.pending = None;
        let message = frame(&bytes)?;
        if message["jsonrpc"] != "2.0" || message["id"] != id || message.get("error").is_some() {
            return Err(protocol_error());
        }
        message
            .get("result")
            .filter(|result| result.is_object())
            .cloned()
            .ok_or_else(protocol_error)
    }

    async fn initialize(&mut self, capability: &str) -> Result<(), EngineError> {
        let init = self
            .request(
                1,
                "initialize",
                json!({
                    "protocolVersion":PROTOCOL,
                    "capabilities":{},
                    "clientInfo":{"name":"athena-core","version":env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        if init["protocolVersion"] != PROTOCOL
            || init["serverInfo"]["name"] != SERVER
            || init["serverInfo"]["version"] != VERSION
            || !init["capabilities"][capability].is_object()
        {
            return Err(protocol_error());
        }
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await
    }

    async fn exchange(&mut self, column: Option<&str>) -> Result<FileReceipt, EngineError> {
        self.initialize("tools").await?;
        let listed = self.request(2, "tools/list", json!({})).await?;
        let expected = tool();
        let advertised = &listed["tools"][0];
        if http_mcp::tool_schema_sha256(&advertised["inputSchema"], advertised.get("outputSchema"))
            != http_mcp::tool_schema_sha256(&expected["inputSchema"], expected.get("outputSchema"))
        {
            return Err(http_mcp::schema_changed());
        }
        if listed["tools"] != json!([expected]) || listed.get("nextCursor").is_some() {
            return Err(protocol_error());
        }
        let args = column.map_or_else(|| json!({}), |column| json!({"column":column}));
        let output = self
            .request(3, "tools/call", json!({"name":TOOL,"arguments":args}))
            .await?;
        if output["isError"] == true {
            return Err(EngineError::new(
                "invalid_csv",
                "The CSV tool rejected the granted input or column.",
            ));
        }
        if output
            .get("isError")
            .is_some_and(|value| !value.is_boolean())
            || !http_mcp::schema::matches(&expected["outputSchema"], &output["structuredContent"])?
        {
            return Err(integrity_error());
        }
        let receipt = serde_json::from_value(output["structuredContent"].clone())
            .map_err(|_| integrity_error())?;
        self.shutdown().await?;
        Ok(receipt)
    }

    async fn shutdown(&mut self) -> Result<(), EngineError> {
        drop(self.input.take());
        if !self.child.wait().await.map_err(io_error)?.success() {
            return Err(worker_error());
        }
        Ok(())
    }

    async fn abort(&mut self) {
        if let Some(id) = self.pending.filter(|id| *id != 1) {
            let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                "params":{"requestId":id,"reason":"Host cancelled the request"}});
            let _ = tokio::time::timeout(Duration::from_millis(50), self.send(notification)).await;
        }
        drop(self.input.take());
        let _ = self.child.kill().await;
    }
}

async fn content_operation(
    executable: &Path,
    request: content::Request<'_>,
    deadline: Duration,
    cancel: CancellationToken,
) -> Result<Value, EngineError> {
    let (method, params) = request.rpc()?;
    if params.to_string().len() > MAX_FRAME - 128 {
        return Err(EngineError::new(
            "mcp_invalid_input",
            "The MCP parameters exceed the stdio frame limit.",
        ));
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let work = tempfile::Builder::new()
        .prefix("athena-mcp-")
        .tempdir()
        .map_err(io_error)?;
    let mut client = Client::spawn(executable, work.path())?;
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        result = tokio::time::timeout(deadline, async {
            client.initialize(request.capability()).await?;
            let result = request.validate(client.request(2, method, params).await?)?;
            if request.list_key().is_some() && result.get("nextCursor").is_some() {
                return Err(protocol_error());
            }
            client.shutdown().await?;
            Ok(result)
        }) => result.map_err(|_| timeout()).and_then(|result| result),
    };
    if result.is_err() {
        client.abort().await;
    }
    result
}

/// List the resources published by the trusted bundled worker.
pub async fn list_resources(
    executable: &Path,
    deadline: Duration,
    cancel: CancellationToken,
) -> Result<Value, EngineError> {
    content_operation(
        executable,
        content::Request::ListResources,
        deadline,
        cancel,
    )
    .await
}

/// Read the selected bundled resource in the worker's private workspace.
pub async fn read_resource(
    executable: &Path,
    uri: &str,
    deadline: Duration,
    cancel: CancellationToken,
) -> Result<Value, EngineError> {
    content_operation(
        executable,
        content::Request::ReadResource(uri),
        deadline,
        cancel,
    )
    .await
}

/// List the prompts published by the trusted bundled worker.
pub async fn list_prompts(
    executable: &Path,
    deadline: Duration,
    cancel: CancellationToken,
) -> Result<Value, EngineError> {
    content_operation(executable, content::Request::ListPrompts, deadline, cancel).await
}

/// Retrieve the selected bundled prompt with an object of string arguments.
pub async fn get_prompt(
    executable: &Path,
    name: &str,
    arguments: &Value,
    deadline: Duration,
    cancel: CancellationToken,
) -> Result<Value, EngineError> {
    content_operation(
        executable,
        content::Request::GetPrompt(name, arguments),
        deadline,
        cancel,
    )
    .await
}

/// Runs only the bundled stdio worker. Hosts supply the path to the trusted
/// Athena CLI executable and bytes from the already authorized input edition.
pub async fn calculate_csv(
    executable: &Path,
    input: &[u8],
    column: Option<&str>,
    deadline: Duration,
    cancel: CancellationToken,
) -> Result<CsvRun, EngineError> {
    csv::check_args(column)?;
    if !(1..=csv::MAX_INPUT).contains(&input.len()) {
        return Err(EngineError::new(
            "invalid_csv",
            "CSV input size is invalid.",
        ));
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let work = tempfile::Builder::new()
        .prefix("athena-mcp-")
        .tempdir()
        .map_err(io_error)?;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(work.path().join(INPUT))
        .and_then(|mut file| file.write_all(input))
        .map_err(io_error)?;
    let mut client = Client::spawn(executable, work.path())?;
    let exchange = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        result = tokio::time::timeout(deadline, client.exchange(column)) => result.map_err(|_| timeout()).and_then(|result| result),
    };
    let receipt = match exchange {
        Ok(receipt) => receipt,
        Err(error) => {
            client.abort().await;
            return Err(error);
        }
    };
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let path = work.path().join(OUTPUT);
    let metadata = fs::symlink_metadata(&path).map_err(io_error)?;
    if receipt.filename != OUTPUT || !metadata.is_file() || metadata.len() > csv::MAX_RESULT as u64
    {
        return Err(integrity_error());
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(io_error)?
        .take(csv::MAX_RESULT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > csv::MAX_RESULT || digest(&bytes) != receipt.sha256 {
        return Err(integrity_error());
    }
    let result: csv::Summary = serde_json::from_slice(&bytes).map_err(|_| integrity_error())?;
    if result.row_count != receipt.row_count || !result.conforms(column) {
        return Err(integrity_error());
    }
    Ok(CsvRun {
        bytes,
        sha256: receipt.sha256,
        row_count: receipt.row_count,
    })
}

fn run_worker_tool(params: &Value) -> Result<Value, EngineError> {
    let args = params["arguments"].as_object().ok_or_else(protocol_error)?;
    if params["name"] != TOOL || args.keys().any(|key| key != "column") {
        return Err(protocol_error());
    }
    let column = args
        .get("column")
        .map(|column| column.as_str().ok_or_else(protocol_error))
        .transpose()?;
    csv::check_args(column)?;
    let mut bytes = Vec::new();
    File::open(INPUT)
        .map_err(io_error)?
        .take(csv::MAX_INPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    let summary = csv::calculate(&bytes, column)?;
    let mut bytes = serde_json::to_vec(&summary).map_err(|_| integrity_error())?;
    bytes.push(b'\n');
    if bytes.len() > csv::MAX_RESULT {
        return Err(integrity_error());
    }
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(OUTPUT)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(io_error)?;
    let receipt = json!({"filename":OUTPUT,"rowCount":summary.row_count,"sha256":digest(&bytes)});
    Ok(json!({"content":[{"type":"text","text":receipt.to_string()}],"structuredContent":receipt}))
}

#[derive(PartialEq, Eq)]
enum Phase {
    New,
    Initializing,
    Ready,
}

/// Entry point for the fixed bundled worker. It can access just the two
/// contracted basenames in the private directory staged by the CLI.
pub fn serve_csv_worker(
    mut input: impl BufRead,
    mut output: impl Write,
) -> Result<(), EngineError> {
    let mut phase = Phase::New;
    loop {
        let mut bytes = Vec::new();
        if Read::take(&mut input, MAX_FRAME as u64)
            .read_until(b'\n', &mut bytes)
            .map_err(io_error)?
            == 0
        {
            return Ok(());
        }
        let message = frame(&bytes)?;
        if message["jsonrpc"] != "2.0" {
            return Err(protocol_error());
        }
        let method = message["method"].as_str().ok_or_else(protocol_error)?;
        let id = &message["id"];
        if id.is_null() && message.get("id").is_none() {
            if method == "notifications/initialized" && phase == Phase::Initializing {
                phase = Phase::Ready;
            }
            continue;
        }
        let response = match method {
            "initialize" if phase == Phase::New => {
                phase = Phase::Initializing;
                json!({"result":{
                    "protocolVersion": PROTOCOL, "capabilities":{"tools":{},"resources":{},"prompts":{}},
                    "serverInfo":{"name":SERVER,"version":VERSION}
                }})
            }
            "ping" => json!({"result":{}}),
            "tools/list" if phase == Phase::Ready => json!({"result":{"tools":[tool()]}}),
            "resources/list" if phase == Phase::Ready => json!({"result":{"resources":[{
                "uri":RESOURCE_URI,"name":"CSV statistics contract","mimeType":"application/json"
            }]}}),
            "resources/read"
                if phase == Phase::Ready && message["params"]["uri"] == RESOURCE_URI =>
            {
                json!({"result":{"contents":[{"uri":RESOURCE_URI,"mimeType":"application/json","text":csv_catalog().to_string()}]}})
            }
            "prompts/list" if phase == Phase::Ready => {
                json!({"result":{"prompts":[{"name":PROMPT}]}})
            }
            "prompts/get"
                if phase == Phase::Ready
                    && message["params"]["name"] == PROMPT
                    && message["params"].get("arguments").is_none_or(|args| {
                        args.as_object().is_some_and(|args| args.is_empty())
                    }) =>
            {
                json!({"result":{"messages":[{"role":"user","content":{"type":"text",
                    "text":"Summarize the CSV statistics. Report numeric, missing and nonnumeric counts and describe the observed range and mean for each measured column."
                }}]}})
            }
            "resources/read" | "prompts/get" if phase == Phase::Ready => {
                json!({"error":{"code":-32602,"message":"Unknown resource, prompt, or arguments."}})
            }
            "tools/call" if phase == Phase::Ready => match run_worker_tool(&message["params"]) {
                Ok(result) => json!({"result":result}),
                Err(error) if error.code == "mcp_protocol" => {
                    json!({"error":{"code":-32602,"message":"Unexpected tool or arguments."}})
                }
                Err(error) => {
                    json!({"result":{"isError":true,"content":[{"type":"text","text":error.message}]}})
                }
            },
            _ => {
                json!({"error":{"code":-32601,"message":"Unsupported method or lifecycle phase."}})
            }
        };
        let mut response = response;
        response["jsonrpc"] = json!("2.0");
        response["id"] = id.clone();
        let response = serde_json::to_vec(&response).map_err(|_| worker_error())?;
        if response.len() >= MAX_FRAME {
            return Err(protocol_error());
        }
        output
            .write_all(&response)
            .and_then(|_| output.write_all(b"\n"))
            .and_then(|_| output.flush())
            .map_err(io_error)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn fixture(responses: &[(&str, Value)]) -> (tempfile::TempDir, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp-fixture");
        let mut script = String::from("#!/bin/sh\n[ \"${HOME+x}\" != x ] || exit 60\n");
        for (method, response) in responses {
            script.push_str(&format!(
                "IFS= read -r line || exit 61\ncase \"$line\" in *'\"method\":\"{method}\"'*) ;; *) exit 62 ;; esac\n"
            ));
            if !response.is_null() {
                script.push_str(&format!(
                    "printf '%s\\n' '{}'\n",
                    response.to_string().replace('\'', "'\\''")
                ));
            }
        }
        script.push_str("IFS= read -r line && exit 63\nexit 0\n");
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        (dir, path)
    }

    #[cfg(unix)]
    fn worker_reply(id: u64, result: Value) -> Value {
        json!({"jsonrpc":"2.0", "id":id, "result":result})
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_host_methods_consume_the_bundled_worker_contract() {
        let cases = [
            ("resources/list", json!({}), "resources"),
            ("resources/read", json!({"uri":RESOURCE_URI}), "contents"),
            ("prompts/list", json!({}), "prompts"),
            (
                "prompts/get",
                json!({"name":PROMPT,"arguments":{}}),
                "messages",
            ),
        ];
        let deadline = Duration::from_secs(2);
        let token = CancellationToken::new();
        for (method, params, field) in cases {
            let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize"});
            let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
            let request = json!({"jsonrpc":"2.0","id":2,"method":method,"params":params});
            let input = format!("{initialize}\n{ready}\n{request}\n");
            let mut out = Vec::new();
            serve_csv_worker(input.as_bytes(), &mut out).unwrap();
            let mut replies = out
                .split_inclusive(|&b| b == b'\n')
                .map(|line| frame(line).unwrap());
            let init = replies.next().unwrap();
            let reply = replies.next().unwrap();
            let (_fixture, executable) = fixture(&[
                ("initialize", init),
                ("notifications/initialized", Value::Null),
                (method, reply.clone()),
            ]);
            let result = match method {
                "resources/list" => list_resources(&executable, deadline, token.clone()).await,
                "resources/read" => {
                    read_resource(&executable, RESOURCE_URI, deadline, token.clone()).await
                }
                "prompts/list" => list_prompts(&executable, deadline, token.clone()).await,
                _ => get_prompt(&executable, PROMPT, &json!({}), deadline, token.clone()).await,
            }
            .unwrap();
            assert_eq!(result, reply["result"]);
            assert_eq!(result[field].as_array().unwrap().len(), 1);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_refuses_catalog_drift_and_malformed_structured_receipts() {
        let deadline = Duration::from_secs(2);
        let mut changed_tool = tool();
        changed_tool["outputSchema"]["properties"]["rowCount"]["minimum"] = json!(1);
        for (advertised, result, code) in [
            (changed_tool, Value::Null, "mcp_schema_changed"),
            (
                tool(),
                json!({"content":[],"structuredContent":{"filename":OUTPUT,"rowCount":"1","sha256":"0".repeat(64)}}),
                "tool_integrity",
            ),
            (tool(), json!({"content":[]}), "tool_integrity"),
        ] {
            let mut steps = vec![
                (
                    "initialize",
                    worker_reply(
                        1,
                        json!({"protocolVersion":PROTOCOL,"capabilities":{"tools":{}},"serverInfo":{"name":SERVER,"version":VERSION}}),
                    ),
                ),
                ("notifications/initialized", Value::Null),
                ("tools/list", worker_reply(2, json!({"tools":[advertised]}))),
            ];
            if !result.is_null() {
                steps.push(("tools/call", worker_reply(3, result)));
            }
            let (_fixture, executable) = fixture(&steps);
            let error = calculate_csv(
                &executable,
                b"a\n1\n",
                None,
                deadline,
                CancellationToken::new(),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.code, code);
        }
    }

    #[tokio::test]
    async fn stdio_rejects_control_characters_and_oversized_inputs_before_spawn() {
        let deadline = Duration::from_secs(2);
        for uri in [
            "athena://x/\nuri".to_owned(),
            "athena://x/%0Auri".to_owned(),
            "athena://x/".to_owned() + &"a".repeat(2048),
        ] {
            let error = read_resource(
                Path::new("missing-worker"),
                &uri,
                deadline,
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!(error.code, "mcp_invalid_input");
        }
        for payload in [
            b"{\"jsonrpc\":\t\"2.0\"}\n".as_slice(),
            b"{\"jsonrpc\":\"2.0\"}\0\n",
            b"{}",
            &vec![b' '; MAX_FRAME + 1],
        ] {
            assert!(frame(payload).is_err());
        }
        assert_eq!(frame(b"{}\r\n").unwrap(), json!({}));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_rejects_an_unterminated_full_frame_without_waiting_for_eof() {
        let (_fixture, executable) = fixture(&[]);
        fs::write(
            &executable,
            format!(
                "#!/bin/sh\nIFS= read -r line\nprintf '%s' '{}'\nexec /bin/sleep 60\n",
                "x".repeat(MAX_FRAME)
            ),
        )
        .unwrap();
        let result = list_resources(
            &executable,
            Duration::from_secs(2),
            CancellationToken::new(),
        )
        .await;
        assert_eq!(result.unwrap_err().code, "mcp_protocol");
    }

    #[test]
    fn negotiates_the_fixed_version_and_rejects_tools_before_initialized() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2000-01-01\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"arbitrary-tool\",\"arguments\":{}}}\n",
        );
        let mut output = Vec::new();
        serve_csv_worker(input.as_bytes(), &mut output).unwrap();
        let responses: Vec<Value> = output
            .split(|&b| b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(responses[0]["result"]["protocolVersion"], PROTOCOL);
        assert_eq!(responses[1]["error"]["code"], -32601);
        assert_eq!(responses[2]["result"]["tools"][0], tool());
        assert_eq!(responses[3]["error"]["code"], -32602);
        assert!(serve_csv_worker(vec![b' '; MAX_FRAME + 1].as_slice(), Vec::new()).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_and_timeout_reap_a_nonresponsive_mcp_process() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = tempfile::tempdir().unwrap();
        let worker = fixture.path().join("stalled-worker");
        fs::write(&worker, "#!/bin/sh\nexec /bin/sleep 60\n").unwrap();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
        for cancel_in_flight in [false, true] {
            let cancel = CancellationToken::new();
            let deadline = Duration::from_millis(if cancel_in_flight { 1000 } else { 40 });
            if cancel_in_flight {
                let token = cancel.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    token.cancel();
                });
            }
            let result = calculate_csv(&worker, b"x\n1\n", None, deadline, cancel).await;
            let error = result.err().unwrap();
            assert_eq!(
                error.code,
                if cancel_in_flight {
                    "cancelled"
                } else {
                    "tool_timeout"
                }
            );
        }
    }
}
