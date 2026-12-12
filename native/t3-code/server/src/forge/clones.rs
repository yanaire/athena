//! Clone into a fresh sibling directory. Only a fully checked-out repository
//! can become the destination. A cancelled process never owns user files.
use super::client::Remote;
use super::*;
use rusqlite::Connection;
use std::{
    fs,
    io::{BufReader, Read},
    process::Stdio,
    time::Instant,
};
use wait_timeout::ChildExt;

const CLONES: &str = "project-clones";
const INPUTS: &str = "clone-options";
pub fn running(db: &Connection, project: &str) -> Result<bool> {
    Ok(records::read(db, CLONES, project)?.is_some_and(|v| v["phase"] == "running"))
}
pub fn recover(host: &Host) -> Result<()> {
    for task in host.database.list(CLONES)? {
        if task["phase"] != "running" {
            continue;
        }
        let key = required(&task, "projectId")?;
        let path = Path::new(required(&task, "destinationPath")?);
        let complete = host.roots.resolve(path).is_ok_and(|p| p == path)
            && Repo::new(path)
                .run(&["remote", "get-url", "origin"])
                .is_ok_and(|url| task["remoteUrl"] == url);
        if complete {
            finish(host, key, "done", None)?;
        } else {
            finish(
                host,
                key,
                "failed",
                Some("Clone interrupted when T3 Code closed. Retry to continue."),
            )?;
        }
    }
    Ok(())
}
fn update(host: &Host, key: &str, change: impl FnOnce(&mut Value)) -> Result<()> {
    host.database.edit_records(|db| {
        let mut row = records::read(db, CLONES, key)?.context("No tracked clone")?;
        change(&mut row);
        row["sequence"] = json!(row["sequence"].as_u64().unwrap_or_default() + 1);
        records::put(db, CLONES, key, &row)
    })
}
fn finish(host: &Host, key: &str, phase: &str, error: Option<&str>) -> Result<()> {
    update(host, key, |row| {
        row["phase"] = json!(phase);
        row["endedAt"] = json!(now());
        row["stalled"] = json!(false);
        row["error"] = json!(error.map(|s| s.chars().take(1000).collect::<String>()));
        if phase == "done" {
            row["stage"] = json!("checkout");
            row["percent"] = json!(100);
        }
    })
}
fn parse_progress(line: &str) -> Option<(&'static str, Option<u8>)> {
    let stage = if line.contains("Counting objects") || line.contains("Enumerating objects") {
        "counting"
    } else if line.contains("Receiving objects") || line.contains("Compressing objects") {
        "receiving"
    } else if line.contains("Resolving deltas") {
        "resolving"
    } else if line.contains("Updating files") || line.contains("Checking out files") {
        "checkout"
    } else {
        return None;
    };
    let percent = line
        .split_once('%')
        .and_then(|(prefix, _)| prefix.split_whitespace().next_back()?.parse::<u8>().ok())
        .filter(|n| *n <= 100);
    Some((stage, percent))
}

fn destination(host: &Host, input: &Value) -> Result<PathBuf> {
    let selected = Path::new(required(input, "destinationPath")?);
    let name = selected.file_name().context("Missing destination folder")?;
    ensure!(
        selected.is_absolute() && !selected.is_symlink(),
        "Select an absolute destination path"
    );
    let dir = selected
        .parent()
        .context("Select a parent directory")?
        .canonicalize()?;
    let parent = if host.origin.is_empty()
        && host
            .database
            .record(
                "desktop.clone-parents",
                dir.to_str().context("Invalid parent")?,
            )?
            .is_some()
    {
        dir
    } else {
        host.roots.resolve(&dir)?
    };
    let target = parent.join(name);
    ensure!(
        !target.is_symlink()
            && (!target.try_exists()?
                || target.is_dir() && fs::read_dir(&target)?.next().is_none()),
        "Destination is not empty"
    );
    Ok(target)
}
fn source(host: &Host, input: &Value) -> Result<(String, Value)> {
    if let Some(value) = input["remoteUrl"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let local = if value.starts_with("file:") {
            url::Url::parse(value)?.to_file_path().ok()
        } else {
            Path::new(value).is_absolute().then(|| PathBuf::from(value))
        };
        if let Some(path) = local {
            let dir = host.roots.resolve(&path)?;
            ensure!(dir.is_dir(), "Local source is not a folder");
            return Ok((
                dir.to_str().context("Invalid local path")?.into(),
                Value::Null,
            ));
        }
        let remote = Remote::parse(value)?;
        return Ok((value.into(), remote.info()));
    }
    let provider = required(input, "provider")?;
    let remote = Remote::standard(provider, required(input, "repository")?, None)?;
    let url = super::repositories::clone_url(&remote, input);
    Ok((url, remote.info()))
}
fn execute(
    host: &Host,
    input: &Value,
    key: Option<&str>,
    cancel: &CancellationToken,
) -> Result<()> {
    let dest = destination(host, input)?;
    let parent = dest.parent().context("Missing clone parent")?;
    let (remote, _) = source(host, input)?;
    let temp = tempfile::Builder::new()
        .prefix(".t3-clone-")
        .tempdir_in(parent)?;
    let path = temp.path().join("checkout");
    let mut cmd = Command::new("git");
    cmd.current_dir(parent)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "clone",
            "--progress",
            "--no-recurse-submodules",
            "--no-local",
            "--",
            &remote,
        ])
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C")
        .env("GIT_ALLOW_PROTOCOL", "https:ssh:file")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR");
    process::isolate(&mut cmd);
    let mut child = cmd.spawn().context("Cannot start Git")?;
    let stderr = child.stderr.take().context("No clone progress stream")?;
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<()> {
        let reader = scope.spawn(move || {
            let mut buf = String::new();
            let mut last = None;
            for byte in BufReader::new(stderr)
                .bytes()
                .map_while(std::result::Result::ok)
            {
                if !matches!(byte, 10 | 13) {
                    if buf.len() < 512 {
                        buf.push(char::from(byte));
                    }
                    continue;
                }
                if let Some(key) = key
                    && let Some((stage, percent)) = parse_progress(&buf)
                    && last != Some((stage, percent))
                {
                    last = Some((stage, percent));
                    let _ = update(host, key, |row| {
                        row["stage"] = json!(stage);
                        row["percent"] = json!(percent);
                        row["detail"] = json!(format!(
                            "{stage} {}",
                            percent.map(|p| format!("{p}%")).unwrap_or_default()
                        ));
                        row["stalled"] = json!(false);
                    });
                }
                buf.clear();
            }
        });
        let mut stalled = false;
        let mut sequence = None;
        let mut last = Instant::now();
        loop {
            if host.shutdown.is_cancelled()
                || cancel.is_cancelled()
                || started.elapsed() > Duration::from_secs(1800)
            {
                process::end(&mut child);
                bail!("Clone was cancelled or timed out");
            }
            if let Some(status) = child.wait_timeout(Duration::from_millis(200))? {
                reader
                    .join()
                    .map_err(|_| anyhow!("Clone progress reader stopped"))?;
                ensure!(
                    status.success(),
                    "Git could not clone the repository. Check the remote URL and repository access."
                );
                break;
            }
            if let Some(key) = key {
                let current = host
                    .database
                    .record(CLONES, key)
                    .ok()
                    .flatten()
                    .and_then(|r| r["sequence"].as_u64());
                if current != sequence {
                    sequence = current;
                    last = Instant::now();
                    stalled = false;
                }
                if !stalled && last.elapsed() > Duration::from_secs(20) {
                    let _ = update(host, key, |row| row["stalled"] = json!(true));
                    stalled = true;
                }
            }
        }
        Ok(())
    })?;
    ensure!(
        !host.shutdown.is_cancelled() && !cancel.is_cancelled(),
        "Clone cancelled"
    );
    ensure!(
        destination(host, input)? == dest,
        "Destination changed during clone"
    );
    #[cfg(windows)]
    if dest.is_dir() {
        fs::remove_dir(&dest)?;
    }
    fs::rename(&path, &dest).context("Could not finalize the new repository")?;
    if host.origin.is_empty() {
        host.database.put(
            "desktop.roots",
            dest.to_str().context("Invalid folder")?,
            &json!(dest),
        )?;
        host.roots.allow_selected(dest)?;
    }
    Ok(())
}

impl Host {
    pub(super) fn clone_request(&self, method: &str, input: &Value) -> Result<Value> {
        if method == "subscribeProjectClones" {
            return Ok(json!(self.database.list(CLONES)?));
        }
        if method == "projectClone.cancel" {
            let key = required(input, "projectId")?;
            let tasks = self
                .forge
                .clones
                .lock()
                .map_err(|_| anyhow!("Clone tracker unavailable"))?;
            if let Some(cancel) = tasks.get(key) {
                cancel.cancel();
                return Ok(json!({"applied":true}));
            }
            if self
                .database
                .record(CLONES, key)?
                .is_some_and(|r| r["phase"] == "running")
            {
                finish(self, key, "cancelled", None)?;
                return Ok(json!({"applied":true}));
            }
            return Ok(json!({"applied":false}));
        }
        let retry = method == "projectClone.retry";
        let mut fields = if retry {
            let key = required(input, "projectId")?;
            if !self
                .database
                .record(CLONES, key)?
                .is_some_and(|r| matches!(r["phase"].as_str(), Some("failed" | "cancelled")))
            {
                return Ok(json!({"applied":false}));
            }
            self.database
                .record(INPUTS, key)?
                .context("Clone details missing")?
        } else {
            input.clone()
        };
        let (remote, repo) = source(self, &fields)?;
        let cwd = destination(self, &fields)?;
        fields["destinationPath"] = json!(cwd);
        fields["remoteUrl"] = json!(remote);
        if method == "sourceControl.cloneRepository" {
            execute(self, &fields, None, &CancellationToken::new())?;
            return Ok(json!({"cwd":cwd,"remoteUrl":remote,"repository":repo}));
        }
        let key = required(&fields, "projectId")?;
        let title = required(&fields, "title")?;
        self.database.transaction(|db,_|{
            let old=records::read(db,CLONES,key)?;
            ensure!(!old.as_ref().is_some_and(|r|r["phase"]=="running"),"Clone already in progress");
            ensure!(!records::list(db,CLONES)?.iter().any(|r|r["phase"]=="running"&&r["destinationPath"]==json!(cwd)),"Another clone is using that destination");
            if !retry{
                crate::db::insert_project(db,key,&cwd,Some(title))?;
            }else{
                let p=crate::db::project(db,key)?;
                ensure!(p["workspaceRoot"]==json!(cwd),"The project's folder changed");
            }
            let sequence=old.and_then(|v|v["sequence"].as_u64()).unwrap_or_default()+1;
            records::put(db,INPUTS,key,&fields)?;
            records::put(db,CLONES,key,&json!({"projectId":key,"remoteUrl":remote,"destinationPath":cwd,"repository":repo,
                "phase":"running","stage":"connecting","percent":null,"detail":null,"error":null,"stalled":false,
                "startedAt":now(),"endedAt":null,"sequence":sequence}))
        })?;
        self.forge.changed.notify_one();
        if retry {
            return Ok(json!({"applied":true}));
        }
        Ok(json!({"projectId":key,"cwd":cwd,"remoteUrl":remote,"repository":repo}))
    }
}

pub(crate) async fn service(host: Shared) {
    let mut handles = tokio::task::JoinSet::new();
    loop {
        if host.shutdown.is_cancelled() {
            break;
        }
        if let Ok(items) = host.database.list(CLONES) {
            for item in items.into_iter().filter(|v| v["phase"] == "running") {
                let key = s(&item, "projectId").to_owned();
                let Ok(mut active) = host.forge.clones.lock() else {
                    return;
                };
                if active.len() >= 3 {
                    break;
                }
                if active.contains_key(&key)
                    || !host
                        .database
                        .record(CLONES, &key)
                        .ok()
                        .flatten()
                        .is_some_and(|v| v["phase"] == "running")
                {
                    continue;
                }
                let cancel = host.shutdown.child_token();
                active.insert(key.clone(), cancel.clone());
                let host = host.clone();
                handles.spawn_blocking(move || {
                    let result = host.database.record(INPUTS, &key).and_then(|opts| {
                        execute(
                            &host,
                            &opts.context("Missing clone options")?,
                            Some(&key),
                            &cancel,
                        )
                    });
                    if let Ok(mut active) = host.forge.clones.lock() {
                        let _ = match result {
                            Ok(()) => finish(&host, &key, "done", None),
                            Err(_) if cancel.is_cancelled() => {
                                finish(&host, &key, "cancelled", None)
                            }
                            Err(error) => finish(&host, &key, "failed", Some(&error.to_string())),
                        };
                        active.remove(&key);
                    }
                });
            }
        }
        tokio::select! {
            _=host.shutdown.cancelled()=>break,
            _=host.forge.changed.notified()=>{},
            _=handles.join_next(),if !handles.is_empty()=>{}
        }
    }
    while handles.join_next().await.is_some() {}
}
