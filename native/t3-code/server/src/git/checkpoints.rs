//! Private Git indexes for turn snapshots. Capturing never stages the user's
//! edits or moves a branch. A plain project can still have tracked repositories.
use super::*;
use crate::{
    Host,
    db::{self, Projection},
    worker::Turn,
};

mod rewind;

fn reference(thread: &str, run: &str, scope: &str, point: &str) -> String {
    let suffix = if scope.starts_with("root:") {
        point.to_string()
    } else {
        format!("{}/{point}", digest(scope))
    };
    format!(
        "refs/t3code/checkpoints/{}/{}/{suffix}",
        digest(thread),
        digest(run)
    )
}

fn capture(cwd: &Path, target: &str) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("index");
    let repo = Repo {
        cwd,
        index: Some(&path),
    };
    if repo.commit("HEAD").is_ok() {
        repo.run(&["read-tree", "HEAD"])?;
    } else {
        repo.run(&["read-tree", "--empty"])?;
    }
    repo.run(&["add", "--all", "--", "."])?;
    let tree = repo.run(&["write-tree"])?;
    repo.run(&["update-ref", target, &tree])?;
    Ok(())
}

pub(crate) struct Start {
    scopes: Vec<Scope>,
}
struct Scope {
    id: String,
    dir: PathBuf,
    tracked: Option<(PathBuf, String)>,
    before: String,
    after: String,
    git: bool,
}

fn diff_files(repo: &Repo<'_>, from: &str, to: &str) -> Result<Vec<Value>> {
    let stats = repo.run(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "-z",
        "--numstat",
        from,
        to,
        "--",
    ])?;
    let names = repo.run(&[
        "diff",
        "--no-ext-diff",
        "--no-renames",
        "-z",
        "--name-status",
        from,
        to,
        "--",
    ])?;
    let mut names = names.split_terminator('\0');
    let mut kinds = HashMap::new();
    while let (Some(code), Some(path)) = (names.next(), names.next()) {
        kinds.insert(
            path,
            match code {
                "A" => "added",
                "D" => "deleted",
                _ => "modified",
            },
        );
    }
    Ok(review::numstat(&stats).into_iter().map(|(add,del,name)|{
        json!({"path":name,"kind":kinds.get(name.as_str()).unwrap_or(&"modified"),"additions":add,"deletions":del})
    }).collect())
}

impl Start {
    fn collect(turn: &Turn) -> Result<Self> {
        let host = &turn.host;
        let root = turn.cwd.clone();
        let (project, managed) = host.database.read(|conn| {
            let p = Projection::load(conn, &turn.thread)?;
            let project = db::project(conn, required(&p.0["thread"], "projectId")?)?;
            let task = db::records::read(
                conn,
                "task-folders",
                root.to_str().context("Expected a UTF-8 path")?,
            )?;
            Ok((project, task))
        })?;
        let mut scopes = Vec::new();
        let mut seen = HashSet::new();
        let mut add = |dir: PathBuf, tracked: Option<(PathBuf, String)>| -> Result<()> {
            if !seen.insert(dir.clone()) {
                return Ok(());
            }
            let git =
                !host.state.starts_with(&dir) && Repo::new(&dir).root().as_deref() == Some(&dir);
            if !git && tracked.is_some() {
                return Ok(());
            }
            let id = if let Some((path, _)) = &tracked {
                format!(
                    "repo:{}:{}",
                    turn.thread,
                    digest(path.as_os_str().as_encoded_bytes())
                )
            } else {
                format!("root:{}", turn.thread)
            };
            let before = reference(&turn.thread, &turn.run, &id, "before");
            let after = reference(&turn.thread, &turn.run, &id, "after");
            if git {
                capture(&dir, &before).context("Could not capture the pre-turn workspace")?;
            }
            scopes.push(Scope {
                id,
                dir,
                tracked,
                before,
                after,
                git,
            });
            Ok(())
        };
        add(root.clone(), None)?;
        if let Some(layout) = managed {
            for entry in layout["repositories"].as_array().into_iter().flatten() {
                let dir = host
                    .roots
                    .resolve(Path::new(required(entry, "worktreePath")?))?;
                add(
                    dir,
                    Some((
                        PathBuf::from(required(entry, "repositoryPath")?),
                        required(entry, "name")?.into(),
                    )),
                )?;
            }
        } else if host.project_root(&project)? == root {
            for entry in project["trackedFolders"].as_array().into_iter().flatten() {
                if flag(entry, "discovered") {
                    continue;
                }
                let Ok(dir) = host.roots.resolve(Path::new(required(entry, "path")?)) else {
                    continue;
                };
                add(dir.clone(), Some((dir, required(entry, "name")?.into())))?;
            }
        }
        Ok(Self { scopes })
    }
}

impl Turn {
    pub(crate) async fn checkpoint_before(&self) -> Result<Start> {
        let turn = self.clone();
        tokio::task::spawn_blocking(move || Start::collect(&turn)).await?
    }

    pub(crate) async fn checkpoint_after(&self, start: Start) -> Result<()> {
        let (thread, run) = (self.thread.clone(), self.run.clone());
        let captured = tokio::task::spawn_blocking(move || {
            start
                .scopes
                .into_iter()
                .map(|scope| {
                    let files = if scope.git {
                        capture(&scope.dir, &scope.after)
                            .context("Could not capture the end-of-turn workspace")?;
                        diff_files(&Repo::new(&scope.dir), &scope.before, &scope.after)?
                    } else {
                        vec![]
                    };
                    Ok((scope, files))
                })
                .collect::<Result<Vec<_>>>()
        })
        .await??;
        self.update(move|p,_|{
            let root=format!("root:{thread}");
            let row=p.row("runs",&run)?;
            let ordinal=row["ordinal"].clone();
            let node=row["rootNodeId"].clone();
            let provider=row["providerThreadId"].clone();
            if let Some(n)=p.rows_mut("nodes").iter_mut().find(|n|n["id"]==node){n["checkpointScopeId"]=json!(root);}
            let at=now();
            for (index,(s,files)) in captured.into_iter().enumerate(){
                let key=id();
                let primary=s.tracked.is_none();
                if primary{
                    let row=p.rows_mut("runs").iter_mut().find(|r|r["id"]==run).context("Missing run")?;
                    row["checkpointId"]=json!(key);
                }
                let mut parent=p.rows("checkpoints").iter().rev().find(|c|c["scopeId"]==s.id).map(|c|c["id"].clone());
                if !p.rows("checkpointScopes").iter().any(|r|r["id"]==s.id){
                    let mut entry=json!({"id":s.id,"threadId":thread,"runId":null,"nodeId":node,
                        "parentScopeId":(!primary).then_some(&root),"providerThreadId":provider,"kind":if primary{"root_run"}else{"manual"},
                        "ordinalWithinParent":index,"advancesAppRunCount":primary,"cwd":s.dir,"createdAt":at});
                    if let Some((path,name))=&s.tracked{entry["label"]=json!(name);entry["repositoryPath"]=json!(path);}
                    p.add("checkpointScopes",entry);
                }
                if parent.is_none(){
                    let initial=id();
                    let mut baseline=json!({"id":initial,"threadId":thread,"scopeId":s.id,"runId":null,"nodeId":node,"parentCheckpointId":null,
                        "ordinalWithinScope":0,"appRunOrdinal":null,"ref":s.before,"status":"ready","files":[],"capturedAt":at});
                    if !s.git{baseline["conversationOnly"]=json!(true);}
                    p.add("checkpoints",baseline);
                    parent=Some(json!(initial));
                }
                let mut cp=json!({"id":key,"threadId":thread,"scopeId":s.id,"runId":run,
                    "nodeId":node,"parentCheckpointId":parent,"ordinalWithinScope":ordinal,"appRunOrdinal":ordinal,
                    "ref":s.after,"status":"ready","files":files,"capturedAt":at});
                if !s.git{cp["conversationOnly"]=json!(true);}
                p.add("checkpoints",cp);
                if !files.is_empty(){
                    let mut fields=json!({"type":"checkpoint","scopeId":s.id,"checkpointId":key,"files":files});
                    if let Some((_,name))=&s.tracked{fields["title"]=json!(name);}
                    p.item(&run,&key,"completed",fields)?;
                }
            }
            Ok(())
        }).await
    }
}

fn at<'a>(p: &'a Projection, scope: &str, ordinal: u64) -> Option<&'a Value> {
    p.rows("checkpoints").iter().rev().find(|cp| {
        cp["scopeId"] == scope
            && cp["status"] == "ready"
            && cp["ordinalWithinScope"]
                .as_u64()
                .is_some_and(|n| n <= ordinal)
    })
}

fn display_path(from: &Path, to: &Path) -> String {
    let Some(parent) = from.ancestors().find(|p| to.starts_with(p)) else {
        return to.display().to_string();
    };
    let back = from
        .strip_prefix(parent)
        .unwrap()
        .components()
        .map(|_| "..".into());
    back.chain(
        to.strip_prefix(parent)
            .unwrap()
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    )
    .collect::<Vec<String>>()
    .join("/")
}

impl Host {
    pub fn turn_diff(&self, input: &Value) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let from = input["fromTurnCount"].as_u64().unwrap_or(0);
        let to = input["toTurnCount"]
            .as_u64()
            .context("Missing end of turn range")?;
        ensure!(to >= from, "Invalid diff range");
        let (p, cwd) = self.database.read(|db| {
            let p = Projection::load(db, thread)?;
            let cwd = self.thread_cwd(db, &p)?;
            Ok((p, cwd))
        })?;
        let mut result = json!({"threadId":thread,"fromTurnCount":from,"toTurnCount":to,"diff":""});
        if from == to {
            return Ok(result);
        }
        let mut repositories = Vec::new();
        let mut budget = 8 * 1024 * 1024;
        for scope in p.rows("checkpointScopes") {
            let key = required(scope, "id")?;
            let Some(end) = at(&p, key, to) else {
                continue;
            };
            if flag(end, "conversationOnly")
                || end["ordinalWithinScope"].as_u64().unwrap_or_default() <= from
            {
                continue;
            }
            let Some(run) = end["runId"].as_str() else {
                continue;
            };
            let dir = self.roots.resolve(Path::new(required(scope, "cwd")?))?;
            let b = reference(thread, run, key, "after");
            ensure!(end["ref"] == b, "No local snapshot for this checkpoint");
            let a = if to == from + 1 {
                reference(thread, run, key, "before")
            } else if let Some(start) = at(&p, key, from) {
                required(start, "ref")?.to_owned()
            } else {
                let first = p
                    .rows("checkpoints")
                    .iter()
                    .find(|c| c["scopeId"] == key && c["runId"].is_string())
                    .context("No baseline")?;
                reference(thread, required(first, "runId")?, key, "before")
            };
            ensure!(
                a.starts_with("refs/t3code/checkpoints/"),
                "Untrusted checkpoint reference"
            );
            let mut args = vec!["diff", "--no-ext-diff", "--no-textconv"];
            if flag(input, "ignoreWhitespace") {
                args.push("-w");
            }
            args.extend([&a, &b, "--"]);
            let data = Repo::new(&dir).output(&args, &[], &[0])?;
            if data.is_empty() {
                continue;
            }
            let n = data.len().min(budget);
            let mut diff = String::from_utf8_lossy(&data[..n]).into_owned();
            budget -= n;
            if n < data.len() {
                diff.push_str("\n\n[truncated]");
            }
            if scope["repositoryPath"].is_string() {
                repositories.push(
                    json!({"name":scope["label"],"repositoryPath":scope["repositoryPath"],
                    "relativePath":display_path(&cwd,&dir),"diff":diff}),
                );
            } else {
                result["diff"] = json!(diff);
            }
            if budget == 0 {
                break;
            }
        }
        if !repositories.is_empty() {
            result["repositories"] = json!(repositories);
        }
        Ok(result)
    }
}
