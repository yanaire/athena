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

use crate::{cancelled, csv, digest, io_error, timeout};

const PROTOCOL: &str = "2025-06-18";
const SERVER: &str = "athena-measurements";
const VERSION: &str = "1.0.0";
const TOOL: &str = "calculate_csv";
const INPUT: &str = "input.csv";
const OUTPUT: &str = "statistics.json";
const MAX_FRAME: usize = 8192;
const CALL_ID: u64 = 3;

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
        }
    })
}

pub fn csv_catalog() -> Value {
    json!({
        "registryVersion":1, "protocol":PROTOCOL, "server":SERVER, "version":VERSION,
        "transport":"stdio", "resource":"immutable project CSV edition", "tool":tool()
    })
}

fn protocol_error() -> EngineError {
    EngineError::new(
        "mcp_protocol",
        "The bundled MCP worker returned an invalid response.",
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

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    call_pending: bool,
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
            call_pending: false,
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
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        let mut bytes = Vec::new();
        (&mut self.output)
            .take(MAX_FRAME as u64 + 1)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(io_error)?;
        if bytes.len() > MAX_FRAME || !bytes.ends_with(b"\n") {
            return Err(protocol_error());
        }
        let message: Value = serde_json::from_slice(&bytes).map_err(|_| protocol_error())?;
        if message["jsonrpc"] != "2.0" || message["id"] != id || message.get("error").is_some() {
            return Err(protocol_error());
        }
        message.get("result").cloned().ok_or_else(protocol_error)
    }

    async fn exchange(&mut self, column: Option<&str>) -> Result<FileReceipt, EngineError> {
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
            || !init["capabilities"]["tools"].is_object()
        {
            return Err(protocol_error());
        }
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        let listed = self.request(2, "tools/list", json!({})).await?;
        if listed["tools"] != json!([tool()]) || listed.get("nextCursor").is_some() {
            return Err(protocol_error());
        }
        self.call_pending = true;
        let args = column.map_or_else(|| json!({}), |column| json!({"column":column}));
        let output = self
            .request(CALL_ID, "tools/call", json!({"name":TOOL,"arguments":args}))
            .await?;
        self.call_pending = false;
        if output["isError"] == true {
            return Err(EngineError::new(
                "invalid_csv",
                "The CSV tool rejected the granted input or column.",
            ));
        }
        let receipt = serde_json::from_value(output["structuredContent"].clone())
            .map_err(|_| protocol_error())?;
        let result = self.shutdown().await?;
        if !result.success() {
            return Err(worker_error());
        }
        Ok(receipt)
    }

    async fn shutdown(&mut self) -> Result<std::process::ExitStatus, EngineError> {
        drop(self.input.take());
        self.child.wait().await.map_err(io_error)
    }

    async fn abort(&mut self) {
        if self.call_pending {
            let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                "params":{"requestId":CALL_ID,"reason":"Host cancelled the request"}});
            let _ = tokio::time::timeout(Duration::from_millis(50), self.send(notification)).await;
        }
        drop(self.input.take());
        let _ = self.child.kill().await;
    }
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
        if Read::take(&mut input, MAX_FRAME as u64 + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(io_error)?
            == 0
        {
            return Ok(());
        }
        if bytes.len() > MAX_FRAME || !bytes.ends_with(b"\n") {
            return Err(protocol_error());
        }
        let message: Value = serde_json::from_slice(&bytes).map_err(|_| protocol_error())?;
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
                    "protocolVersion": PROTOCOL, "capabilities":{"tools":{}},
                    "serverInfo":{"name":SERVER,"version":VERSION}
                }})
            }
            "ping" => json!({"result":{}}),
            "tools/list" if phase == Phase::Ready => json!({"result":{"tools":[tool()]}}),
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
        serde_json::to_writer(&mut output, &response).map_err(|_| worker_error())?;
        output
            .write_all(b"\n")
            .and_then(|_| output.flush())
            .map_err(io_error)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
