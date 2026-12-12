//! Rewind to the last kept checkpoint. A fresh provider session receives only
//! the retained conversation. The provider's original data is never destroyed.
use super::*;
use rusqlite::Connection;

struct Change {
    dir: PathBuf,
    patch: Vec<u8>,
    backup: String,
}

impl Change {
    fn apply(&self, args: &[&str]) -> Result<()> {
        let mut command = vec!["apply", "--binary", "--whitespace=nowarn"];
        command.extend_from_slice(args);
        command.push("-");
        Repo::new(&self.dir).output(&command, &self.patch, &[0])?;
        Ok(())
    }
}

impl Projection {
    fn truncate_history(&mut self, ordinal: u64) -> Result<()> {
        let removed = self
            .rows("runs")
            .iter()
            .filter(|r| r["ordinal"].as_u64().unwrap_or(0) > ordinal)
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect::<HashSet<_>>();
        ensure!(!removed.is_empty(), "No later messages to rewind");
        let contains =
            |ids: &HashSet<String>, value: &Value| value.as_str().is_some_and(|v| ids.contains(v));
        let keys = |rows: &[Value], field: &str, id: &str| {
            rows.iter()
                .filter(|r| contains(&removed, &r[field]))
                .filter_map(|r| r[id].as_str().map(str::to_owned))
                .collect::<HashSet<_>>()
        };
        let nodes = keys(self.rows("nodes"), "runId", "id");
        let attempts = keys(self.rows("attempts"), "runId", "id");
        for name in [
            "nodes",
            "turnItems",
            "attempts",
            "messages",
            "subagents",
            "plans",
            "checkpoints",
            "contextHandoffs",
        ] {
            self.rows_mut(name).retain(|r| {
                !contains(&removed, &r["runId"]) && !contains(&removed, &r["targetRunId"])
            });
        }
        self.rows_mut("runs")
            .retain(|r| !contains(&removed, &r["id"]));
        self.rows_mut("runtimeRequests")
            .retain(|r| !contains(&nodes, &r["nodeId"]));
        self.rows_mut("providerTurns").retain(|r| {
            !contains(&attempts, &r["runAttemptId"]) && !contains(&nodes, &r["nodeId"])
        });
        self.rows_mut("providerSessions")
            .retain(|r| !contains(&attempts, &r["id"]));
        let retained = self
            .rows("providerTurns")
            .iter()
            .filter_map(|row| row["providerThreadId"].as_str().map(str::to_owned))
            .collect::<HashSet<_>>();
        self.rows_mut("providerThreads")
            .retain(|r| contains(&retained, &r["id"]));
        for entry in self.rows_mut("providerThreads") {
            if contains(&attempts, &entry["providerSessionId"]) {
                entry["providerSessionId"] = Value::Null;
            }
            if entry["lastRunOrdinal"]
                .as_u64()
                .is_some_and(|v| v > ordinal)
            {
                entry["lastRunOrdinal"] = json!(ordinal);
            }
            entry["status"] = json!("idle");
        }
        for transfer in self.rows_mut("contextTransfers") {
            if contains(&removed, &transfer["targetRunId"]) {
                transfer["targetRunId"] = Value::Null;
                transfer["consumedAt"] = Value::Null;
                transfer["status"] = json!(if transfer["type"] == "fork" {
                    "pending"
                } else {
                    "superseded"
                });
            }
        }
        self.0["thread"]["activeProviderThreadId"] = Value::Null;
        self.0["thread"]["settledAt"] = Value::Null;
        self.0["thread"]["settledOverride"] = Value::Null;
        Ok(())
    }
}

impl Host {
    fn changes_to_restore(
        &self,
        db: &Connection,
        p: &Projection,
        ordinal: u64,
    ) -> Result<Vec<Change>> {
        let t = &p.0["thread"];
        let root = self.roots.resolve(Path::new(
            required(t, "worktreePath").context("File restore requires a separate worktree")?,
        ))?;
        let thread = required(t, "id")?;
        let layout = db::records::read(
            db,
            "task-folders",
            root.to_str().context("Invalid worktree path")?,
        )?;
        let managed = layout
            .as_ref()
            .and_then(|v| v["root"].as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| root.clone());
        ensure!(
            root.starts_with(&managed) && !self.state.starts_with(&managed),
            "Invalid task folder"
        );
        let mut stmt=db.prepare("SELECT coalesce(summary->>'worktreePath',projects.data->>'workspaceRoot')
            FROM threads JOIN projects ON threads.project=projects.id
            WHERE threads.id<>? AND summary->>'deletedAt' IS NULL AND projects.data->>'deletedAt' IS NULL")?;
        let others = stmt.query_map([thread], |r| r.get::<_, String>(0))?;
        for path in others {
            let other = PathBuf::from(path?);
            let live = other.canonicalize().unwrap_or(other);
            ensure!(
                !live.starts_with(&managed),
                "Another thread shares this worktree. Rewind the conversation only."
            );
        }
        ensure!(
            !self.terminals.uses(&managed)?,
            "Close the terminals in this worktree first"
        );
        let mut changes = Vec::new();
        let mut seen = HashSet::new();
        for scope in p.rows("checkpointScopes") {
            let name = required(scope, "id")?;
            let cp = at(p, name, ordinal).context("The target checkpoint is unavailable")?;
            if flag(cp, "conversationOnly") {
                continue;
            }
            let dir = self.roots.resolve(Path::new(required(scope, "cwd")?))?;
            ensure!(
                dir.starts_with(&managed) && seen.insert(dir.clone()),
                "Repository is outside this task folder"
            );
            let repo = Repo::new(&dir);
            ensure!(
                repo.root().as_ref() == Some(&dir) && dir.join(".git").is_file(),
                "Only linked Git worktrees can be restored"
            );
            let git_dir = repo.run(&["rev-parse", "--absolute-git-dir"])?;
            let common = repo.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
            ensure!(git_dir != common, "Cannot restore a shared repository");
            if name.starts_with("root:")
                && let Some(branch) = t["branch"].as_str()
            {
                ensure!(
                    repo.head().as_deref() == Some(branch),
                    "The checked out branch has changed"
                );
            }
            let target = required(cp, "ref")?;
            ensure!(
                target.starts_with(&format!("refs/t3code/checkpoints/{}/", digest(thread)))
                    && target
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/_-".contains(&b)),
                "Invalid checkpoint reference"
            );
            let backup = format!("refs/t3code/recovery/{}/{}", digest(thread), id());
            capture(&dir, &backup)?;
            let patch = repo.output(
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--binary",
                    "--full-index",
                    "--ignore-submodules=all",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    &backup,
                    target,
                    "--",
                ],
                &[],
                &[0],
            )?;
            if patch.is_empty() {
                continue;
            }
            let change = Change { dir, patch, backup };
            change
                .apply(&["--check"])
                .context("File restore would overwrite conflicting changes")?;
            changes.push(change);
        }
        ensure!(
            !seen.is_empty(),
            "This checkpoint has conversation history only"
        );
        Ok(changes)
    }

    pub(crate) fn rewind(&self, input: &Value) -> Result<Value> {
        let _worktree = self
            .worktree_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Worktree state unavailable"))?;
        let _git = self
            .git_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Git state unavailable"))?;
        let thread = required(input, "threadId")?;
        let mut applied = Vec::<Change>::new();
        let result =
            self.database
                .command("orchestration.dispatchCommand", input, |db, revision| {
                    let mut p = Projection::load(db, thread)?;
                    ensure!(
                        !crate::peer::handoff::read_only(&p.0["thread"]),
                        "Cannot rewind a moved thread"
                    );
                    ensure!(
                        p.rows("runs").iter().all(|r| r["completedAt"].is_string()),
                        "Stop or cancel pending work before rewinding"
                    );
                    let scope = p.row("checkpointScopes", required(input, "scopeId")?)?;
                    ensure!(
                        scope["repositoryPath"].is_null() && scope["kind"] == "root_run",
                        "Choose the thread's checkpoint"
                    );
                    let cp = p.row("checkpoints", required(input, "checkpointId")?)?;
                    ensure!(
                        cp["scopeId"] == scope["id"],
                        "Checkpoint belongs to another scope"
                    );
                    let ordinal = cp["ordinalWithinScope"]
                        .as_u64()
                        .context("Invalid checkpoint ordinal")?;
                    let changes = if input["restoreFiles"] != false {
                        ensure!(cp["status"] == "ready", "Missing file checkpoint");
                        self.changes_to_restore(db, &p, ordinal)?
                    } else {
                        Vec::new()
                    };
                    // Keep a recovery copy of the pre-rewind projection in the local
                    // profile. It is excluded from search and future agent context.
                    let refs = changes
                        .iter()
                        .map(|c| json!({"path":c.dir,"ref":c.backup}))
                        .collect::<Vec<_>>();
                    db::records::put(
                        db,
                        "rewind-backup",
                        thread,
                        &json!({"at":now(),"projection":p.0,"files":refs}),
                    )?;
                    p.truncate_history(ordinal)?;
                    db.execute("DELETE FROM native_sessions WHERE thread=?", [thread])?;
                    p.save(db)?;
                    for change in changes {
                        change.apply(&[])?;
                        applied.push(change);
                    }
                    Ok(json!({"sequence":revision}))
                });
        if result.is_err() {
            for change in applied.iter().rev() {
                if change.apply(&["--reverse"]).is_err() {
                    bail!(
                        "Could not reverse an incomplete restore in {}. Original files are in {}",
                        change.dir.display(),
                        change.backup
                    );
                }
            }
        }
        result
    }
}
