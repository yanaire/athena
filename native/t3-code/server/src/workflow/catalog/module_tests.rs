use super::*;
use crate::{Options, Workspace};

const MAIN: &str = r#"
    import type { Subject } from "./types.ts";
    import { title } from "./helpers/index.ts";
    export default T3.workflow("review", {version:1, payload:Schema.Null},
      Effect.fn(function* () {
        const label: Subject = title("notes");
        yield* T3.ask("review", {title:label, choices:["yes","no"]});
        return label;
      }));
"#;

async fn review(ui: &Workspace, label: &str) -> Result<Value> {
    let key = ui
        .call(
            "workflows.start",
            json!({"workflow":"review","payload":null}),
        )
        .await?;
    ui.0.tick_workflows()?;
    let waiting = ui.call("workflows.get", key.clone()).await?;
    assert_eq!(waiting["run"]["status"], "waiting", "{waiting}");
    assert_eq!(waiting["questions"][0]["request"]["title"], label);
    Ok(key)
}
async fn approve(ui: &Workspace, key: Value, label: &str) -> Result<()> {
    ui.call(
        "workflows.answer",
        json!({"runId":key["runId"],"name":"review","choice":"yes"}),
    )
    .await?;
    ui.0.tick_workflows()?;
    let doc = ui.call("workflows.get", key).await?;
    assert_eq!(doc["run"]["status"], "completed", "{doc}");
    assert_eq!(doc["run"]["result"], label);
    Ok(())
}

#[tokio::test]
async fn helper_edits_recover_and_invalid_edits_replay_after_restart() -> Result<()> {
    // Scope the workflow directory override to this one fixture, including
    // when the caller normally works with a single definition file.
    let dir = tempfile::tempdir()?;
    const CHILD: &str = "T3_TEST_WORKFLOW_MODULES";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact","workflow::catalog::module_tests::helper_edits_recover_and_invalid_edits_replay_after_restart","--nocapture"])
            .env(CHILD, "1")
            .env_remove("T3CODE_WORKFLOWS")
            .env("HOME", dir.path())
            .env("USERPROFILE", dir.path())
            .env("T3CODE_DEV_MANAGED_POLICY_PATH",dir.path().join("no-policy.json"))
            .output()?;
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && out.contains("1 passed"),
            "{out} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        return Ok(());
    }
    assert!(std::env::var_os("T3CODE_WORKFLOWS").is_none());
    let project = dir.path().join("project");
    fs::create_dir(&project)?;
    let state = dir.path().join("profile");
    let helpers = state.join("workflows/helpers");
    let open = || {
        crate::server::open_control(
            Options::new(project.clone(), state.clone()),
            String::new(),
            &crate::auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    let ui = open()?;
    ui.call(
        "server.updateSettings",
        json!({"patch":{"workflowsEnabled":true}}),
    )
    .await?;
    let initial = ui
        .call(
            "workflows.saveDefinition",
            json!({"name":"review.ts","source":MAIN}),
        )
        .await?;
    assert!(
        initial["problems"][0]["message"]
            .as_str()
            .is_some_and(|e| e.contains("helpers/index.ts")),
        "{initial}"
    );
    let broken = ui.call("workflows.getDefinition", json!({})).await?;
    assert_eq!(ui.call("workflows.getDefinition", json!({})).await?, broken);
    fs::create_dir(&helpers)?;
    fs::write(
        helpers.join("index.ts"),
        "export { title } from './label.ts';",
    )?;
    let label = helpers.join("label.ts");
    fs::write(
        &label,
        "export function title(s:string) { return 'First ' + s; }",
    )?;
    let loaded = ui.call("workflows.getDefinition", json!({})).await?;
    assert_eq!(loaded["problems"], json!([]), "{loaded}");
    assert_ne!(broken["revision"], loaded["revision"]);
    assert_eq!(list(&loaded, "files").len(), 1);
    let first = review(&ui, "First notes").await?;
    approve(&ui, first, "First notes").await?;
    fs::write(helpers.join("untouched.ts"), "not valid TS {}")?;
    assert_eq!(ui.call("workflows.getDefinition", json!({})).await?, loaded);
    fs::write(
        &label,
        "export function title(s:string) { return 'Final ' + s; }",
    )?;
    let second = review(&ui, "Final notes").await?;
    fs::write(&label, "export const title = ???")?;
    let invalid = ui.call("workflows.getDefinition", json!({})).await?;
    assert!(
        invalid["problems"][0]["message"]
            .as_str()
            .is_some_and(|e| e.contains("helpers/label.ts")),
        "{invalid}"
    );
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    fs::remove_file(&label)?;
    let ui = crate::test_support::reopen_workspace(former, open).await?;
    approve(&ui, second, "Final notes").await?;
    fs::write(
        &label,
        "export function title(s:string) { return 'New ' + s; }",
    )?;
    let third = review(&ui, "New notes").await?;
    approve(&ui, third, "New notes").await
}

#[test]
fn sibling_helpers_and_legacy_snapshots() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let demo = r#"
        import * as helper from "./_helpers.ts";
        T3.workflow("demo", {version:1, payload:Schema.Null, returns:Schema.String, program:"not code"},
            () => Effect.succeed(helper.x));
    "#;
    let roots = BTreeMap::from([
        (
            "_helpers.ts".to_owned(),
            "export const x: string = 'ready';".to_owned(),
        ),
        ("demo.ts".to_owned(), demo.to_owned()),
    ]);
    let mut builder =
        modules::Builder::new(dir.path(), &roots, roots.values().map(String::len).sum());
    assert!(load_program("_helpers.ts", &mut builder)?.is_empty());
    let defs = load_program("demo.ts", &mut builder)?;
    assert!(defs[0].get("program").is_none());
    let catalog = Catalog {
        programs: builder.programs,
        ..Default::default()
    };
    let doc = journal::create(&defs[0], &Value::Null, None, "test")?;
    let mut j = journal::Journal::new(doc, json!({}), vec![]);
    catalog.runtime(&defs[0])?.execute(&mut j)?;
    assert_eq!(j.doc["run"]["result"], "ready");
    let legacy = json!({"program":"T3.workflow('legacy',{version:1,payload:Schema.Null},()=>Effect.succeed(1));"});
    assert_eq!(
        Catalog::default().runtime(&legacy)?.definitions()[0]["name"],
        "legacy"
    );
    assert!(runtime::Runtime::load("export default 42;").is_err());
    Ok(())
}
