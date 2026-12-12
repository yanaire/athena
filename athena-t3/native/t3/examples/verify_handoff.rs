//! Offline verification after migration. The web profile is no longer available.
#[path = "../tests/support/chat.rs"]
mod support;
use anyhow::{Context, Result, ensure};
use athena_t3_native::{
    Action, ToolCall,
    views::{Chart, Model, Paper, Shelf},
};
use rusqlite::{Connection, OpenFlags};
use serde_json::json;
use std::path::PathBuf;
use t3_server::{NativeHost, Options};

#[tokio::main]
async fn main() -> Result<()> {
    let fixture = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("temporary fixture directory")?,
    )
    .canonicalize()?;
    ensure!(
        fixture.join("codex.log").is_file() && fixture.join("project/manuscript.pdf").is_file(),
        "expected offline fixture"
    );
    let home = fixture.join("rust-home");
    ensure!(!fixture.join("home").exists() && !home.join("userdata/statev2.sqlite").exists());
    let saved = std::fs::read(fixture.join("saved.athenabook"))?;
    let book = athena_t3_native::Book::decode(&saved)?;
    ensure!(book.reading.page == 2 && book.reading.bookmarks.contains(&2));
    ensure!(book.bytes == std::fs::read(fixture.join("project/manuscript.pdf"))?);
    ensure!(book.reading.opened_at.is_some());
    println!("Restored the original PDF, page 2 and the bookmark from the browser shelf.");
    let db = home.join("t3-code.sqlite");
    let source = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let threads = source
        .prepare("SELECT id FROM threads WHERE summary->>'deletedAt' IS NULL")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(source);
    let options = Options::new(fixture.join("project"), home.clone());
    let host = NativeHost::start(options.clone()).await?;
    let initial = host.workspace().initial().clone();
    let project_id = initial["bootstrapProjectId"]
        .as_str()
        .context("project ID")?;
    let shelf = Shelf::new(&home, project_id)?;
    ensure!(shelf.entries()?.len() >= 2);
    let migrated = shelf.open(&book.reading.sha256)?;
    ensure!(migrated.reading().page == 2 && migrated.reading().bookmarks.contains(&2));
    let read = shelf.store(Paper::load("saved.athenabook", saved.clone())?)?;
    ensure!(read.reading().page == 2 && read.pages() >= 2 && read.reading().bookmarks.contains(&2));
    let mut rendered = 0;
    let mut found = None;
    let mut csv_thread = None;
    for thread in &threads {
        let view = athena_native_host::bind(host.workspace(), &home, thread).await?;
        let index = view.outputs().await?;
        if index.outputs.len() == 1 && index.outputs[0].name == "observations-analysis.json" {
            csv_thread = Some(thread.clone());
        }
        let Some(paper) = index.outputs.iter().find(|r| r.name == "manuscript.md") else {
            continue;
        };
        let manuscript = view.open(paper).await?;
        ensure!(manuscript.bytes.len() > 300 && manuscript.receipt == *paper);
        ensure!(index.contract_version == athena_t3_native::CONTRACT_VERSION);
        let text = std::str::from_utf8(&manuscript.bytes)?;
        ensure!(
            text.contains("+12.50 pp") && !text.contains("99.99%") && !text.contains("{{trial")
        );
        if std::env::var("ATHENA_TEST_LOCAL_APPS").as_deref() == Ok("1") {
            for name in [
                "AthenaModel.step",
                "AthenaModel.FCStd",
                "AthenaModel-verification.json",
                "rc_simulation.json",
                "rc_sweep.csv",
                "rc_response.svg",
            ] {
                let r = index
                    .outputs
                    .iter()
                    .find(|r| r.name == name)
                    .context("engineering output")?;
                let opened = view.open(r).await?;
                ensure!(opened.bytes.len() == r.size);
                let ctx = egui::Context::default();
                match name {
                    "AthenaModel.step" => {
                        let mut cad = Model::load(name, &opened.bytes)?;
                        let mut xyz = cad.size();
                        xyz.sort_by(f64::total_cmp);
                        ensure!(
                            xyz.iter()
                                .zip([26., 30., 48.])
                                .all(|(a, b)| (a - b).abs() < 0.1),
                            "STEP dimensions differ: {xyz:?}"
                        );
                        let frame = ctx.run(Default::default(), |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| cad.show(ui));
                        });
                        ensure!(frame.shapes.len() > 12);
                        rendered += 1;
                    }
                    "rc_simulation.json" | "rc_sweep.csv" => {
                        let mut chart = Chart::load(name, &opened.bytes)?;
                        let frame = ctx.run(Default::default(), |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| chart.show(ui));
                        });
                        ensure!(frame.shapes.len() > 10);
                        rendered += 1;
                    }
                    _ => {}
                }
            }
        }
        let proof = index
            .outputs
            .iter()
            .find(|r| r.name.ends_with("-verification_report.json"))
            .context("trial")?;
        let trial = view.open(proof).await?.trial.context("replay")?;
        ensure!(trial.reproduced && trial.supported && (trial.improvement - 0.125).abs() < 1e-7);
        ensure!(
            view.dispatch(
                "old-web-run",
                ToolCall {
                    action: Action::Resume,
                    input: json!({})
                }
            )
            .await
            .is_err()
        );
        found = Some((thread.clone(), index));
    }
    let (thread, index) = found.context("No web manuscript under the imported thread IDs.")?;
    host.stop().await?;
    if std::env::var("ATHENA_TEST_LOCAL_APPS").as_deref() == Ok("1") {
        ensure!(rendered == 3);
    }
    let restarted = NativeHost::start(options).await?;
    let view = athena_native_host::bind(restarted.workspace(), &home, &thread).await?;
    ensure!(view.outputs().await? == index);
    let reopened = Shelf::new(&home, project_id)?.open(&book.reading.sha256)?;
    ensure!(reopened.reading() == read.reading() && reopened.bytes() == book.bytes);
    println!(
        "Rendered {rendered} engineering views. Native bookshelf retained the original PDF and bookmark."
    );
    drop(view);
    if std::env::args().any(|value| value == "--native-turn") {
        continue_csv(
            restarted.workspace(),
            &home,
            &csv_thread.context("CSV conversation missing")?,
        )
        .await?;
    }
    restarted.stop().await?;
    println!(
        "Web → native T3 → restart passed. Matched manuscript and verified trial across {} outputs.",
        index.outputs.len()
    );
    Ok(())
}

async fn continue_csv(
    ui: t3_server::Workspace,
    home: &std::path::Path,
    thread: &str,
) -> Result<()> {
    let data = ui
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":thread}),
        )
        .await?;
    ensure!(data["thread"]["runtimeMode"] == "approval-required");
    let runs = data["runs"].as_array().context("runs")?.len();
    let source = data["messages"]
        .as_array()
        .context("messages")?
        .iter()
        .filter_map(|m| m["text"].as_str())
        .find_map(|text| {
            text.split_once("CSV-")
                .and_then(|(_, suffix)| suffix.get(..24))
        })
        .context("The imported user message did not contain the CSV pin.")?;
    ensure!(source.bytes().all(|ch| ch.is_ascii_hexdigit()));
    let peer = std::env::current_exe()?
        .parent()
        .and_then(|p| p.parent())
        .context("debug output")?
        .join(format!(
            "athena-offline-peer{}",
            std::env::consts::EXE_SUFFIX
        ));
    support::offline(&ui, &peer).await?;
    let view = athena_native_host::bind(ui.clone(), home, thread).await?;
    let before = view.outputs().await?;
    support::send(
        &ui,
        thread,
        json!({"type":"message.dispatch",
        "text":format!("이전한 CSV CSV-{source} 의 시간 열을 분석해 줘."),
        "messageId":uuid::Uuid::new_v4().to_string(),"attachments":[],
        "modelSelection":{"instanceId":"local-fixture","model":"test-model"},
        "dispatchMode":{"type":"start_immediately"}}),
    )
    .await?;
    let waiting = support::until(&ui, thread, runs, "waiting").await?;
    let request = waiting["runtimeRequests"]
        .as_array()
        .and_then(|rows| rows.last())
        .context("user approval")?;
    let item = waiting["turnItems"]
        .as_array()
        .and_then(|rows| rows.iter().find(|item| item["id"] == request["id"]))
        .context("Visible approval prompt")?;
    let prompt = item["prompt"].as_str().context("Approval text")?;
    ensure!(
        request["status"] == "pending"
            && request["kind"] == "athena"
            && item["type"] == "approval_request"
            && prompt.contains(source)
            && prompt.contains("time"),
        "Expected the exact CSV in a fresh approval."
    );
    ensure!(view.outputs().await? == before);
    support::send(
        &ui,
        thread,
        json!({"type":"runtime-request.respond","requestId":request["id"],"decision":"accept"}),
    )
    .await?;
    let done = support::until(&ui, thread, runs, "completed").await?;
    let assistant = done["messages"]
        .as_array()
        .and_then(|r| r.last())
        .context("assistant")?;
    ensure!(assistant["text"] == "기존 자료에서 시간 열 확인");
    let after = view.outputs().await?;
    ensure!(
        after.outputs.len() == 2
            && after.outputs[0] == before.outputs[0]
            && after.outputs[1].version == 2
    );
    println!(
        "A fresh native chat turn used the original 10,000-row selection only after approval. The second column analysis preserved the first edition."
    );
    Ok(())
}
