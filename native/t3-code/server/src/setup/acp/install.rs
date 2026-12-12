//! A private directory per installation keeps global npm/uv packages and
//! executables configured by the user outside the uninstall boundary.
use super::*;
use crate::{archive, config::executable, process};
use std::{fs, io::Write, process::Command};
use tempfile::TempDir;

fn directory(state: &Path, agent: &str) -> Result<PathBuf> {
    ensure!(catalog::agent_id(agent), "Invalid agent ID");
    let mut path = state.to_path_buf();
    for part in ["managed", "acp", &digest(agent)] {
        path.push(part);
        ensure!(!path.is_symlink(), "Invalid agent directory");
    }
    Ok(path)
}

fn inside(base: &Path, relative: &str) -> Result<PathBuf> {
    let path = base.join(archive::relative(relative)?).canonicalize()?;
    ensure!(
        path.starts_with(base.canonicalize()?) && path.is_file(),
        "Invalid package command"
    );
    Ok(path)
}

fn read_json(path: &Path) -> Result<Value> {
    ensure!(
        path.symlink_metadata()?.is_file() && path.metadata()?.len() <= 1024 * 1024,
        "Invalid package metadata"
    );
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn current(state: &Path, id: &str) -> Result<(Value, PathBuf)> {
    let root = directory(state, id)?;
    let receipt = read_json(&root.join("active.json"))?;
    let name = required(&receipt, "directory")?;
    ensure!(
        receipt["id"] == id
            && name
                .strip_prefix("release-")
                .is_some_and(|p| p.len() == 16 && p.bytes().all(|c| c.is_ascii_alphanumeric())),
        "Invalid receipt"
    );
    let dir = root.join(name);
    ensure!(dir.symlink_metadata()?.is_dir(), "Invalid installation");
    let exe = inside(&dir, required(&receipt, "command")?)?;
    Ok((receipt, exe))
}

pub(crate) fn runtime(state: &Path, profile: &mut Value) {
    if profile["source"] == "local" {
        return;
    }
    let Some(agent) = profile["agentId"].as_str() else {
        return;
    };
    let Ok((receipt, exe)) = current(state, agent) else {
        return;
    };
    if let Some(pref) = profile["distribution"].as_str()
        && pref != "auto"
        && pref != receipt["distribution"]
    {
        return;
    }
    let mut args = vec![];
    if profile["commandPath"]
        .as_str()
        .is_none_or(|v| v.trim().is_empty())
    {
        if receipt["node"] == true {
            let Some(node) = executable("node") else {
                return;
            };
            profile["commandPath"] = json!(node);
            args.push(json!(exe));
        } else {
            profile["commandPath"] = json!(exe);
        }
    }
    args.extend(receipt["args"].as_array().into_iter().flatten().cloned());
    args.extend(
        profile["commandArgs"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned(),
    );
    if let Some(env) = receipt["env"].as_object() {
        let mut variables = env
            .iter()
            .map(|(name, value)| json!({"name":name,"value":value}))
            .collect::<Vec<_>>();
        variables.extend(
            profile["environment"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned(),
        );
        profile["environment"] = json!(variables);
    }
    profile["commandArgs"] = json!(args);
    profile["registryVersion"] = receipt["version"].clone();
}

fn binary(file: &Path, dest: &Path, dist: &Value, token: &CancellationToken) -> Result<PathBuf> {
    let url = url::Url::parse(required(dist, "archive")?)?;
    let path = url.path().to_ascii_lowercase();
    let cmd = required(dist, "cmd")?;
    let source = fs::File::open(file)?;
    if path.ends_with(".tar.gz") || path.ends_with(".tgz") {
        archive::tar_gz(dest, source, token)?;
    } else if path.ends_with(".tar.bz2") || path.ends_with(".tbz2") {
        archive::unpack_tar(dest, bzip2::read::BzDecoder::new(source), token)?;
    } else if path.ends_with(".zip") {
        archive::zip(dest, source, token)?;
    } else {
        let to = dest.join(archive::relative(cmd)?);
        fs::create_dir_all(to.parent().context("Missing package destination")?)?;
        fs::rename(file, to)?;
    }
    let exe = inside(dest, cmd)?;
    archive::executable(&exe)?;
    Ok(exe)
}

fn install_tool(cmd: &mut Command, dest: &Path, stop: &CancellationToken) -> Result<()> {
    cmd.current_dir(dest)
        .env_remove("T3CODE_HOME")
        .env_remove("NODE_OPTIONS")
        .env_remove("INIT_CWD")
        .env_remove("VIRTUAL_ENV")
        .env_remove("PYTHONPATH")
        .env_remove("npm_config_prefix");
    process::controlled(
        cmd,
        &[],
        &[0],
        360,
        4 * 1024 * 1024,
        "Package manager",
        Some(stop),
    )?;
    Ok(())
}

fn npm(spec: &str, dest: &Path, stop: &CancellationToken) -> Result<(PathBuf, bool)> {
    let (name, version) = spec.rsplit_once('@').context("Missing exact npm version")?;
    let npm = executable("npm").context(Failure("runner_unavailable"))?;
    let mut cmd = Command::new(npm);
    cmd.args(["install", "--prefix"]).arg(dest).args([
        "--no-fund",
        "--no-audit",
        "--no-package-lock",
        "--no-update-notifier",
        "--omit=dev",
        "--save-exact",
        "--",
        spec,
    ]);
    install_tool(&mut cmd, dest, stop)?;
    let base = dest
        .join("node_modules")
        .join(archive::relative(name)?)
        .canonicalize()?;
    ensure!(
        base.starts_with(dest.canonicalize()?),
        "Invalid npm installation"
    );
    let meta = read_json(&base.join("package.json"))?;
    ensure!(
        meta["name"] == name && meta["version"] == version.trim_start_matches('v'),
        "Unexpected npm version"
    );
    let bin = &meta["bin"];
    let raw = bin
        .as_str()
        .or_else(|| bin[name.rsplit('/').next()?].as_str())
        .or_else(|| {
            let bins = bin.as_object()?;
            if bins.values().all(|v| Some(v) == bins.values().next()) {
                bins.values().next()?.as_str()
            } else {
                None
            }
        })
        .context("Missing unique package command")?;
    let path = inside(&base, raw.strip_prefix("./").unwrap_or(raw))?;
    let node = matches!(
        path.extension().and_then(|v| v.to_str()),
        Some("js" | "mjs" | "cjs")
    );
    if node {
        executable("node").context(Failure("runner_unavailable"))?;
    } else {
        archive::executable(&path)?;
    }
    Ok((path, node))
}

fn uv(spec: &str, dest: &Path, stop: &CancellationToken) -> Result<(PathBuf, bool)> {
    let pinned = spec.replace('@', "==");
    let name = pinned
        .split("==")
        .next()
        .context("Missing Python package name")?;
    let bin = dest.join("bin");
    let mut cmd = Command::new(executable("uv").context(Failure("runner_unavailable"))?);
    cmd.env("UV_TOOL_DIR", dest.join("tools"))
        .env("UV_TOOL_BIN_DIR", &bin)
        .args([
            "tool",
            "install",
            "--no-config",
            "--no-progress",
            "--",
            &pinned,
        ]);
    install_tool(&mut cmd, dest, stop)?;
    let mut files = fs::read_dir(&bin)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|f| f.is_file())
        .collect::<Vec<_>>();
    if files.len() > 1 {
        files.retain(|p| p.file_stem().is_some_and(|v| v == name));
    }
    ensure!(
        files.len() == 1,
        "Cannot determine executable for this Python package"
    );
    let exe = files.remove(0).canonicalize()?;
    ensure!(
        exe.starts_with(dest.canonicalize()?),
        "Invalid Python installation"
    );
    Ok((exe, false))
}

struct Package {
    root: PathBuf,
    stage: TempDir,
    file: TempDir,
    agent: catalog::Agent,
    fingerprint: String,
}

impl Package {
    fn finish(self, stop: CancellationToken) -> Result<()> {
        let dest = self.stage.path();
        let dist = &self.agent.dist;
        let info = &self.agent.info;
        let (exe, node) = match info["distribution"].as_str() {
            Some("binary") => (
                binary(&self.file.path().join("agent"), dest, dist, &stop)
                    .context(Failure("archive_invalid"))?,
                false,
            ),
            Some("npx") => npm(required(dist, "package")?, dest, &stop)?,
            Some("uvx") => uv(required(dist, "package")?, dest, &stop)?,
            _ => bail!(Failure("unsupported_distribution")),
        };
        ensure!(!stop.is_cancelled(), "Install cancelled");
        let command = exe
            .strip_prefix(dest.canonicalize()?)?
            .to_str()
            .context("Invalid command path")?
            .replace('\\', "/");
        archive::relative(&command)?;
        let receipt = json!({"directory":dest.file_name().and_then(|v|v.to_str()),"id":info["id"],"version":info["version"],
            "distribution":info["distribution"],"command":command,"node":node,"args":dist["args"],"env":dist["env"],"fingerprint":self.fingerprint});
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&serde_json::to_vec(&receipt)?)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join("active.json"))?;
        let _ = self.stage.keep();
        Ok(())
    }
}

pub(super) async fn prepare(host: &Host, id: &str, input: &Value) -> Result<Value> {
    let _lock = host.setup.acp_install.lock().await;
    let root = directory(&host.state, id)?;
    let agent = catalog::find(host, id).await?;
    for (k, field) in [
        ("expectedVersion", "version"),
        ("expectedDistribution", "distribution"),
    ] {
        if let Some(expected) = input.get(k) {
            ensure!(
                expected == &agent.info[field],
                "Registry changed. Search again to review the new version."
            );
        }
    }
    let fingerprint = digest(
        json!([
            agent.info["version"],
            agent.info["distribution"],
            agent.dist
        ])
        .to_string(),
    );
    let result = json!({"agentId":id,"version":agent.info["version"],"distribution":agent.info["distribution"],"prepared":true});
    if let Ok((receipt, _)) = current(&host.state, id)
        && receipt["fingerprint"] == fingerprint
    {
        return Ok(result);
    }
    fs::create_dir_all(&root)?;
    let stage = tempfile::Builder::new()
        .prefix("release-")
        .rand_bytes(16)
        .tempdir_in(&root)?;
    let file = tempfile::tempdir_in(&root)?;
    if agent.info["distribution"] == "binary" {
        let path = file.path().join("agent");
        let dist = &agent.dist;
        let stop = &host.shutdown;
        let sha = archive::download(
            &archive::http()?,
            required(dist, "archive")?,
            &path,
            None,
            None,
            |_, _| {
                ensure!(!stop.is_cancelled(), "Download cancelled");
                Ok(())
            },
        )
        .await
        .context(Failure("download_failed"))?;
        if let Some(sum) = dist["sha256"].as_str() {
            ensure!(sum.eq_ignore_ascii_case(&sha), Failure("checksum_mismatch"));
        }
    }
    let package = Package {
        root,
        stage,
        file,
        agent,
        fingerprint,
    };
    let token = host.shutdown.child_token();
    let guard = token.clone().drop_guard();
    tokio::task::spawn_blocking(move || package.finish(token)).await??;
    drop(guard);
    host.database.config_changes.send_modify(|n| *n += 1);
    Ok(result)
}

pub(super) async fn uninstall(host: &Host, id: &str) -> Result<Value> {
    let _lock = host.setup.acp_install.lock().await;
    let root = directory(&host.state, id)?;
    if !root.try_exists()? {
        return Ok(json!({"agentId":id,"removed":false}));
    }
    let retire=host.database.read(|db|{
        let cfg=providers::stored(db)?;
        for (instance,value) in cfg["providerInstances"].as_object().into_iter().flatten(){
            if value["driver"]!="acpRegistry"||value["config"]["agentId"]!=id{continue;}
            let used=db.query_row("SELECT EXISTS(SELECT 1 FROM outbox o JOIN threads t ON o.thread=t.id,
                json_each(t.data,'$.runs') r WHERE r.value->>'id'=o.run AND r.value->>'modelSelection'->>'instanceId'=?)",[instance],|r|r.get::<_,bool>(0))?;
            ensure!(!used,"Agent has a queued or active turn");
        }
        let retire=root.with_file_name(format!("removed-{}",crate::id()));
        fs::rename(&root,&retire)?;
        Ok(retire)
    })?;
    host.database.config_changes.send_modify(|n| *n += 1);
    tokio::fs::remove_dir_all(retire).await?;
    Ok(json!({"agentId":id,"removed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activates_a_binary_and_never_removes_custom_launch_arguments() {
        let state = tempfile::tempdir().unwrap();
        let root = directory(state.path(), "agent").unwrap();
        fs::create_dir_all(&root).unwrap();
        let stage = tempfile::Builder::new()
            .prefix("release-")
            .rand_bytes(16)
            .tempdir_in(&root)
            .unwrap();
        let file = tempfile::tempdir_in(&root).unwrap();
        fs::write(file.path().join("agent"), "offline").unwrap();
        let agent = catalog::Agent {
            info: json!({"id":"agent","version":"1","distribution":"binary"}),
            dist: json!({"archive":"https://example.com/tool","cmd":"bin/run","args":["acp"],"env":{"MODE":"acp"}}),
        };
        Package {
            root,
            stage,
            file,
            agent,
            fingerprint: "sha".into(),
        }
        .finish(CancellationToken::new())
        .unwrap();
        let mut profile = json!({"agentId":"agent","commandArgs":["--custom"]});
        runtime(state.path(), &mut profile);
        assert_eq!(profile["commandArgs"], json!(["acp", "--custom"]));
        assert_eq!(
            fs::read_to_string(profile["commandPath"].as_str().unwrap()).unwrap(),
            "offline"
        );
        assert_eq!(profile["environment"][0]["value"], "acp");
    }
}
