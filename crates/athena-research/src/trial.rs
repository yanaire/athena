//! A bounded, resumable reproduction workflow for a preregistered numeric experiment.
use athena_core::{EngineError, Provider, Role};
use athena_providers::Ollama;
use athena_runtime::{run_bot_isolated, BotRunInput, CancellationToken, Limits};
use athena_storage::{publication::Receipt, BotDispatch, BotRole, DesktopStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

type Result<T> = std::result::Result<T, EngineError>;
fn invalid(msg: &str) -> EngineError {
    EngineError::new("invalid_trial", msg)
}
#[derive(Debug, Serialize, Deserialize)]
pub struct PlanInput {
    pub goal: String,
    pub units: String,
    pub synthetic: bool,
    pub values: Vec<f64>,
    pub expected_mean: f64,
    pub tolerance: f64,
    pub worker: String,
    pub reviewer: String,
    pub model: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emg_origin: Option<crate::emg::Origin>,
    pub id: String,
    pub input: PlanInput,
    pub worker_revision: i64,
    pub reviewer_revision: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Attempt {
    pub bot: String,
    pub revision: i64,
    pub session: String,
    pub run: String,
    pub task: String,
    pub call: String,
    pub result: Value,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Review {
    pub input: Receipt,
    pub worker: Attempt,
    pub reviewer: Attempt,
    pub reproduced: bool,
    pub hypothesis_supported: bool,
}
pub fn plan(store: &DesktopStore, project: &str, input: PlanInput) -> Result<Receipt> {
    plan_with_origin(store, project, input, None)
}
pub(crate) fn plan_with_origin(
    store: &DesktopStore,
    project: &str,
    input: PlanInput,
    emg_origin: Option<crate::emg::Origin>,
) -> Result<Receipt> {
    if input.worker == input.reviewer
        || input.values.is_empty()
        || input.values.len() > 128
        || input.goal.trim().is_empty()
        || input.goal.len() > 1000
        || input.units.trim().is_empty()
        || input.units.len() > 72
        || input.model.trim().is_empty()
        || input.model.len() > 256
        || !input.values.iter().all(|v| v.is_finite())
        || !input.expected_mean.is_finite()
        || !input.tolerance.is_finite()
        || input.tolerance < 0.0
    {
        return Err(invalid(
            "Choose distinct bots, finite samples and a bounded hypothesis.",
        ));
    }
    let worker = store.bot(project, &input.worker)?;
    let reviewer = store.bot(project, &input.reviewer)?;
    if !worker.enabled
        || !reviewer.enabled
        || worker.role != BotRole::Worker
        || reviewer.role != BotRole::Reviewer
    {
        return Err(invalid(
            "Choose an enabled worker and an independent reviewer.",
        ));
    }
    let spec = Plan {
        emg_origin,
        id: Uuid::new_v4().to_string(),
        input,
        worker_revision: worker.revision,
        reviewer_revision: reviewer.revision,
    };
    store.publish(
        project,
        "experiment-plan.json",
        "application/json",
        None,
        &serde_json::to_vec(&spec).map_err(|_| invalid("Invalid plan."))?,
    )
}

pub fn load_plan(store: &DesktopStore, project: &str, version: u64) -> Result<(Receipt, Plan)> {
    let (receipt, data) = store.publication(project, "experiment-plan.json", version)?;
    let spec = serde_json::from_slice(&data).map_err(|_| invalid("Invalid plan edition."))?;
    Ok((receipt, spec))
}

fn measurement_prompt(plan: &Plan) -> String {
    format!("Use descriptive_stats exactly once on the values {}. After receiving its result, report the mean. /no_think",json!(plan.input.values))
}

fn identify(plan: &Plan, reviewer: bool) -> (String, String, String) {
    let stage = if reviewer { "review" } else { "measure" };
    (
        format!("{}-{stage}", plan.id),
        format!("{}-{stage}-task", plan.id),
        format!("{}-{stage}-run", plan.id),
    )
}

fn measurement(
    store: &DesktopStore,
    project: &str,
    spec: &Plan,
    reviewer: bool,
) -> Result<Attempt> {
    let (session, task, run) = identify(spec, reviewer);
    let actor = store.bot_run(project, &session, &run)?;
    let (bot, revision, role) = if reviewer {
        (
            &spec.input.reviewer,
            spec.reviewer_revision,
            BotRole::Reviewer,
        )
    } else {
        (&spec.input.worker, spec.worker_revision, BotRole::Worker)
    };
    if actor.state != "run.completed"
        || actor.bot_id != *bot
        || actor.bot_revision != revision
        || actor.role != role
        || actor.task_id != task
    {
        return Err(invalid(
            "The completed run does not match its pinned role and task.",
        ));
    }
    let messages = store.bot_run_messages(project, &session, &run)?;
    let prompts: Vec<_> = messages
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| m.content.as_str())
        .collect();
    if prompts != [measurement_prompt(spec)]
        || !store.isolated_provider_run(project, &session, &run, None, &spec.input.model)?
    {
        return Err(invalid(
            "The recorded prompt or run context does not match the blinded protocol.",
        ));
    }
    // Compare as finite numbers, since an adapter can serialize 2 as either 2 or 2.0.
    let calls_all: Vec<_> = messages
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| &m.tool_calls)
        .collect();
    let only = calls_all
        .first()
        .filter(|_| calls_all.len() == 1)
        .ok_or_else(|| invalid("Expected one numeric tool execution for this trial."))?;
    let actual: Vec<f64> = serde_json::from_value(only.arguments["values"].clone())
        .map_err(|_| invalid("Missing measured samples."))?;
    if only.name != "descriptive_stats" || actual != spec.input.values {
        return Err(invalid(
            "The executed tool inputs differ from the frozen plan.",
        ));
    }
    let mut results = messages.iter().filter(|m| {
        m.role == Role::Tool
            && m.tool_call_id.as_deref() == Some(&only.id)
            && m.tool_name.as_deref() == Some("descriptive_stats")
    });
    let result: Value = serde_json::from_str(
        &results
            .next()
            .ok_or_else(|| invalid("Missing tool result."))?
            .content,
    )
    .map_err(|_| invalid("Malformed tool result."))?;
    if results.next().is_some()
        || result["mean"].as_f64().is_none()
        || result["count"].as_u64() != Some(actual.len() as u64)
    {
        return Err(invalid("Ambiguous or invalid tool result."));
    }
    Ok(Attempt {
        bot: bot.clone(),
        revision,
        session,
        run,
        task,
        call: only.id.clone(),
        result,
    })
}

pub fn assess(store: &DesktopStore, project: &str, version: u64) -> Result<(Plan, Review)> {
    let (input, plan) = load_plan(store, project, version)?;
    let worker = measurement(store, project, &plan, false)?;
    let reviewer = measurement(store, project, &plan, true)?;
    let reproduced = worker.result == reviewer.result;
    let supported = reproduced
        && (worker.result["mean"]
            .as_f64()
            .ok_or_else(|| invalid("Missing mean."))?
            - plan.input.expected_mean)
            .abs()
            <= plan.input.tolerance;
    Ok((
        plan,
        Review {
            input,
            worker,
            reviewer,
            reproduced,
            hypothesis_supported: supported,
        },
    ))
}

async fn perform(
    store: &DesktopStore,
    project: &str,
    plan: &Plan,
    reviewer: bool,
    provider: &dyn Provider,
    cancel: CancellationToken,
) -> Result<()> {
    let (session, task, run) = identify(plan, reviewer);
    let (bot, revision) = if reviewer {
        (&plan.input.reviewer, plan.reviewer_revision)
    } else {
        (&plan.input.worker, plan.worker_revision)
    };
    if store.bot(project, bot)?.revision != revision {
        return Err(invalid(
            "The bot profile changed after registration. Create a new plan.",
        ));
    }
    match store.require_session(project, &session) {
        Err(e) if e.code == "session_not_found" => {
            store.create_detached_session(
                project,
                &session,
                if reviewer {
                    "Independent reproduction"
                } else {
                    "Experiment measurement"
                },
            )?;
        }
        Err(e) => return Err(e),
        Ok(()) => {}
    }
    store.recover_session(project, &session)?;
    match store.bot_run(project,&session,&run){
        Ok(actor) if actor.state=="run.completed"=>return measurement(store,project,plan,reviewer).map(drop),
        Ok(_)=>return Err(invalid("This attempt is running or ended unsuccessfully. Inspect its journal before registering another trial.")),
        Err(e) if e.code=="bot_run_not_found"=>(),Err(e)=>return Err(e)
    }
    // Independent workspaces receive the same raw data. Neither prompt contains the expected or observed result.
    let msg = measurement_prompt(plan);
    match store.bot_task(project, &session, &task) {
        Err(e) if e.code == "delivery_not_found" => {
            store.dispatch_bot(BotDispatch {
                project,
                session: &session,
                bot,
                task: &task,
                body: &msg,
                source_run: None,
            })?;
        }
        Err(e) => return Err(e),
        Ok(existing)
            if existing.profile.id == *bot
                && existing.delivery.bot_revision == revision
                && existing.delivery.body == msg
                && existing.delivery.source_run.is_none() => {}
        Ok(_) => {
            return Err(invalid(
                "Existing delivery differs from the registered experiment.",
            ))
        }
    }
    let limits = Limits {
        max_rounds: 3,
        max_tokens: Some(4096),
        timeout: Duration::from_secs(90),
        ..Limits::default()
    };
    run_bot_isolated(
        store,
        provider,
        BotRunInput {
            project,
            session: &session,
            run: &run,
            task: &task,
            model: &plan.input.model,
        },
        &limits,
        cancel,
        |_| {},
    )
    .await?;
    measurement(store, project, plan, reviewer).map(drop)
}

pub async fn reproduce(
    store: &DesktopStore,
    project: &str,
    version: u64,
    endpoint: &str,
    cancel: CancellationToken,
) -> Result<Receipt> {
    reproduce_with_provider(store, project, version, &Ollama::new(endpoint)?, cancel).await
}

pub(crate) async fn reproduce_with_provider(
    store: &DesktopStore,
    project: &str,
    version: u64,
    provider: &dyn Provider,
    cancel: CancellationToken,
) -> Result<Receipt> {
    let (_, plan) = load_plan(store, project, version)?;
    perform(store, project, &plan, false, provider, cancel.child_token()).await?;
    perform(store, project, &plan, true, provider, cancel.child_token()).await?;
    let (_, review) = assess(store, project, version)?;
    store.publish(
        project,
        "verification.json",
        "application/json",
        Some((&review.reviewer.session, &review.reviewer.run)),
        &serde_json::to_vec(&review).map_err(|_| invalid("Invalid review."))?,
    )
}

pub fn board(store: &DesktopStore, project: &str, version: u64) -> Result<Value> {
    let (input, spec) = load_plan(store, project, version)?;
    let mut tasks = Vec::new();
    for reviewer in [false, true] {
        let (session, task, run) = identify(&spec, reviewer);
        let attempt = match store.bot_run(project, &session, &run) {
            Ok(receipt) => json!(receipt),
            Err(e) if e.code == "bot_run_not_found" => Value::Null,
            Err(e) => return Err(e),
        };
        tasks.push(json!({"session":session,"task":task,"depends_on":if reviewer{Some(identify(&spec,false).1)}else{None},"attempt":attempt}));
    }
    Ok(
        json!({"plan":input,"goal":spec.input.goal,"units":spec.input.units,"expected_mean":spec.input.expected_mean,"tolerance":spec.input.tolerance,"tasks":tasks,"books":store.book_history(project,version)?}),
    )
}

pub fn record_book(
    store: &DesktopStore,
    project: &str,
    version: u64,
    level: athena_storage::book::BookLevel,
    note: &str,
) -> Result<Value> {
    use athena_storage::book::BookLevel;
    let (input, plan) = load_plan(store, project, version)?;
    let evidence = match level {
        BookLevel::Observation => {
            json!({"plan":input,"worker":measurement(store,project,&plan,false)?})
        }
        BookLevel::Verified | BookLevel::Convention => {
            let (_, review) = assess(store, project, version)?;
            if !review.reproduced {
                return Err(invalid(
                    "Matching worker and independent reviewer results are required.",
                ));
            }
            json!(review)
        }
    };
    store.record_book_decision(project, version, level, &evidence, note)?;
    Ok(json!({"level":level.label(),"entries":store.book_history(project,version)?}))
}

/// Export a declarative procedure. Installing/enabling it is a separate operator decision.
pub fn method_package(store: &DesktopStore, project: &str, version: u64) -> Result<Receipt> {
    let history = store.book_history(project, version)?;
    if !history.iter().any(|entry| entry.level == "verified") {
        return Err(invalid(
            "Promote the reproduced method to verified knowledge before exporting it.",
        ));
    }
    let (plan, review) = assess(store, project, version)?;
    if !review.reproduced {
        return Err(invalid("The paired experiment must still reproduce."));
    }
    // Only host-generated IDs and digests enter the reusable instructions.
    let body=format!("Register a bounded array of finite numeric observations with its units, expected arithmetic mean and tolerance. Use separate Worker and Reviewer profiles. Run descriptive_stats on the pinned array in both isolated sessions. Compare the exact input vectors, counts and computed means before recording a verified method.

Native evidence: plan edition {} SHA-256 {}, worker run {}, reviewer run {}. Validation covers repeated execution of the same arithmetic implementation.",version,review.input.sha256,review.worker.run,review.reviewer.run);
    let id = format!("numeric-study-{}", plan.id);
    let package = json!({"schemaVersion":1,"id":id,"version":"1.0.0","name":"Paired numeric reproduction","description":"Reproduce a registered descriptive statistic with isolated research bots.","skills":[{"id":"paired-mean","name":"Paired mean reproduction","description":"Repeat the registered experiment and verify identical inputs and tool receipts.","version":"1.0.0","body":body,"roles":["parent","child"],"requiredCapabilities":["descriptive_stats"]}],"mcpServers":[]});
    store.publish(
        project,
        "verified-method.json",
        "application/json",
        Some((&review.reviewer.session, &review.reviewer.run)),
        &serde_json::to_vec(&package).map_err(|_| invalid("Invalid method package."))?,
    )
}
