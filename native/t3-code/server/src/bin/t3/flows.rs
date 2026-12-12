use super::*;

#[derive(Subcommand)]
pub(super) enum Workflow {
    Start {
        workflow: String,
        #[arg(long, default_value = "{}")]
        input: String,
        #[arg(long)]
        key: String,
    },
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        workflow: Option<String>,
    },
    Show {
        run: String,
    },
    Resume {
        run: String,
    },
    Cancel {
        run: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Questions {
        #[arg(long)]
        kind: Option<String>,
    },
    Signal {
        value: String,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        wait: Option<String>,
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        channel: Option<String>,
        #[arg(long)]
        id: Option<String>,
    },
    Withdraw {
        #[arg(long)]
        run: String,
        #[arg(long)]
        wait: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Hooks,
    #[command(subcommand)]
    Store(Store),
}
#[derive(Subcommand)]
pub(super) enum Store {
    List,
    Set { key: String, value: String },
    Delete { key: String },
}

impl Client {
    pub(super) async fn workflow(&self, cmd: Workflow) -> Result<()> {
        let (method, input) = match cmd {
            Workflow::Start {
                workflow,
                input,
                key,
            } => {
                ensure!(!key.trim().is_empty(), "Pass a non-empty run key");
                let result = self
                    .call(
                        "workflows.start",
                        json!({"workflow":workflow,"payload":parse_value(&input)?,"key":key}),
                    )
                    .await?;
                self.print(&result, || s(&result, "runId").to_string());
                return Ok(());
            }
            Workflow::List {
                status,
                tag,
                subject,
                workflow,
            } => (
                "workflows.list",
                json!({"status":status,"tag":tag,"subject":subject,"workflow":workflow}),
            ),
            Workflow::Show { run } => ("workflows.get", json!({"runId":run})),
            Workflow::Resume { run } => ("workflows.resume", json!({"runId":run})),
            Workflow::Cancel { run, reason } => {
                ("workflows.cancel", json!({"runId":run,"reason":reason}))
            }
            Workflow::Withdraw { run, wait, reason } => (
                "workflows.withdraw",
                json!({"runId":run,"name":wait,"reason":reason}),
            ),
            Workflow::Signal {
                value,
                run,
                wait,
                workflow,
                channel,
                id,
            } => {
                ensure!(
                    matches!(
                        (
                            run.is_some(),
                            wait.is_some(),
                            workflow.is_some(),
                            channel.is_some()
                        ),
                        (true, true, false, false) | (false, false, true, true)
                    ),
                    "Use --run and --wait, or --workflow and --channel"
                );
                (
                    "workflows.signal",
                    json!({"runId":run,"wait":wait,"workflow":workflow,"channel":channel,"id":id,"value":parse_value(&value)?}),
                )
            }
            Workflow::Questions { kind } => {
                let all = self.call("workflows.list", json!({})).await?;
                self.data(&json!(
                    rows(&all, "questions")
                        .iter()
                        .filter(|q| kind.as_deref().is_none_or(|k| q["kind"] == k))
                        .collect::<Vec<_>>()
                ));
                return Ok(());
            }
            Workflow::Hooks => ("workflows.hooks", json!({})),
            Workflow::Store(Store::List) => ("workflows.storeList", json!({})),
            Workflow::Store(Store::Set { key, value }) => (
                "workflows.storeSet",
                json!({"key":key,"value":parse_value(&value)?}),
            ),
            Workflow::Store(Store::Delete { key }) => ("workflows.storeDelete", json!({"key":key})),
        };
        let result = self.call(method, input).await?;
        match method {
            "workflows.list" => self.data(&result["runs"]),
            "workflows.hooks" => self.data(&result["hooks"]),
            _ if !result.is_null() || self.json => self.data(&result),
            _ => (),
        }
        Ok(())
    }
}
