use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc, Mutex,
};

fn all_tools() -> BTreeMap<String, Pin> {
    grants(&catalog().map(|tool| tool["hash"].as_str().unwrap().to_owned())).unwrap()
}

fn job<'a>(tools: &'a BTreeMap<String, Pin>, inputs: &'a [Value]) -> CodeJob<'a> {
    CodeJob {
        runtime: Path::new(""),
        source: b"return null;",
        tools,
        inputs,
        timeout_ms: 5_000,
    }
}

fn request(job: &CodeJob<'_>, id: &str, args: Value) -> Value {
    let mut request = json!(job.tools[id]);
    request["args"] = args;
    request
}

fn csv_request(job: &CodeJob<'_>, text: &str) -> Value {
    request(job, CSV, json!({"csv": text}))
}

fn single(mut call: Value) -> Value {
    call["type"] = json!("call");
    call
}

fn batch(calls: impl Serialize) -> Value {
    json!({"type":"callBatch", "calls":calls})
}

async fn run_frames(
    commands: &[Value],
    job: &CodeJob<'_>,
    cancel: &CancellationToken,
    dispatch: &(impl Fn(&Pin, &Value) -> Result<Value, EngineError> + Sync),
) -> (Result<(Value, Vec<Trace>), EngineError>, Vec<Value>) {
    let mut source = READY.to_vec();
    for command in commands {
        source.extend(encode(command).unwrap());
        source.push(b'\n');
    }
    let mut replies = Vec::new();
    let result = exchange(
        &mut BufReader::new(source.as_slice()),
        &mut replies,
        job,
        cancel,
        dispatch,
    )
    .await
    .and_then(|result| result.ok_or_else(protocol));
    let replies = String::from_utf8(replies)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (result, replies)
}

#[tokio::test]
async fn protocol_runs_callbacks_in_parallel_and_replies_in_order() {
    let tools = all_tools();
    let job = job(&tools, &[]);
    let (finished_second, wait_second) = mpsc::channel();
    let wait_second = Mutex::new(wait_second);
    let first = csv_request(&job, "first");
    let (result, replies) = run_frames(
        &[
            batch([first.clone(), csv_request(&job, "second")]),
            single(csv_request(&job, "third")),
            json!({"type":"done", "value":"finished"}),
        ],
        &job,
        &CancellationToken::new(),
        &|_, args| {
            match args["csv"].as_str().unwrap() {
                "first" => wait_second
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap(),
                "second" => finished_second.send(()).unwrap(),
                _ => (),
            }
            Ok(args["csv"].clone())
        },
    )
    .await;
    let (output, traces) = result.unwrap();
    assert_eq!(output, "finished");
    assert_eq!(
        replies,
        [
            json!({"value":"first"}),
            json!({"value":"second"}),
            json!({"value":"third"})
        ]
    );
    assert_eq!(traces.len(), 3);
    assert_eq!(
        traces[0].arguments_sha256,
        digest(&encode(&first["args"]).unwrap())
    );
    assert_eq!(traces[1].result_sha256, digest(b"\"second\""));
}

#[tokio::test]
async fn protocol_rejects_entire_invalid_batch_before_dispatch() {
    let tools = all_tools();
    let edition = json!({"edition":"source.csv@1", "sha256":digest(b"x\n1\n")});
    let editions = [edition];
    let job = job(&tools, &editions);
    let valid = csv_request(&job, "x\n1\n");
    let mut cases = vec![
        (batch(Vec::<Value>::new()), "code_mode_batch_limit"),
        (batch(vec![valid.clone(); 5]), "code_mode_batch_limit"),
        (
            batch([valid.clone(), request(&job, CSV, json!({"csv":1}))]),
            "invalid_code_mode",
        ),
        (
            batch([
                valid.clone(),
                request(&job, CSV, json!({"csv":"x", "column":"x".repeat(257)})),
            ]),
            "invalid_code_mode",
        ),
        (
            batch([
                valid.clone(),
                csv_request(&job, &"x".repeat(ARGUMENT_BYTES - 9)),
            ]),
            "invalid_code_mode",
        ),
        (
            batch([
                valid.clone(),
                request(
                    &job,
                    READ,
                    json!({"edition": "other.csv@1", "sha256":editions[0]["sha256"]}),
                ),
            ]),
            "code_mode_edition_denied",
        ),
        (
            batch([
                valid.clone(),
                request(
                    &job,
                    READ,
                    json!({"edition": editions[0]["edition"], "sha256":digest(b"wrong")}),
                ),
            ]),
            "code_mode_edition_denied",
        ),
    ];
    for (key, value) in [
        ("id", json!("other")),
        ("version", json!(2)),
        ("hash", json!(digest(b"stale"))),
    ] {
        let mut stale = valid.clone();
        stale[key] = value;
        cases.push((batch([valid.clone(), stale]), "code_mode_tool_denied"));
    }
    for (frame, expected) in cases {
        let (result, replies) = run_frames(&[frame], &job, &CancellationToken::new(), &|_, _| {
            panic!("Preflight accepted an invalid batch.");
        })
        .await;
        assert_eq!(result.err().unwrap().code, expected);
        assert!(replies.is_empty());
    }
}

#[tokio::test]
async fn protocol_counts_individual_calls_across_frames_and_checks_bytes() {
    let tools = all_tools();
    let job = job(&tools, &[]);
    let call = csv_request(&job, &"x".repeat(ARGUMENT_BYTES - 10));
    let count = AtomicUsize::new(0);
    let dispatch = |_: &Pin, _: &Value| Ok(json!(count.fetch_add(1, Ordering::Relaxed)));
    let (result, replies) = run_frames(
        &[
            batch(vec![call.clone(); 4]),
            single(call.clone()),
            batch(vec![call.clone(); 2]),
            batch(vec![call.clone(); 2]),
        ],
        &job,
        &CancellationToken::new(),
        &dispatch,
    )
    .await;
    assert_eq!(result.err().unwrap().code, "code_mode_call_limit");
    assert_eq!(count.load(Ordering::Relaxed), 7);
    assert_eq!(replies.len(), 7);

    let (result, replies) = run_frames(
        &[batch(vec![call.clone(); 4]), single(call.clone())],
        &job,
        &CancellationToken::new(),
        &|_, _| Ok(json!("x".repeat(RESULT_BYTES - 13))),
    )
    .await;
    assert_eq!(result.err().unwrap().code, "code_mode_result_limit");
    assert_eq!(replies.len(), 4);

    let (result, replies) = run_frames(
        &[batch([call.clone(), call])],
        &job,
        &CancellationToken::new(),
        &|_, _| Ok(json!("x".repeat(RESULT_BYTES - 12))),
    )
    .await;
    assert_eq!(result.err().unwrap().code, "code_mode_result_limit");
    assert!(replies.is_empty());
}

#[tokio::test]
async fn protocol_discards_callbacks_after_cancellation_or_deadline() {
    let tools = all_tools();
    let mut job = job(&tools, &[]);
    let cancel = CancellationToken::new();
    let call = csv_request(&job, "x\n1\n");
    let frames = [batch([call.clone(), call])];
    let (result, replies) = run_frames(&frames, &job, &cancel, &|_, _| {
        cancel.cancel();
        Ok(Value::Null)
    })
    .await;
    assert_eq!(result.err().unwrap().code, "cancelled");
    assert!(replies.is_empty());

    job.timeout_ms = 10;
    let (result, replies) = run_frames(&frames, &job, &CancellationToken::new(), &|_, _| {
        thread::sleep(Duration::from_millis(20));
        Ok(Value::Null)
    })
    .await;
    assert_eq!(result.err().unwrap().code, "tool_timeout");
    assert!(replies.is_empty());
}

#[tokio::test]
#[ignore = "requires the pinned staged Wasmtime/QuickJS runtime"]
async fn real_quickjs_batches_pinned_tools_and_keeps_sequential_calls() {
    let runtime =
        std::path::PathBuf::from(std::env::var_os("ATHENA_TEST_ANALYSIS_RUNTIME").unwrap());
    let tools = all_tools();
    let text = b"x\n2\n4\n";
    let inputs = [json!({"edition":"source.csv@1","sha256":digest(text)})];
    let editions = BTreeMap::from([("source.csv@1".into(), (inputs[0].clone(), text.to_vec()))]);
    let source = br#"
const read = {...tools['athena.artifacts.read_file'], args:inputs[0]};
const csv = args => ({...tools['athena.analysis.csv_statistics'], args:{csv:args}});
if (arguments.length !== 3) throw new Error('Changed the sequential callback API.');
const [one, artifact, two, three] = await callBatch([csv('x\n9\n'), read, csv('x\n7\n'), csv('x\n5\n')]);
const four = await call(csv(artifact.text));
const rest = await callBatch([csv('x\n8\n'), csv('x\n6\n'), csv('x\n4\n')]);
return [one, two, three, four, ...rest].map(result => result.statistics[0].mean);
"#;
    let result = execute(
        CodeJob {
            runtime: &runtime,
            source,
            ..job(&tools, &inputs)
        },
        CancellationToken::new(),
        |pin, args| match pin.id.as_str() {
            READ => read_granted(args, &editions),
            CSV => summarize_csv(args),
            _ => panic!("Unexpected tool."),
        },
    )
    .await
    .unwrap();
    assert_eq!(result.value, json!([9, 7, 5, 3, 8, 6, 4]));
    assert!(result
        .calls
        .iter()
        .map(|trace| trace.pin.id.as_str())
        .eq([CSV, READ, CSV, CSV, CSV, CSV, CSV, CSV]));
}

#[tokio::test]
#[ignore = "requires the pinned staged Wasmtime/QuickJS runtime"]
async fn real_quickjs_rejects_a_stale_batch_before_any_callback() {
    let runtime =
        std::path::PathBuf::from(std::env::var_os("ATHENA_TEST_ANALYSIS_RUNTIME").unwrap());
    let tools = all_tools();
    let source = br#"
const valid = {...tools['athena.analysis.csv_statistics'], args:{csv:'x\n9\n'}};
return await callBatch([valid, {...valid, version:2}]);
"#;
    let result = execute(
        CodeJob {
            runtime: &runtime,
            source,
            ..job(&tools, &[])
        },
        CancellationToken::new(),
        |_, _| panic!("A stale batch reached dispatch."),
    )
    .await;
    assert_eq!(result.err().unwrap().code, "code_mode_tool_denied");
}
