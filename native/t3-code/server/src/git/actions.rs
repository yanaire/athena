//! Git actions use an isolated index while preparing a commit. Selected files
//! include new and deleted paths. Other staged changes remain staged.
use super::*;
use crate::{Host, config, db::records, process};

fn selected_paths(input: &Value) -> Result<Vec<&str>> {
    let Some(paths) = input["filePaths"].as_array() else {
        ensure!(input["filePaths"].is_null(), "Invalid file selection");
        return Ok(vec!["."]);
    };
    ensure!(
        !paths.is_empty() && paths.len() <= 5000,
        "Select at least one file"
    );
    paths
        .iter()
        .map(|item| {
            let name = item.as_str().context("Invalid commit path")?;
            files::relative(name)?;
            ensure!(
                name != ".",
                "Select a file or omit the selection to commit everything"
            );
            Ok(name)
        })
        .collect()
}

impl Repo<'_> {
    fn make_commit(&self, input: &Value) -> Result<Value> {
        let paths = selected_paths(input)?;
        let explicit = input["commitMessage"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        ensure!(
            self.run(&["ls-files", "-u", "-z"])?.is_empty(),
            "Resolve Git conflicts first"
        );
        let dir = PathBuf::from(self.run(&["rev-parse", "--absolute-git-dir"])?);
        for state in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
        ] {
            ensure!(
                !dir.join(state).exists(),
                "Finish the current Git operation first"
            );
        }
        let head = self.commit("HEAD").ok();
        let snapshot = tempfile::tempdir()?;
        let index = snapshot.path().join("index");
        let alternate = Repo {
            cwd: self.cwd,
            index: Some(&index),
        };
        if let Some(sha) = &head {
            alternate.run(&["read-tree", sha])?;
        } else {
            alternate.run(&["read-tree", "--empty"])?;
        }
        let mut add = vec!["add", "-A", "--"];
        add.extend_from_slice(&paths);
        alternate.run(&add)?;
        let names = alternate.run(&[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            "--",
        ])?;
        let files = names.split_terminator('\0').collect::<Vec<_>>();
        if files.is_empty() {
            return Ok(json!({"status":"skipped_no_changes"}));
        }
        let message = explicit.map(str::to_owned).unwrap_or_else(|| {
            if files.len() == 1 {
                format!("Update {}", files[0].lines().next().unwrap_or("file"))
            } else {
                format!("Update {} files", files.len())
            }
        });
        ensure!(
            message.len() <= 128 * 1024 && !message.contains('\0'),
            "Invalid commit message"
        );
        ensure!(
            self.commit("HEAD").ok() == head,
            "HEAD changed while preparing the commit"
        );
        let index_hash = || std::fs::read(dir.join("index")).ok().map(digest);
        let before = index_hash();
        alternate.output(&["commit", "--quiet", "-F", "-"], message.as_bytes(), &[0])?;
        let sha = self.commit("HEAD")?;
        ensure!(
            before == index_hash(),
            "Committed {sha}, but the index changed. Review staged files before continuing."
        );
        let mut reset = vec!["reset", "--quiet", &sha, "--"];
        reset.extend_from_slice(&paths);
        self.run(&reset)
            .with_context(|| format!("Committed {sha}. Refresh the index before continuing."))?;
        Ok(
            json!({"status":"created","commitSha":sha,"subject":self.run(&["log","-1","--format=%s",&sha])?}),
        )
    }

    fn push_branch(&self) -> Result<Value> {
        let branch = self.head().context("Switch to a branch before pushing")?;
        self.check_branch(&branch)?;
        let remote = self
            .run(&["config", "--get", &format!("branch.{branch}.remote")])
            .unwrap_or_else(|_| "origin".to_owned());
        ensure!(
            !remote.starts_with('-') && remote != "." && !remote.is_empty(),
            "Invalid push remote"
        );
        self.run(&["remote", "get-url", &remote])?;
        let upstream = self.run(&["rev-parse", "--abbrev-ref", "@{upstream}"]).ok();
        let destination = upstream
            .as_deref()
            .and_then(|u| u.strip_prefix(&format!("{remote}/")))
            .unwrap_or(&branch);
        self.check_branch(destination)?;
        let target = format!("HEAD:refs/heads/{destination}");
        let mut args = vec!["push", "--porcelain"];
        if upstream.is_none() {
            args.push("--set-upstream");
        }
        args.extend(["--", &remote, &target]);
        let response = self.run(&args)?;
        let skipped = response.lines().any(|l| l.starts_with("=\t"));
        Ok(
            json!({"status":if skipped{"skipped_up_to_date"}else{"pushed"},"branch":branch,
            "upstreamBranch":format!("{remote}/{destination}"),"setUpstream":upstream.is_none()}),
        )
    }

    pub(crate) fn gh(&self, args: &[&str], stdin: &[u8]) -> Result<String> {
        let gh = config::executable("gh")
            .context("Install GitHub CLI and sign in to use this operation")?;
        let mut cmd = Command::new(gh);
        cmd.current_dir(self.cwd)
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_PAGER", "cat")
            .env("NO_COLOR", "1");
        let out = process::output(&mut cmd, stdin, &[0], 90, 32 * 1024 * 1024, "GitHub CLI")?;
        Ok(String::from_utf8(out)?.trim_end().to_owned())
    }

    pub(crate) fn gh_json(&self, args: &[&str]) -> Result<Value> {
        Ok(serde_json::from_str(&self.gh(args, &[])?)?)
    }

    fn pr_reference(&self, s: &str) -> Result<Value> {
        let mut args = vec!["pr", "view"];
        ensure!(
            !s.starts_with('-') && s.len() < 4096,
            "Invalid pull request"
        );
        if !s.is_empty() {
            args.push(s);
        }
        args.extend([
            "--json",
            "number,title,url,baseRefName,headRefName,state,headRefOid",
        ]);
        let row = self.gh_json(&args)?;
        Ok(
            json!({"number":row["number"],"title":row["title"],"url":row["url"],
            "baseBranch":row["baseRefName"],"headBranch":row["headRefName"],"state":required(&row,"state")?.to_lowercase()}),
        )
    }

    fn create_pr(&self) -> Result<Value> {
        let head = self.head().context("Select a branch first")?;
        let existing = self.gh_json(&[
            "pr", "list", "--head", &head, "--state", "open", "--limit", "1", "--json", "number",
        ])?;
        let (mut data, status) = if let Some(num) = existing[0]["number"].as_u64() {
            (self.pr_reference(&num.to_string())?, "opened_existing")
        } else {
            let url = self.gh(&["pr", "create", "--head", &head, "--fill"], &[])?;
            (
                self.pr_reference(url.lines().last().context("Missing pull request URL")?)?,
                "created",
            )
        };
        data["status"] = json!(status);
        Ok(data)
    }
}

impl Host {
    pub(crate) fn pr_thread(&self, method: &str, input: &Value) -> Result<Value> {
        let cwd = self.roots.cwd(input)?;
        let repo = Repo::new(&cwd);
        self.roots
            .resolve(&repo.root().context("Not a repository")?)?;
        let reference = required(input, "reference")?;
        let pr = repo.pr_reference(reference)?;
        if method == "git.resolvePullRequest" {
            return Ok(json!({"pullRequest":pr}));
        }
        let number = pr["number"]
            .as_u64()
            .context("Missing pull request number")?;
        let branch = format!("t3code/pr-{number}");
        let remote = format!("refs/pull/{number}/head");
        repo.run(&["fetch", "--no-tags", "origin", &remote])?;
        let sha = repo.commit("FETCH_HEAD")?;
        let mut path = Value::Null;
        match required(input, "mode")? {
            "local" => {
                if let Ok(current) = repo.commit(&format!("refs/heads/{branch}")) {
                    ensure!(
                        current == sha,
                        "The local PR branch has changed. Select a fresh worktree."
                    );
                    repo.run(&["switch", &branch])?;
                } else {
                    repo.run(&["switch", "-c", &branch, &sha])?;
                }
            }
            "worktree" => {
                let data = create_worktree(
                    &repo,
                    &self.roots,
                    &self.state,
                    &json!({"refName":"HEAD","newRefName":branch,"baseRefName":sha}),
                )?;
                path = data["worktree"]["path"].clone();
            }
            _ => bail!("Choose a worktree or local checkout"),
        }
        Ok(json!({"pullRequest":pr,"branch":branch,"worktreePath":path,"isOnPullRequestHead":true}))
    }

    pub(crate) fn git_action(
        &self,
        input: &Value,
        mut send: impl FnMut(Value) -> Result<()>,
    ) -> Result<Value> {
        let cwd = self.roots.cwd(input)?;
        let root = self
            .roots
            .resolve(&Repo::new(&cwd).root().context("Not a Git repository")?)?;
        let repo = Repo::new(&root);
        ensure!(root == cwd, "Run Git actions from the repository root");
        let action = required(input, "action")?;
        let action_id = required(input, "actionId")?;
        let mut phases = Vec::new();
        if flag(input, "featureBranch") {
            phases.push("branch");
        }
        phases.extend_from_slice(match action {
            "commit" => &["commit"][..],
            "push" => &["push"],
            "create_pr" => &["pr"],
            "commit_push" => &["commit", "push"],
            "commit_push_pr" => &["commit", "push", "pr"],
            _ => bail!("Unknown Git action"),
        });
        let mut emit = |mut event: Value| -> Result<()> {
            event["actionId"] = json!(action_id);
            event["action"] = json!(action);
            event["cwd"] = json!(cwd);
            send(event)
        };
        let _guard = self
            .git_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Git operation unavailable"))?;
        let hash = digest(serde_json::to_vec(input)?);
        if let Some(previous) = self.database.record("git-actions", action_id)? {
            ensure!(
                previous["hash"] == hash,
                "This Git action ID was already used"
            );
            ensure!(
                previous["result"].is_object(),
                "This action already started. Check the repository before retrying."
            );
            emit(json!({"kind":"action_finished","result":previous["result"]}))?;
            return Ok(previous["result"].clone());
        }
        if let Some(branch) = input["expectedBranch"].as_str() {
            ensure!(
                repo.head().as_deref() == Some(branch),
                "Branch changed. Refresh before continuing."
            );
        }
        if phases.contains(&"commit") {
            selected_paths(input)?;
        }
        self.database
            .put("git-actions", action_id, &json!({"hash":hash,"at":now()}))?;
        let mut result = json!({"action":action,"branch":{"status":"skipped_not_requested"},
            "commit":{"status":"skipped_not_requested"},"push":{"status":"skipped_not_requested"},"pr":{"status":"skipped_not_requested"}});
        emit(json!({"kind":"action_started","phases":phases}))?;
        for phase in phases {
            let label = match phase {
                "branch" => "Create branch",
                "commit" => "Commit changes",
                "push" => "Push branch",
                _ => "Open pull request",
            };
            emit(json!({"kind":"phase_started","phase":phase,"label":label}))?;
            let outcome = (|| -> Result<Value> {
                match phase {
                    "branch" => {
                        let branch = format!("t3code/{}", &id()[..12]);
                        repo.run(&["switch", "-c", &branch])?;
                        Ok(json!({"status":"created","name":branch}))
                    }
                    "commit" => repo.make_commit(input),
                    "push" => repo.push_branch(),
                    _ => repo.create_pr(),
                }
            })();
            match outcome {
                Ok(row) => result[phase] = row,
                Err(error) => {
                    emit(
                        json!({"kind":"action_failed","phase":phase,"message":error.to_string(),"createdBranch":result["branch"]["name"]}),
                    )?;
                    return Err(error);
                }
            }
        }
        result["toast"] = json!({"title":if result["pr"]["url"].is_string(){"Pull request ready"}
            else if result["push"]["status"]=="pushed"{"Pushed changes"}
            else if result["commit"]["status"]=="created"{"Committed changes"}else{"Up to date"},"cta":{"kind":"none"}});
        if let Some(url) = result["pr"]["url"].as_str() {
            result["toast"]["cta"] =
                json!({"kind":"open_pr","url":url,"label":"View pull request"});
        }
        self.database.edit_records(|db|{
            records::put(db,"git-actions",action_id,&json!({"hash":hash,"at":now(),"result":result}))?;
            db.execute("DELETE FROM records WHERE namespace='git-actions' AND key IN (SELECT key FROM records
                WHERE namespace='git-actions' ORDER BY updated DESC LIMIT -1 OFFSET 500)",[])?;
            Ok(())
        })?;
        emit(json!({"kind":"action_finished","result":result}))?;
        Ok(result)
    }
}
