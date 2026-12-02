//! Bounded JSON callbacks from an offline QuickJS guest to operator-granted tools.

use super::{
    analysis::{bounded_stream, installed, IDENTITY, READY},
    cancelled, csv, digest,
    http_mcp::schema,
    io_error, timeout, Language,
};
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path, process::Stdio, thread, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

pub const READ: &str = "athena.artifacts.read_file";
pub const CSV: &str = "athena.analysis.csv_statistics";
pub const SOURCE_BYTES: usize = 16 * 1024;
pub const CALLS: usize = 8;
pub const ARGUMENT_BYTES: usize = 8 * 1024;
pub const RESULT_BYTES: usize = 128 * 1024;
const BATCH_CALLS: usize = 4;
const TOTAL_TOOL_BYTES: usize = 512 * 1024;
const SUMMARY_BYTES: usize = 32 * 1024;
const FRAME_BYTES: usize = SUMMARY_BYTES + 1024;
const BRIDGE: &str = include_str!("code_mode_bridge.mjs");

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub id: String,
    pub version: u64,
    pub hash: String,
}

pub struct CodeJob<'a> {
    pub runtime: &'a Path,
    pub source: &'a [u8],
    pub tools: &'a BTreeMap<String, Pin>,
    pub inputs: &'a [Value],
    pub timeout_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trace {
    #[serde(flatten)]
    pin: Pin,
    arguments_sha256: String,
    result_sha256: String,
    result_bytes: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeResult {
    pub value: Value,
    pub calls: Vec<Trace>,
    pub source_sha256: String,
    pub runtime: &'static str,
    pub helper_sha256: String,
    pub guest_sha256: String,
    pub bridge_sha256: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Frame {
    Call(Call),
    #[serde(rename = "callBatch")]
    Batch {
        calls: Vec<Call>,
    },
    Done {
        value: Value,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: String,
    version: u64,
    hash: String,
    args: Value,
}

struct PreparedCall<'a> {
    pin: &'a Pin,
    args: Value,
    arguments_sha256: String,
}

fn error(code: &'static str, message: &str) -> EngineError {
    EngineError::new(code, message)
}

fn invalid() -> EngineError {
    error(
        "invalid_code_mode",
        "Expected a bounded QuickJS body and exact Code Mode tool grants.",
    )
}

fn protocol() -> EngineError {
    error(
        "code_mode_protocol",
        "The guest returned an invalid or incomplete Code Mode frame.",
    )
}

fn denied_edition() -> EngineError {
    error(
        "code_mode_edition_denied",
        "The operation requires a granted edition and its exact digest.",
    )
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, EngineError> {
    serde_json::to_vec(value).map_err(|_| protocol())
}

pub fn catalog() -> [Value; 2] {
    let mut csv = json!({
        "id": CSV, "version": 1,
        "description": "Compute the native CSV summary for UTF-8 text and one optional column.",
        "inputSchema": {
            "type":"object","required":["csv"],"additionalProperties":false,
            "properties":{"csv":{"type":"string"},"column":{"type":"string","maxLength":256}}
        },
        "outputSchema": {
            "type":"object","required":["schemaVersion","rowCount","columns","statistics"],
            "additionalProperties":false,
            "properties":{"schemaVersion":{"type":"integer"},"rowCount":{"type":"integer"},
                "columns":{"type":"array","items":{"type":"string"}},"statistics":{"type":"array"}}
        }
    });
    csv["hash"] = Value::String(digest(csv.to_string().as_bytes()));
    [super::read_contract(), csv]
}

pub fn grants(hashes: &[String]) -> Result<BTreeMap<String, Pin>, EngineError> {
    if !(1..=2).contains(&hashes.len()) {
        return Err(invalid());
    }
    let mut result = BTreeMap::new();
    let catalog = catalog();
    for requested in hashes {
        let found = catalog
            .iter()
            .find(|tool| tool["hash"] == *requested)
            .ok_or_else(|| {
                error(
                    "code_mode_stale_contract",
                    "Choose the exact current digest of a supported read-only Code Mode tool.",
                )
            })?;
        let pin = Pin {
            id: found["id"].as_str().ok_or_else(invalid)?.into(),
            version: found["version"].as_u64().ok_or_else(invalid)?,
            hash: requested.clone(),
        };
        if result.insert(pin.id.clone(), pin).is_some() {
            return Err(invalid());
        }
    }
    Ok(result)
}

/// Read only an exact edition which the operator explicitly granted to this job.
pub fn read_granted<T: Serialize>(
    arguments: &Value,
    editions: &BTreeMap<String, (T, Vec<u8>)>,
) -> Result<Value, EngineError> {
    let args = arguments
        .as_object()
        .filter(|args| args.len() == 2)
        .ok_or_else(denied_edition)?;
    let reference = args
        .get("edition")
        .and_then(Value::as_str)
        .ok_or_else(denied_edition)?;
    let sha = args
        .get("sha256")
        .and_then(Value::as_str)
        .ok_or_else(denied_edition)?;
    let (receipt, bytes) = editions.get(reference).ok_or_else(denied_edition)?;
    let text = super::pinned_text(bytes.clone(), sha).map_err(|_| denied_edition())?;
    Ok(json!({"receipt":receipt,"text":text}))
}

pub fn summarize_csv(input: &Value) -> Result<Value, EngineError> {
    let arguments = input.as_object().ok_or_else(invalid)?;
    if arguments
        .keys()
        .any(|key| !["csv", "column"].contains(&key.as_str()))
    {
        return Err(invalid());
    }
    let text = arguments
        .get("csv")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let column = arguments
        .get("column")
        .map(|value| value.as_str().ok_or_else(invalid))
        .transpose()?;
    let summary = csv::calculate(text.as_bytes(), column)?;
    if !summary.conforms(column) {
        return Err(error(
            "code_mode_invalid_intermediate",
            "The native CSV result failed its schema invariant.",
        ));
    }
    serde_json::to_value(summary).map_err(|_| protocol())
}

async fn line<R: AsyncRead + Unpin>(
    stream: &mut BufReader<R>,
) -> Result<Option<Vec<u8>>, EngineError> {
    let mut bytes = Vec::new();
    let count = (&mut *stream)
        .take(FRAME_BYTES as u64 + 1)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(io_error)?;
    if count == 0 {
        return Ok(None);
    }
    if count > FRAME_BYTES || bytes.last() != Some(&b'\n') {
        return Err(protocol());
    }
    Ok(Some(bytes))
}

fn prepare<'a>(
    call: Call,
    job: &CodeJob<'a>,
    contracts: &[Value],
) -> Result<PreparedCall<'a>, EngineError> {
    let pin = job
        .tools
        .get(&call.id)
        .filter(|pin| pin.version == call.version && pin.hash == call.hash)
        .ok_or_else(|| {
            error(
                "code_mode_tool_denied",
                "The guest requested an unavailable tool or stale contract.",
            )
        })?;
    let bytes = encode(&call.args)?;
    if !call.args.is_object() || bytes.len() > ARGUMENT_BYTES {
        return Err(invalid());
    }
    let contract = contracts
        .iter()
        .find(|contract| contract["id"] == pin.id)
        .ok_or_else(invalid)?;
    let conforms = schema::matches(&contract["inputSchema"], &call.args).map_err(|_| invalid())?;
    if pin.id == READ && (!conforms || !job.inputs.contains(&call.args)) {
        return Err(denied_edition());
    }
    if !conforms {
        return Err(invalid());
    }
    if pin.id == CSV {
        csv::check_args(call.args["column"].as_str())?;
    }
    Ok(PreparedCall {
        pin,
        args: call.args,
        arguments_sha256: digest(&bytes),
    })
}

fn invoke(
    calls: &[PreparedCall<'_>],
    cancel: &CancellationToken,
    dispatch: &(impl Fn(&Pin, &Value) -> Result<Value, EngineError> + Sync),
) -> Result<Vec<Value>, EngineError> {
    let run = |call: &PreparedCall<'_>| {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        dispatch(call.pin, &call.args)
    };
    if let [call] = calls {
        return Ok(vec![run(call)?]);
    }
    thread::scope(|scope| {
        let workers: Vec<_> = calls
            .iter()
            .map(|call| thread::Builder::new().spawn_scoped(scope, || run(call)))
            .collect();
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.map_err(io_error)?.join().map_err(|_| protocol())?)
            .collect();
        results.into_iter().collect()
    })
}

async fn exchange<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    frames: &mut BufReader<R>,
    replies: &mut W,
    job: &CodeJob<'_>,
    cancel: &CancellationToken,
    dispatch: &(impl Fn(&Pin, &Value) -> Result<Value, EngineError> + Sync),
) -> Result<Option<(Value, Vec<Trace>)>, EngineError> {
    let Some(ready) = line(frames).await? else {
        return Ok(None);
    };
    if ready != READY {
        return Err(protocol());
    }
    let deadline = Instant::now() + Duration::from_millis(job.timeout_ms);
    let contracts = catalog();
    let mut calls = Vec::new();
    let mut total_reply = 0;
    while let Some(input) = line(frames).await? {
        let frame: Frame = serde_json::from_slice(&input).map_err(|_| protocol())?;
        let requested = match frame {
            Frame::Done { value } => {
                if encode(&value)?.len() > SUMMARY_BYTES {
                    return Err(error(
                        "code_mode_output_limit",
                        "The guest exceeded its summary size limit.",
                    ));
                }
                if line(frames).await?.is_some() {
                    return Err(protocol());
                }
                return Ok(Some((value, calls)));
            }
            Frame::Call(call) => vec![call],
            Frame::Batch { calls } => calls,
        };
        if !(1..=BATCH_CALLS).contains(&requested.len()) {
            return Err(error(
                "code_mode_batch_limit",
                "A Code Mode batch requires between one and four calls.",
            ));
        }
        if calls.len() + requested.len() > CALLS {
            return Err(error(
                "code_mode_call_limit",
                "The guest exceeded its eight-call budget.",
            ));
        }
        let prepared = requested
            .into_iter()
            .map(|call| prepare(call, job, &contracts))
            .collect::<Result<Vec<_>, _>>()?;
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        let outcomes = invoke(&prepared, cancel, dispatch);
        // Let the current-thread host observe cancellation after synchronous callbacks.
        tokio::task::yield_now().await;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        let values = outcomes?;
        let mut encoded = Vec::with_capacity(values.len());
        for (call, value) in prepared.into_iter().zip(values) {
            let bytes = encode(&value)?;
            let mut reply = encode(&json!({"value":value}))?;
            total_reply += reply.len();
            if reply.len() + 1 > RESULT_BYTES || total_reply > TOTAL_TOOL_BYTES {
                return Err(error(
                    "code_mode_result_limit",
                    "Verified tool replies exceeded the guest's read budget.",
                ));
            }
            calls.push(Trace {
                pin: call.pin.clone(),
                arguments_sha256: call.arguments_sha256,
                result_sha256: digest(&bytes),
                result_bytes: bytes.len(),
            });
            reply.push(b'\n');
            encoded.push(reply);
        }
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        for reply in encoded {
            replies.write_all(&reply).await.map_err(io_error)?;
        }
    }
    Ok(None)
}

/// Dispatches bounded read-only callbacks. Active callbacks finish before
/// cancellation returns, and their replies are discarded if cancelled.
pub async fn execute(
    job: CodeJob<'_>,
    cancel: CancellationToken,
    dispatch: impl Fn(&Pin, &Value) -> Result<Value, EngineError> + Send + Sync,
) -> Result<CodeResult, EngineError> {
    if job.source.is_empty()
        || job.source.len() > SOURCE_BYTES
        || std::str::from_utf8(job.source).is_err()
        || !(1..=10_000).contains(&job.timeout_ms)
        || job.inputs.len() > 4
    {
        return Err(invalid());
    }
    let hashes: Vec<_> = job.tools.values().map(|pin| pin.hash.clone()).collect();
    if grants(&hashes)? != *job.tools {
        return Err(invalid());
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let runtime = installed(job.runtime, Language::QuickJs).await?;
    let root = tempfile::Builder::new()
        .prefix("athena-code-mode-")
        .tempdir()
        .map_err(io_error)?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).map_err(io_error)?;
    fs::create_dir(root.path().join("outputs")).map_err(io_error)?;
    let grant = encode(&json!({"tools":job.tools,"inputs":job.inputs}))?;
    if grant.len() > 8 * 1024 {
        return Err(invalid());
    }
    for (name, bytes) in [
        ("bridge.mjs", BRIDGE.as_bytes()),
        ("source.txt", job.source),
        ("grant.json", grant.as_slice()),
    ] {
        fs::write(workspace.join(name), bytes).map_err(io_error)?;
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let mut child = Command::new(&runtime.binary)
        .arg(&runtime.root)
        .args(["code", &job.timeout_ms.to_string(), "bridge.mjs", "--"])
        .current_dir(root.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(io_error)?;
    let mut replies = child.stdin.take().ok_or_else(protocol)?;
    let mut frames = BufReader::new(child.stdout.take().ok_or_else(protocol)?);
    let stderr = child.stderr.take().ok_or_else(protocol)?;
    let deadline = Duration::from_millis(32_000 + job.timeout_ms);
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        outcome = tokio::time::timeout(deadline, async {
            let (exchange, status, _) = tokio::try_join!(
                exchange(&mut frames, &mut replies, &job, &cancel, &dispatch),
                async { child.wait().await.map_err(io_error) },
                bounded_stream(stderr, 16 * 1024),
            )?;
            if status.code() == Some(124) { Err(timeout()) }
            else if !status.success() { Err(error("code_mode_guest_failed", "The bounded QuickJS execution did not complete.")) }
            else { exchange.ok_or_else(protocol) }
        }) => outcome.unwrap_or_else(|_| Err(timeout())),
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    let (value, calls) = result?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    Ok(CodeResult {
        calls,
        value,
        source_sha256: digest(job.source),
        runtime: IDENTITY,
        helper_sha256: runtime.helper_sha256,
        guest_sha256: runtime.guest_sha256,
        bridge_sha256: digest(BRIDGE.as_bytes()),
    })
}
