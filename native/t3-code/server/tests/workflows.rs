use serde_json::{Value, json};
use std::time::Duration;
use t3_server::{NativeHost, Options, Workspace};

async fn setup() -> (tempfile::TempDir, Options, NativeHost, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let project = NativeHost::default_project(&profile).unwrap();
    let opts = Options::new(project, profile);
    let host = NativeHost::start(opts.clone()).await.unwrap();
    let api = host.workspace();
    call(
        &api,
        "server.updateSettings",
        json!({"patch":{"workflowsEnabled":true}}),
    )
    .await;
    (dir, opts, host, api)
}
async fn call(api: &Workspace, method: &str, input: Value) -> Value {
    api.call(method, input)
        .await
        .unwrap_or_else(|e| panic!("{method}: {e}"))
}
async fn define(api: &Workspace, source: &str) {
    let result = call(
        api,
        "workflows.saveDefinition",
        json!({"name":"sample.ts","source":source}),
    )
    .await;
    assert_eq!(result["problems"], json!([]), "{result}");
}
async fn state(api: &Workspace, key: &Value, status: &str) -> Value {
    let mut last = Value::Null;
    let mut changed = api.revisions();
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            changed.borrow_and_update();
            last = call(api, "workflows.get", json!({"runId":key})).await;
            if last["run"]["status"] == status {
                return;
            }
            if last["run"]["status"] == "paused" {
                panic!("Paused unexpectedly: {last}");
            }
            changed.changed().await.unwrap();
        }
    })
    .await;
    assert!(result.is_ok(), "Expected {status}. Latest result {last}");
    last
}

#[tokio::test]
async fn journal_restores_questions_after_shutdown_without_repeating_store_updates() {
    let (_dir, opts, host, ui) = setup().await;
    let script = r#"
        const { workflow, step, ask, stop, title, subject, tags, store } = T3;
        const count = store.entry('count', Schema.Number);
        export default workflow('approve', {version:1,payload: Schema.Struct({name:Schema.String}),asks:{ship:'Deploy'}},
          Effect.fn(function* (payload: {name:string}) {
            yield* title('Release ' + payload.name);
            yield* subject('https://example.invalid/item');
            yield* tags(['build','deploy']);
            const n = yield* step('inc', {returns:Schema.Number}, Effect.gen(function*(){
              const previous = yield* count.get;
              const value = Option.getOrElse(previous, () => 0) + 1;
              yield* count.set(value);
              return value;
            }));
            const answer = yield* ask('ship',{kind:'ship',title:'Ship?',choices:[{value:'yes',requireReason:true},'no']});
            if (Option.isNone(answer) || answer.value.choice === 'no') return yield* stop('hold');
            return {count:n,reason:answer.value.reason};
          }));
    "#;
    define(&ui, script).await;
    assert!(
        ui.call(
            "workflows.saveDefinition",
            json!({"name":"../bad.ts","source":"bad"})
        )
        .await
        .is_err()
    );
    assert!(
        ui.call(
            "workflows.start",
            json!({"workflow":"approve","payload":{"name":42}})
        )
        .await
        .is_err()
    );
    let start = json!({"workflow":"approve","payload":{"name":"2.0"},"key":"version-2.0"});
    let result = call(&ui, "workflows.start", start.clone()).await;
    assert_eq!(call(&ui, "workflows.start", start).await, result);
    let key = &result["runId"];
    let waiting = state(&ui, key, "waiting").await;
    assert_eq!(waiting["questions"][0]["kind"], "ship");
    assert_eq!(waiting["run"]["title"], "Release 2.0");
    let counts = call(&ui, "workflows.counts", json!({})).await;
    assert_eq!(counts, json!({"total":1,"active":1,"needsYou":1}));
    assert_eq!(
        call(
            &ui,
            "workflows.about",
            json!({"subject":"https://example.invalid/item"})
        )
        .await["runs"][0]["runId"],
        *key
    );
    let invalid = call(
        &ui,
        "workflows.saveDefinition",
        json!({"name":"sample.ts","source":"export default ???"}),
    )
    .await;
    assert!(invalid["problems"][0]["message"].is_string());
    assert_eq!(
        call(&ui, "workflows.subscribe", json!({})).await["workflows"][0]["name"],
        "approve"
    );
    drop(ui);
    host.stop().await.unwrap();
    let host = NativeHost::start(opts).await.unwrap();
    let ui = host.workspace();
    assert!(
        ui.call(
            "workflows.answer",
            json!({"runId":key,"name":"ship","choice":"yes"})
        )
        .await
        .is_err()
    );
    assert!(
        ui.call(
            "workflows.answer",
            json!({"runId":key,"name":"ship","choice":"other"})
        )
        .await
        .is_err()
    );
    call(
        &ui,
        "workflows.answer",
        json!({"runId":key,"name":"ship","choice":"yes","reason":"ready"}),
    )
    .await;
    let doc = state(&ui, key, "completed").await;
    assert_eq!(doc["run"]["result"], json!({"count":1,"reason":"ready"}));
    assert_eq!(doc["steps"][0]["attempts"], 1);
    assert_eq!(
        call(&ui, "workflows.storeList", json!({})).await["count"],
        1
    );
    assert_eq!(call(&ui, "workflows.counts", json!({})).await["active"], 0);
    assert_eq!(
        call(
            &ui,
            "workflows.deleteDefinition",
            json!({"name":"sample.ts"})
        )
        .await["changed"],
        true
    );
    assert_eq!(
        call(&ui, "workflows.subscribe", json!({})).await["workflows"],
        json!([])
    );
    host.stop().await.unwrap();
}

#[tokio::test]
async fn children_wait_for_buffered_signals_and_pool_slots_are_released_on_cancel() {
    let (_dir, _opts, host, ui) = setup().await;
    define(&ui,r#"
        const { workflow, wait, invoke, sleep, within, ask } = T3;
        const review=workflow('review',{version:1,payload:Schema.Null},Effect.fn(function*(){
          const value=yield* wait('event',{channel:'green',returns:Schema.String});
          yield* sleep('cooldown', '50 ms');
          return value.value;
        }));
        workflow('parent',{version:2,payload:Schema.Null},Effect.fn(function*(){
          return (yield* invoke('child',review,null)).value;
        }));
        workflow('queue',{version:1,payload:Schema.Null},Effect.fn(function*(){
          const answer=yield* within('one',{limit:1}, ask('ask',{title:'Question',choices:['y','n']}));
          return answer.value.choice;
        }));
    "#).await;
    call(
        &ui,
        "workflows.signal",
        json!({"workflow":"review","channel":"green","value":"go"}),
    )
    .await;
    let parent = call(
        &ui,
        "workflows.start",
        json!({"workflow":"parent","payload":null}),
    )
    .await;
    let doc = state(&ui, &parent["runId"], "completed").await;
    assert_eq!(doc["run"]["result"], "go");
    assert_eq!(doc["children"][0]["status"], "completed");
    let mut keys = vec![];
    for _ in 0..2 {
        let row = call(
            &ui,
            "workflows.start",
            json!({"workflow":"queue","payload":null}),
        )
        .await;
        keys.push(row["runId"].clone());
    }
    let wait_for_question = |key: Value| {
        let api = ui.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(6), async {
                let mut revisions = api.revisions();
                loop {
                    revisions.borrow_and_update();
                    let doc = call(&api, "workflows.get", json!({"runId":key})).await;
                    if !doc["questions"][0].is_null() {
                        break;
                    }
                    revisions.changed().await.unwrap();
                }
            })
            .await
            .unwrap();
        }
    };
    wait_for_question(keys[0].clone()).await;
    let second = state(&ui, &keys[1], "waiting").await;
    assert_eq!(second["questions"], json!([]));
    call(&ui, "workflows.cancel", json!({"runId":keys[0]})).await;
    wait_for_question(keys[1].clone()).await;
    call(
        &ui,
        "workflows.answer",
        json!({"runId":keys[1],"name":"ask","choice":"y"}),
    )
    .await;
    assert_eq!(
        state(&ui, &keys[1], "completed").await["run"]["result"],
        "y"
    );
    host.stop().await.unwrap();
}

#[tokio::test]
async fn webhook_deduplicates_and_invalid_edits_keep_prior_version() {
    let (_dir, _, host, ui) = setup().await;
    call(&ui, "desktop.webhooks", json!({"enabled":true})).await;
    define(&ui,r#"
        const {workflow,webhook,WebhookRequest}=T3;
        workflow("hook",{version:1,payload:WebhookRequest,triggers:[webhook("build",{key:r=>JSON.parse(r.body).id})]},
          Effect.fn(function* (r) { return r.method; }));
    "#).await;
    let hooks = call(&ui, "workflows.hooks", json!({})).await;
    let url = hooks["hooks"][0]["url"].as_str().unwrap();
    let client = reqwest::Client::new();
    let post = || client.post(url).json(&json!({"id":"delivery1"})).send();
    let req = post().await.unwrap();
    assert_eq!(req.headers()["x-t3-hook-outcome"], "accepted");
    let key = &req.json::<Value>().await.unwrap()["deliveryId"];
    assert_eq!(state(&ui, key, "completed").await["run"]["result"], "POST");
    assert_eq!(
        post().await.unwrap().headers()["x-t3-hook-outcome"],
        "duplicate"
    );
    call(
        &ui,
        "server.updateSettings",
        json!({"patch":{"workflowsEnabled":false}}),
    )
    .await;
    assert_eq!(post().await.unwrap().status(), 404);
    host.stop().await.unwrap();
}
