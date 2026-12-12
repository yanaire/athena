use super::*;

#[derive(Subcommand)]
pub(super) enum Project {
    List,
    Add {
        path: PathBuf,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        track: Vec<PathBuf>,
    },
    Rename {
        project: String,
        title: String,
    },
    Remove {
        project: String,
        #[arg(long)]
        force: bool,
    },
}
#[derive(Subcommand)]
pub(super) enum Thread {
    List {
        #[arg(long, default_value = ".")]
        project: String,
    },
    Show {
        thread: String,
        #[arg(long, default_value_t = 10)]
        messages: usize,
    },
    Start {
        project: String,
        message: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        generate_title: bool,
        #[arg(long, requires = "model")]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, requires = "provider")]
        option: Vec<String>,
        #[arg(long)]
        worktree: Option<String>,
        #[arg(long, requires = "worktree")]
        branch: Option<String>,
        #[arg(long)]
        output_schema: Option<String>,
        #[arg(long)]
        wait: bool,
    },
    Send {
        thread: String,
        message: String,
        #[arg(long)]
        output_schema: Option<String>,
        #[arg(long)]
        wait: bool,
    },
    Stop {
        thread: String,
    },
}
fn schema(input: Option<&str>) -> Result<Value> {
    let Some(text) = input else {
        return Ok(Value::Null);
    };
    let value = if text.trim_start().starts_with('{') || text == "-" {
        parse_value(text)?
    } else {
        serde_json::from_slice(&std::fs::read(text).context("Cannot open the output schema")?)?
    };
    ensure!(value.is_object(), "Output schema must be a JSON object");
    Ok(value)
}

impl Client {
    pub(super) async fn shell(&self) -> Result<Value> {
        let mut out = self.call("orchestration.subscribeShell", json!({})).await?;
        Ok(out["snapshot"].take())
    }
    async fn lookup(&self, project: &str) -> Result<Value> {
        let shell = self.shell().await?;
        let projects = rows(&shell, "projects");
        if let Some(p) = projects.iter().find(|p| p["id"] == project) {
            return Ok(p.clone());
        }
        let path = folder(Path::new(project))?;
        projects
            .iter()
            .filter(|p| path.starts_with(s(p, "workspaceRoot")))
            .max_by_key(|p| s(p, "workspaceRoot").len())
            .cloned()
            .context("No matching project. Add it with t3 project add")
    }
    pub(super) async fn defaults(&self, project: &Value) -> Result<(Value, String)> {
        let config = self.call("server.getConfig", json!({})).await?;
        let settings = &config["settings"];
        let mut model = project["defaultModelSelection"].clone();
        if !model.is_object() {
            model = settings["defaultModelSelection"].clone();
        }
        if !model.is_object() {
            let provider = rows(&config, "providers")
                .iter()
                .find(|p| {
                    p["enabled"] != false && p["installed"] == true && !rows(p, "models").is_empty()
                })
                .or_else(|| rows(&config, "providers").first())
                .context("No provider configured")?;
            model =
                json!({"instanceId":provider["instanceId"],"model":provider["models"][0]["slug"]});
        }
        Ok((
            model,
            settings["defaultRuntimeMode"]
                .as_str()
                .unwrap_or("approval-required")
                .to_owned(),
        ))
    }

    pub(super) async fn project(&self, cmd: Project) -> Result<()> {
        let result = match cmd {
            Project::List => {
                self.data(&self.shell().await?["projects"]);
                return Ok(());
            }
            Project::Add { path, title, track } => {
                let path = folder(&path)?;
                let tracked = track
                    .iter()
                    .map(|p| folder(p))
                    .collect::<Result<Vec<_>>>()?;
                let item = self.call("host.openFolder", json!({"path":path})).await?;
                let key = &item["projectId"];
                for path in tracked {
                    self.call(
                        "host.trackFolder",
                        json!({"commandId":id(),"projectId":key,"path":path}),
                    )
                    .await?;
                }
                if let Some(title) = title {
                    self.call("projects.mutate",json!({"commandId":id(),"type":"project.update","projectId":key,"title":title})).await?;
                }
                item
            }
            Project::Rename { project, title } => {
                let p = self.lookup(&project).await?;
                self.call("projects.mutate",json!({"commandId":id(),"type":"project.update","projectId":p["id"],"title":title})).await?
            }
            Project::Remove { project, force } => {
                let p = self.lookup(&project).await?;
                ensure!(
                    p["id"] == project || p["workspaceRoot"] == json!(folder(Path::new(&project))?),
                    "Specify the project root to remove it"
                );
                self.call("projects.mutate",json!({"commandId":id(),"type":"project.delete","projectId":p["id"],"force":force})).await?
            }
        };
        self.print(&result, || {
            result["projectId"]
                .as_str()
                .or(result["id"].as_str())
                .unwrap_or("")
                .to_owned()
        });
        Ok(())
    }

    pub(super) async fn thread(&self, cmd: Thread) -> Result<ExitCode> {
        let message_id = id();
        let (thread, wait) = match cmd {
            Thread::List { project } => {
                let p = self.lookup(&project).await?;
                let shell = self.shell().await?;
                let items = rows(&shell, "threads")
                    .iter()
                    .filter(|t| t["projectId"] == p["id"])
                    .collect::<Vec<_>>();
                self.print(&json!(items), || {
                    items
                        .iter()
                        .map(|t| format!("{}\t{}\t{}", s(t, "id"), s(t, "status"), s(t, "title")))
                        .collect::<Vec<_>>()
                        .join("\n")
                });
                return Ok(ExitCode::SUCCESS);
            }
            Thread::Show { thread, messages } => {
                let data = self
                    .call(
                        "orchestration.getThreadProjection",
                        json!({"threadId":thread}),
                    )
                    .await?;
                let all = rows(&data, "messages");
                let recent = &all[all.len().saturating_sub(messages)..];
                self.print(
                    &json!({"thread":data["thread"],"messages":recent,"runs":data["runs"]}),
                    || {
                        let messages = recent
                            .iter()
                            .map(|m| format!("{}\n{}", s(m, "role"), s(m, "text")))
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        format!("{}\n\n{messages}", s(&data["thread"], "title"))
                    },
                );
                return Ok(ExitCode::SUCCESS);
            }
            Thread::Stop { thread } => {
                self.call(
                    "orchestration.dispatchCommand",
                    json!({"commandId":id(),"threadId":thread,"type":"thread.stop"}),
                )
                .await?;
                if self.json {
                    self.data(&json!({"threadId":thread,"stopped":true}));
                }
                return Ok(ExitCode::SUCCESS);
            }
            Thread::Start {
                project,
                message,
                title,
                generate_title,
                provider,
                model,
                option,
                worktree,
                branch,
                output_schema,
                wait,
            } => {
                let p = self.lookup(&project).await?;
                let text = read_text(&message)?;
                let (mut selection, runtime) = self.defaults(&p).await?;
                if let Some(instance) = provider {
                    selection = json!({"instanceId":instance,"options":{}});
                }
                if let Some(model) = model {
                    selection["model"] = json!(model);
                }
                for opt in option {
                    let (key, value) = opt.split_once('=').context("Use --option id=value")?;
                    ensure!(
                        !key.trim().is_empty() && !value.trim().is_empty(),
                        "Empty model option"
                    );
                    selection["options"][key] =
                        serde_json::from_str(value).unwrap_or_else(|_| json!(value));
                }
                let mut strategy = json!({"type":"root"});
                if let Some(base) = worktree {
                    strategy = json!({"type":"worktree","baseRef":base,"startFromOrigin":false});
                    if let Some(branch) = branch {
                        strategy["branch"] = json!(branch);
                    }
                }
                let title = title.unwrap_or_else(|| {
                    text.trim()
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(72)
                        .collect()
                });
                let thread = id();
                self.call("orchestration.launchThread",json!({"commandId":id(),"projectId":p["id"],"threadId":thread,
                    "creationSource":"server","title":title,"generateTitle":generate_title,"modelSelection":selection,
                    "workspaceStrategy":strategy,"interactionMode":"default","runtimeMode":runtime,
                    "initialMessage":{"messageId":message_id,"text":text,"attachments":[],"outputSchema":schema(output_schema.as_deref())?}})).await?;
                (thread, wait)
            }
            Thread::Send {
                thread,
                message,
                output_schema,
                wait,
            } => {
                self.call("orchestration.dispatchCommand",json!({"type":"message.dispatch","commandId":id(),"threadId":thread,
                    "creationSource":"server","messageId":message_id,"text":read_text(&message)?,"attachments":[],
                    "outputSchema":schema(output_schema.as_deref())?,"dispatchMode":{"type":"queue_after_active"}})).await?;
                (thread, wait)
            }
        };
        if !wait {
            self.print(&json!({"threadId":thread,"messageId":message_id}), || {
                thread
            });
            return Ok(ExitCode::SUCCESS);
        }
        loop {
            let response = self
                .call(
                    "host.wait",
                    json!({"threadId":thread,"messageId":message_id}),
                )
                .await?;
            if response["pending"] == true {
                continue;
            }
            let status = s(&response, "status");
            self.print(&response, || {
                response["reply"].as_str().unwrap_or(status).to_owned()
            });
            return Ok(ExitCode::from(match status {
                "completed" => 0,
                "waiting" => 2,
                _ => 1,
            }));
        }
    }
}
