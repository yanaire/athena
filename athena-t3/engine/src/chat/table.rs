//! Pin the exact table supplied in chat and delegate to Athena's CSV broker.
use super::*;
use athena_runtime::chat_tools::{csv, dispatch, Access, Tool};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    csv: Option<String>,
    source: Option<Selection>,
    column: Option<String>,
}

fn parse(input: &Value) -> Result<Table> {
    let table: Table = read(input)?;
    if !matches!((&table.csv,&table.source), (Some(csv),None) if (1..=32768).contains(&csv.len()))
        && !matches!((&table.csv, &table.source), (None, Some(_)))
    {
        return Err(invalid(
            "Use the exact UTF-8 CSV up to 32 KiB. Do not truncate or sample the data.",
        ));
    }
    athena_tooling::csv::check_args(table.column.as_deref())?;
    Ok(table)
}

pub(super) fn preview(store: &DesktopStore, input: &Value) -> Result<String> {
    let table = parse(input)?;
    let column = table.column.as_deref().unwrap_or("전체").escape_debug();
    if let Some(selected) = table.source {
        let pin = selected.lookup(store, PROJECT, SESSION)?;
        return Ok(format!("선택한 CSV 원본으로 열별 통계를 계산할까요?\n버전 {} · {}바이트 · 열 {}\nSHA-256 {}\n원본은 이 연구에만 보관하고 요약 통계만 대화에 전달합니다.",pin.version,pin.size,column,pin.sha256));
    }
    let csv = table.csv.ok_or_else(|| invalid("No CSV."))?;
    Ok(format!("대화에서 전달된 CSV를 로컬에 저장하고 열별 통계를 계산할까요?\n{}바이트 · 열 {}\nSHA-256 {:x}\n첫 행 {}",
        csv.len(),column,Sha256::digest(&csv),csv.lines().next().unwrap_or_default().chars().take(160).collect::<String>().escape_debug()))
}

pub(super) async fn execute(
    store: &DesktopStore,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<(Value, Vec<Receipt>)> {
    check(cancel)?;
    let table = parse(input)?;
    let parameters = table
        .column
        .map_or_else(|| json!({}), |column| json!({"column":column}));
    let source = if let Some(selected) = table.source {
        selected.lookup(store, PROJECT, SESSION)?
    } else {
        store.publish_chat_attachment(
            PROJECT,
            SESSION,
            Publication {
                name: "observations.csv",
                media_type: "text/csv",
                bytes: table
                    .csv
                    .as_deref()
                    .ok_or_else(|| invalid("No CSV."))?
                    .as_bytes(),
            },
        )?
    };
    let digest = source.sha256.clone();
    let tool: Box<dyn Tool> = Box::new(csv::Csv {
        source,
        approve: Arc::new(Grant {
            plugin: Value::Null,
            selected: None,
            tool: csv::NAME.into(),
            parameters: parameters.clone(),
            used: AtomicBool::new(false),
        }),
    });
    let id = uuid::Uuid::new_v4().to_string();
    let receipt = dispatch::execute(
        Access {
            store,
            project: PROJECT,
            tools: &[tool],
        },
        dispatch::Invocation {
            session: SESSION,
            run: &id,
            name: csv::NAME,
            arguments: &parameters,
        },
        cancel,
        tokio::time::Instant::now() + Duration::from_secs(30),
    )
    .await?;
    Ok((
        json!({"sha256":digest,"statistics":receipt.result,"scope":"Exact submitted CSV, not independently sampled."}),
        receipt.editions,
    ))
}

#[tokio::test]
async fn typed_approval_pins_the_table_and_only_exports_statistics() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let body = |csv: &str| {
        json!({"thread":"lab-csv","action":"analyze_csv","input":{"csv":csv,"column":"score"}})
            .to_string()
    };
    let table = "group,score\na,2\nb,4\nc,\nd,absent\n";
    let first = handle(dir.clone(), body(table), String::new()).await;
    let digest = first["approval"]["digest"].as_str().unwrap();
    let changed = handle(dir.clone(), body("group,score\na,1"), digest.into()).await;
    assert!(changed["error"].is_string());
    let result = handle(dir.clone(), body(table), digest.into()).await;
    let stats = &result["measurements"]["statistics"]["statistics"][0];
    assert_eq!(stats["mean"], 3.0, "{result}");
    assert_eq!(stats["nonNumeric"], 1);
    assert_eq!(stats["missing"], 1);
    assert_eq!(result["saved"][0]["name"], "observations-analysis.json");
    assert!(outputs(&dir, "lab-csv", Some(("observations.csv", 1))).is_err());
}

#[tokio::test]
async fn large_selected_file_pins_exact_content_and_stays_private() {
    use crate::host::{Action, ResearchSession, Response, ToolCall};
    let tmp = tempfile::tempdir().unwrap();
    let session = ResearchSession::new(tmp.path(), "selected").unwrap();
    let csv = format!("time,score\n{}", "1,4\n2,8\n".repeat(5000));
    let sha = format!("{:x}", Sha256::digest(csv.as_bytes()));
    let upload =
        |input: Value| crate::attach_file(tmp.path().display().to_string(), input.to_string());
    let mut body = json!({"thread":session.thread(),"data":STANDARD.encode(csv.as_bytes()),"sha256":"invalid"});
    assert!(upload(body.clone()).await["error"].is_string());
    body["sha256"] = json!(sha);
    let registered = upload(body.clone()).await;
    assert_eq!(registered["size"], csv.len(), "{registered}");
    assert_eq!(upload(body.clone()).await, registered);
    body["action"] = json!("analyze_csv");
    assert!(upload(body).await["error"].is_string());
    assert!(session.outputs().await.unwrap().outputs.is_empty());
    let make = |input| ToolCall {
        action: Action::AnalyzeCsv,
        input,
    };
    let mut args = json!({"source":registered["source"],"column":"score"});
    let other = ResearchSession::new(tmp.path(), "another-thread").unwrap();
    assert!(other.request(make(args.clone())).await.is_err());
    assert!(session.request(make(json!({"csv":csv}))).await.is_err());
    let Response::Approval(approval) = session.request(make(args.clone())).await.unwrap() else {
        panic!()
    };
    assert!(approval.message.contains(&sha));
    args["csv"] = json!("score\n100");
    assert!(session.request(make(args)).await.is_err());
    let replacement = b"score\n100".to_vec();
    session
        .attach_csv(
            replacement.clone(),
            format!("{:x}", Sha256::digest(&replacement)),
        )
        .await
        .unwrap();
    let result = approval.accept().await.unwrap();
    assert_eq!(result["measurements"]["sha256"], sha);
    assert_eq!(
        result["measurements"]["statistics"]["statistics"][0]["mean"],
        6.0
    );
    assert!(outputs(tmp.path(), session.thread(), Some(("observations.csv", 1))).is_err());
    let signal = ToolCall {
        action: Action::Signal,
        input: json!({"source":registered["source"],"channels":["score"],"samplingHz":100,"unit":"mV"}),
    };
    let Response::Approval(approval) = session.request(signal).await.unwrap() else {
        panic!()
    };
    let result = approval.accept().await.unwrap();
    assert_eq!(result["status"], "completed", "{result}");
    assert!(!result.to_string().contains(&csv));
}
