use super::*;
use crate::worker::Turn;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

fn key(path: &Path) -> Result<&str> {
    path.to_str().context("Expected a UTF-8 path")
}

fn common_anchor(project: &Path, folders: &[PathBuf]) -> Result<PathBuf> {
    let anchor = project
        .ancestors()
        .find(|dir| folders.iter().all(|p| p.starts_with(dir)))
        .context("Repositories must be on the same drive")?;
    Ok(anchor.to_owned())
}

fn checkout(source: &Path, dest: &Path, branch: &str, base: &str, primary: bool) -> Result<String> {
    let repo = Repo::new(source);
    repo.check_branch(branch)?;
    ensure!(
        repo.commit(&format!("refs/heads/{branch}")).is_err(),
        "Branch {branch} already exists in {}",
        label(source)
    );
    let commit = repo.commit(base).or_else(|error| {
        if primary {
            return Err(error);
        }
        repo.commit(&repo.default_ref().unwrap_or_else(|| "HEAD".to_owned()))
    })?;
    let parent = dest.parent().context("Missing checkout parent")?;
    fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()? == parent && !dest.is_symlink(),
        "Worktree destination contains a symbolic link"
    );
    let path = crate::git::local_path_arg(dest)?;
    if let Err(error) = repo.run(&["worktree", "add", "-b", branch, "--", path, &commit]) {
        return Err(error.context(format!("Cannot check out {branch} in {}", source.display())));
    }
    Ok(commit)
}

fn unlink_checkout(source: &Path, dest: &Path, branch: &str, oid: &str) {
    if let Ok(path) = crate::git::local_path_arg(dest) {
        let repo = Repo::new(source);
        let removed = repo.run(&["worktree", "remove", "--", path]);
        if removed.is_ok() {
            let deleted = repo.run(&["update-ref", "-d", &format!("refs/heads/{branch}"), oid]);
            #[cfg(test)]
            if deleted.is_err()
                && std::thread::current().name()
                    == Some(
                        "workspace::task_folder::tests::repository_selection_layout_approval_and_rollback",
                    )
            {
                eprintln!("Rollback branch deletion failed: {deleted:?}");
            }
            let _ = deleted;
        }
        #[cfg(test)]
        if removed.is_err()
            && std::thread::current().name()
                == Some(
                    "workspace::task_folder::tests::repository_selection_layout_approval_and_rollback",
                )
        {
            eprintln!("Rollback worktree removal failed: {removed:?}");
        }
    }
}

fn link_plain(src: &Path, dest: &Path, skip: &[PathBuf]) -> Result<()> {
    fs::create_dir_all(dest)?;
    for item in fs::read_dir(src)? {
        let item = item?;
        let source = item.path();
        let name = item.file_name();
        if name == ".git" || item.file_type()?.is_symlink() || skip.contains(&source) {
            continue;
        }
        let target = dest.join(name);
        if skip.iter().any(|path| path.starts_with(&source)) {
            link_plain(&source, &target, skip)?;
        } else if !target.try_exists()? {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&source, &target)?;
            #[cfg(windows)]
            {
                if item.file_type()?.is_dir() {
                    std::os::windows::fs::symlink_dir(source, target)?;
                } else {
                    std::os::windows::fs::symlink_file(source, target)?;
                }
            }
        }
    }
    Ok(())
}

struct Setup<'a> {
    host: &'a Host,
    turn: &'a Turn,
    progress: Value,
}

impl Setup<'_> {
    fn publish(&mut self, stage: &str, status: &str, phase: &str) -> Result<()> {
        self.progress["sequence"] =
            json!(self.progress["sequence"].as_u64().unwrap_or_default() + 1);
        self.progress["phase"] = json!(phase);
        if phase != "running" {
            self.progress["endedAt"] = json!(now());
        }
        if let Some(row) = self.progress["stages"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["id"] == stage)
        {
            if row["startedAt"].is_null() {
                row["startedAt"] = json!(now());
            }
            if status != "running" {
                row["endedAt"] = json!(now());
            }
            row["status"] = json!(status);
        }
        self.host
            .database
            .put("worktree-setup", &self.turn.thread, &self.progress)
    }

    fn check(&self) -> Result<()> {
        ensure!(
            !self.host.shutdown.is_cancelled()
                && self.host.database.read(|db| Ok(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox WHERE run=? AND started=1)",
                    [&self.turn.run],
                    |r| r.get::<_, bool>(0)
                )?))?,
            "Worktree setup cancelled"
        );
        Ok(())
    }

    fn script(&self, command: &str, layout: &Value, paths: &[PathBuf]) -> Result<()> {
        let mut proc = shell_command(command);
        let paths = paths
            .iter()
            .map(|p| key(p))
            .collect::<Result<Vec<_>>>()?
            .join("\n");
        proc.current_dir(required(layout, "projectRoot")?)
            .env("T3_PROJECT_ROOT", required(layout, "projectRoot")?)
            .env("T3_WORKTREE_ROOT", required(layout, "root")?)
            .env("T3_WORKTREE_PROJECT_PATH", required(layout, "projectPath")?)
            .env("T3_WORKTREE_BRANCH", required(&self.progress, "branch")?)
            .env(
                "T3_WORKTREE_BASE",
                self.progress["baseRef"].as_str().unwrap_or_default(),
            )
            .env("T3_WORKTREE_REPOSITORIES", paths);
        crate::process::isolate(&mut proc);
        let mut child = proc
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.wait_timeout(Duration::from_millis(150))? {
                ensure!(status.success(), "Worktree layout exited with {status}");
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(600) || self.check().is_err() {
                crate::process::end(&mut child);
                bail!("Worktree layout stopped or timed out");
            }
        }
    }

    fn create(&mut self, project: &Value, branch: &str, base: &str) -> Result<PathBuf> {
        let host = self.host;
        let root = host.project_root(project)?;
        ensure!(
            !host.state.starts_with(&root),
            "Place the T3 profile outside the project"
        );
        let primary = repository(&root);
        let tracked = host.folders(project)?;
        let folders: Vec<_> = tracked
            .iter()
            .filter(|row| row["hasCommits"] == true)
            .filter_map(|r| r["path"].as_str().map(PathBuf::from))
            .collect();
        let mut chosen = Vec::new();
        if let Some(requested) = self.turn.intent["strategy"]["repositories"].as_array() {
            for row in requested {
                let actual = host.folder(Path::new(required(row, "path")?))?;
                ensure!(
                    folders.contains(&actual),
                    "Repository is not tracked or has no commits"
                );
                if !chosen.contains(&actual) {
                    chosen.push(actual);
                }
            }
        } else if folders.len() <= 8 {
            chosen.clone_from(&folders);
        }
        let managed = host.state.join("worktrees").join(id());
        let anchor = common_anchor(&root, &folders)?;
        let project_path = managed.join(root.strip_prefix(&anchor)?);
        let project_path = if project_path == managed {
            managed.clone()
        } else {
            project_path
        };
        let mut layout = json!({"root":managed,"projectRoot":root,"projectId":project["id"],"anchor":anchor,
            "projectPath":project_path,"projectIsWorktree":primary,"repositories":[]});
        let commands = host.layout_commands(project, &Value::Null, false)?;
        let custom = commands["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|cmd| cmd["kind"] == "create");
        if let Some(cmd) = custom {
            ensure!(
                cmd["approved"] == true,
                "Approve the current worktree layout command in project settings"
            );
        }
        ensure!(
            primary || !chosen.is_empty() || custom.is_some(),
            "Select a repository with at least one commit"
        );
        if primary {
            chosen.insert(0, root.clone());
        }
        let mut created = Vec::<(PathBuf, PathBuf, String)>::new();
        self.check()?;
        let result = (|| -> Result<()> {
            if let Some(cmd) = custom {
                fs::create_dir(&managed)?;
                self.script(required(cmd, "command")?, &layout, &chosen)?;
            } else if !primary {
                link_plain(&root, &project_path, &folders)?;
            }
            for src in &chosen {
                self.check()?;
                let relative = src.strip_prefix(&anchor)?;
                let dst = if relative.as_os_str().is_empty() {
                    managed.clone()
                } else {
                    managed.join(relative)
                };
                if custom.is_some() {
                    let actual = Repo::new(&dst);
                    let common = |repo: &Repo<'_>| -> Result<PathBuf> {
                        Ok(PathBuf::from(repo.run(&[
                            "rev-parse",
                            "--path-format=absolute",
                            "--git-common-dir",
                        ])?)
                        .canonicalize()?)
                    };
                    ensure!(
                        dst.canonicalize()? == dst
                            && actual.root().as_deref() == Some(&dst)
                            && actual.head().as_deref() == Some(branch)
                            && common(&actual)? == common(&Repo::new(src))?,
                        "Layout did not create a linked checkout on the expected branch"
                    );
                } else {
                    let oid = checkout(src, &dst, branch, base, *src == root)?;
                    created.push((src.clone(), dst.clone(), oid));
                }
                if src != &root {
                    layout["repositories"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"repositoryPath":src,"worktreePath":dst,"name":label(src)}));
                }
            }
            self.check()?;
            ensure!(
                project_path.canonicalize()? == project_path && project_path.is_dir(),
                "Missing project worktree"
            );
            host.database.edit_records(|db| {
                records::put(db, "task-branches", key(&project_path)?, &json!(branch))?;
                if !folders.is_empty() || custom.is_some() || !primary {
                    records::put(db, "task-folders", key(&project_path)?, &layout)?;
                }
                Ok(())
            })?;
            Ok(())
        })();
        if result.is_err() {
            for (src, dst, oid) in created.iter().rev() {
                unlink_checkout(src, dst, branch, oid);
            }
            // User scripts may have created additional files. Never recursively
            // delete an unsuccessful layout or an unrecognized checkout.
            let _ = fs::remove_dir(&managed);
        }
        result?;
        Ok(project_path)
    }
}

fn shell_command(text: &str) -> Command {
    #[cfg(unix)]
    let mut cmd = Command::new("/bin/sh");
    #[cfg(unix)]
    cmd.args(["-c", text]);
    #[cfg(windows)]
    let mut cmd = Command::new("cmd.exe");
    #[cfg(windows)]
    cmd.args(["/D", "/S", "/C", text]);
    cmd
}

impl Host {
    pub(crate) fn setup_request(&self, method: &str, input: &Value) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let snapshot = self
            .database
            .record("worktree-setup", thread)?
            .unwrap_or_default();
        if method == "subscribeWorktreeSetup" {
            return Ok(snapshot);
        }
        let cancel = snapshot["phase"] == "running";
        if cancel {
            self.command(
                "orchestration.dispatchCommand",
                &json!({"type":"run.interrupt","commandId":id(),
                "threadId":thread,"runId":snapshot["attemptId"],"holdQueue":true}),
            )?;
        }
        Ok(json!({"cancelled":cancel}))
    }

    pub(crate) fn prepare_task(&self, turn: &Turn) -> Result<PathBuf> {
        let _guard = self
            .worktree_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Worktree manager unavailable"))?;
        let strategy = &turn.intent["strategy"];
        let thread = self.database.detail(&turn.thread)?["projection"]["thread"].clone();
        let project = self.project(required(&thread, "projectId")?)?;
        let fenced = crate::mcp::remote::fenced(&thread);
        let setup_enabled = !fenced && strategy["runSetupScript"] != false;
        if fenced {
            let layout = self.layout_commands(&project, &Value::Null, false)?;
            ensure!(
                !layout["commands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|c| c["kind"] == "create"),
                "A linked caller cannot run a custom project layout command"
            );
        }
        if flag(&turn.intent, "handoff") {
            let scripts = project["scripts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| setup_enabled && flag(s, "runOnWorktreeCreate"))
                .collect::<Vec<_>>();
            ensure!(
                thread["worktreePath"].is_null()
                    && project["id"] == strategy["projectId"]
                    && strategy["scripts"] == json!(scripts),
                "Handoff is no longer current"
            );
        }
        let branch = strategy["branch"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("t3code/{}", turn.run));
        let mut base = required(strategy, "baseRef")?.to_owned();
        let fetch = flag(strategy, "startFromOrigin");
        let stages = ["fetch", "checkout", "submodules", "setup-script", "agent"].map(|id| {
            json!({"id":id,"status":"pending",
            "startedAt":null,"endedAt":null,"percent":null,"detail":null,"tail":[]})
        });
        let mut task = Setup {
            host: self,
            turn,
            progress: json!({"threadId":turn.thread,"attemptId":turn.run,"phase":"running","sequence":0,
            "startedAt":now(),"endedAt":null,"setupScript":null,"error":null,"worktreePath":null,"branch":branch,"baseRef":base,"stages":stages}),
        };
        let result = (|| -> Result<PathBuf> {
            task.check()?;
            if fetch {
                task.publish("fetch", "running", "running")?;
                let root = self.project_root(&project)?;
                let repo = Repo::new(&root);
                let name = base.strip_prefix("origin/").unwrap_or(&base);
                repo.check_branch(name)?;
                repo.run(&[
                    "fetch",
                    "--no-tags",
                    "origin",
                    &format!("refs/heads/{name}:refs/remotes/origin/{name}"),
                ])?;
                base = format!("origin/{name}");
            }
            task.publish("fetch", if fetch { "done" } else { "skipped" }, "running")?;
            task.publish("checkout", "running", "running")?;
            let path = task.create(&project, &branch, &base)?;
            task.progress["worktreePath"] = json!(path);
            task.publish("checkout", "done", "running")?;
            let mut status = "skipped";
            if path.join(".gitmodules").is_file() {
                task.publish("submodules", "running", "running")?;
                status = if Repo::new(&path)
                    .run(&["submodule", "update", "--init"])
                    .is_ok()
                {
                    "done"
                } else {
                    "warning"
                };
            }
            task.publish("submodules", status, "running")?;
            let mut setup = "skipped";
            for script in project["scripts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| setup_enabled && flag(s, "runOnWorktreeCreate"))
            {
                task.check()?;
                let terminal = format!("setup-{}", id());
                task.progress["setupScript"] = json!({"name":script["name"],"command":script["command"],"terminalId":terminal});
                task.publish("setup-script", "running", "running")?;
                self.terminal_request("terminal.open",&json!({"threadId":turn.thread,"terminalId":terminal,"cwd":path,"cols":100,"rows":32}))?;
                self.terminal_request("terminal.write",&json!({"threadId":turn.thread,"terminalId":terminal,"data":format!("{}\r",required(script,"command")?)}))?;
                setup = "done";
            }
            task.publish("setup-script", setup, "running")?;
            task.publish("agent", "done", "done")?;
            Ok(path)
        })();
        if let Err(error) = &result {
            let phase = if task.check().is_err() {
                "cancelled"
            } else {
                "failed"
            };
            task.progress["error"] = json!(error.to_string().chars().take(900).collect::<String>());
            let current = task.progress["stages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["status"] == "running")
                .and_then(|s| s["id"].as_str())
                .unwrap_or("checkout")
                .to_owned();
            let _ = task.publish(&current, "failed", phase);
        }
        result
    }

    pub(super) fn task_folder(&self, input: &Value) -> Result<Value> {
        let path = self
            .roots
            .resolve(Path::new(required(input, "worktreePath")?))?;
        let all = self.database.list("task-folders")?;
        let task = all
            .iter()
            .find(|item| item["root"].as_str().is_some_and(|p| path.starts_with(p)));
        Ok(json!({"taskFolder":task}))
    }

    pub(super) fn add_repository(&self, input: &Value) -> Result<Value> {
        let _guard = self
            .worktree_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Worktree manager unavailable"))?;
        let thread =
            self.database.detail(required(input, "threadId")?)?["projection"]["thread"].clone();
        let key = required(&thread, "worktreePath")?;
        let mut task = self
            .database
            .record("task-folders", key)?
            .context("This thread has no task folder")?;
        let source = self.folder(Path::new(required(input, "repositoryPath")?))?;
        let project = self.project(required(&thread, "projectId")?)?;
        ensure!(
            self.folders(&project)?
                .iter()
                .any(|item| item["path"] == json!(source) && item["hasCommits"] == true),
            "Choose a tracked repository with commits"
        );
        if task["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["repositoryPath"] == json!(source))
        {
            return Ok(task);
        }
        let path = Path::new(required(&task, "root")?)
            .join(source.strip_prefix(required(&task, "anchor")?)?);
        let branch = required(&thread, "branch")?;
        let oid = checkout(&source, &path, branch, "HEAD", false)?;
        task["repositories"]
            .as_array_mut()
            .unwrap()
            .push(json!({"repositoryPath":source,"worktreePath":path,"name":label(&source)}));
        if let Err(error) = self.database.put("task-folders", key, &task) {
            unlink_checkout(&source, &path, branch, &oid);
            return Err(error);
        }
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, server::open_host};

    fn initial(path: &Path) {
        fs::create_dir_all(path).unwrap();
        let repo = Repo::new(path);
        repo.run(&["init", "-b", "main"]).unwrap();
        repo.run(&["config", "core.hooksPath", "/dev/null"])
            .unwrap();
        repo.run(&["config", "commit.gpgSign", "false"]).unwrap();
        fs::write(path.join("a.txt"), "original").unwrap();
        repo.run(&["add", "a.txt"]).unwrap();
        repo.run(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "init",
        ])
        .unwrap();
    }

    #[test]
    fn repository_selection_layout_approval_and_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("project");
        let first = root.join("api");
        let second = root.join("packages/web");
        let ignored = root.join("ignore");
        initial(&first);
        initial(&second);
        initial(&ignored);
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join("readme.md"), "shared").unwrap();
        fs::write(
            root.join("demo.code-workspace"),
            r#"{folders:[{path:"docs"},{path:"../"}]}"#,
        )
        .unwrap();
        let state = tmp.path().join("state");
        let host = open_host(
            Options::new(root.clone(), state),
            String::new(),
            "test",
            0,
            Default::default(),
        )
        .unwrap();
        let t3 = root.join("t3.json");
        fs::write(
            &t3,
            r#"{ignoreRepositories:["ignore"],worktreeLayout:{create:"exit 1"}}"#,
        )
        .unwrap();
        let scan = host.scan(&root).unwrap();
        assert_eq!(scan["folders"].as_array().unwrap().len(), 3);
        let project = &host.database.initial["bootstrapProjectId"];
        let thread = &host.database.initial["bootstrapThreadId"];
        let approvals =
            json!({"projectId":project,"approvals":[{"kind":"create","command":"exit 1"}]});
        let report = host
            .workspace("workspace.approveLayoutCommands", &approvals)
            .unwrap();
        assert_eq!(report["commands"][0]["approved"], true);
        fs::write(
            &t3,
            r#"{ignoreRepositories:["ignore"],worktreeLayout:{create:"exit 2"}}"#,
        )
        .unwrap();
        assert_eq!(
            host.workspace("workspace.layoutCommands", &approvals)
                .unwrap()["commands"][0]["approved"],
            false
        );
        let intent = json!({"strategy":{"type":"worktree","branch":"feature","baseRef":"main"}});
        host.command(
            "orchestration.dispatchCommand",
            &json!({"commandId":id(),"threadId":thread,
            "type":"message.dispatch","text":"unit test","dispatchMode":{"type":"defer_start"}}),
        )
        .unwrap();
        host.database
            .read(|db| {
                db.execute("UPDATE outbox SET started=1", [])?;
                Ok(())
            })
            .unwrap();
        let run = host.database.detail(thread.as_str().unwrap()).unwrap()["projection"]["runs"][0]
            ["id"]
            .clone();
        let turn = Turn {
            external: None,
            host: host.clone(),
            thread: thread.as_str().unwrap().to_owned(),
            run: run.as_str().unwrap().to_owned(),
            cwd: root.clone(),
            model: "test".into(),
            provider: "test".into(),
            driver: "test".into(),
            profile: Value::Null,
            mode: "approval-required".into(),
            tools: Default::default(),
            interaction: "default".into(),
            selection: Value::Null,
            message: Value::Null,
            session: None,
            intent,
        };
        assert!(
            host.prepare_task(&turn)
                .unwrap_err()
                .to_string()
                .contains("Approve")
        );
        fs::write(&t3, r#"{ignoreRepositories:["ignore"]}"#).unwrap();
        Repo::new(&second).run(&["branch", "feature"]).unwrap();
        let failure = host.prepare_task(&turn).unwrap_err();
        assert!(
            failure
                .to_string()
                .contains("Branch feature already exists in"),
            "Expected a collision in the second fixture repo: {failure:#}"
        );
        assert!(
            Repo::new(&first).commit("refs/heads/feature").is_err(),
            "The first repo retained the branch after the expected collision: {failure:#}"
        );
        assert!(Repo::new(&second).commit("refs/heads/feature").is_ok());
        Repo::new(&second)
            .run(&["branch", "-d", "feature"])
            .unwrap();
        let result = host.prepare_task(&turn).unwrap();
        let task = host.task_folder(&json!({"worktreePath":result})).unwrap();
        assert_eq!(
            task["taskFolder"]["repositories"].as_array().unwrap().len(),
            2
        );
        for folder in ["api", "packages/web"] {
            let worktree = result.join(folder);
            assert_eq!(Repo::new(&worktree).head().as_deref(), Some("feature"));
            assert_eq!(
                Repo::new(&root.join(folder)).head().as_deref(),
                Some("main")
            );
            fs::write(worktree.join("a.txt"), "edited").unwrap();
            assert_eq!(
                fs::read_to_string(root.join(folder).join("a.txt")).unwrap(),
                "original"
            );
        }
        assert_eq!(
            fs::read_to_string(result.join("readme.md")).unwrap(),
            "shared"
        );
    }
}
