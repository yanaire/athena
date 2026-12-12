use super::*;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use rusqlite::Connection;
use std::{
    collections::HashSet,
    io::{Read, Write},
};

pub(super) fn web(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|url| {
        url.username().is_empty()
            && url.password().is_none()
            && (url.scheme() == "https"
                || url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
    })
}

fn key(profile: &Value) -> String {
    format!("acp-env:{}", identity("acpRegistry", profile))
}

fn inject(profile: &mut Value, values: &Value) -> Result<()> {
    let vars = values.as_object().context("Missing credentials")?;
    ensure!(
        !vars.is_empty() && vars.len() <= 16,
        "Invalid credential count"
    );
    let mut current = profile["environment"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for (name, value) in vars {
        ensure!(
            providers::valid_name(name)
                && value
                    .as_str()
                    .is_some_and(|s| s.len() <= 16384 && !s.contains('\0')),
            "Invalid credential"
        );
        current.push(json!({"name":name,"value":value}));
    }
    profile["environment"] = json!(current);
    Ok(())
}

pub(crate) fn load_credentials(host: &Host, db: &Connection, profile: &mut Value) -> Result<()> {
    if let Some(text) = vault::get(host, db, &key(profile))? {
        inject(profile, &serde_json::from_str(&text)?)?;
    }
    Ok(())
}

pub(in crate::setup) fn methods(host: &Host, profile: &Value) -> Result<Value> {
    Ok(host
        .database
        .record("acp-methods", &identity("acpRegistry", profile))?
        .unwrap_or_else(|| json!([])))
}

pub(crate) async fn discover(host: &Host, input: &Value) -> Result<()> {
    let instance = required(input, "instanceId")?;
    let settings = host.database.settings()?;
    if settings["providerInstances"][instance]["driver"] != "acpRegistry" {
        return Ok(());
    }
    let profile = profile(host, instance)?;
    if host
        .database
        .record("acp-methods", &identity("acpRegistry", &profile))?
        .is_none()
    {
        let root = host.state.join("provider-setup");
        tokio::fs::create_dir_all(&root).await?;
        tokio::time::timeout(
            Duration::from_secs(24),
            Client::open(host, &profile, &root, false),
        )
        .await??;
    }
    Ok(())
}

pub(super) async fn logout(host: &Host, profile: &Value) -> Result<()> {
    let folder = host.state.join("provider-setup");
    tokio::fs::create_dir_all(&folder).await?;
    let scope = key(profile);
    let local = host
        .database
        .read(|db| Ok(vault::get(host, db, &scope)?.is_some()))?;
    if local {
        host.database.read(|db| vault::remove(db, &scope))?;
    } else {
        let mut conn = Client::open(host, profile, &folder, false).await?;
        ensure!(conn.can_logout(), Failure("logout_unsupported"));
        conn.call("logout", json!({})).await?;
    }
    Ok(())
}

pub(in crate::setup) async fn run(job: &mut Job, host: &Host, cwd: &Path) -> Result<Value> {
    if job.method == "logout" {
        logout(host, &job.profile).await?;
        return Ok(json!({"status":"unauthenticated","canLogout":false}));
    }
    let mut conn = Client::open(host, &job.profile, cwd, true).await?;
    let method = conn.hello["authMethods"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|v| v["id"] == job.method)
        .context("Selected sign-in method is no longer available")?
        .clone();
    let mut save = None;
    match method["type"].as_str().unwrap_or("agent") {
        "agent" => {
            conn.invoke(
                "authenticate",
                json!({"methodId":job.method}),
                Some((job, host)),
            )
            .await?;
        }
        "terminal" => {
            drop(conn);
            terminal(job, host, cwd, &method).await?;
            conn = Client::open(host, &job.profile, cwd, false).await?;
        }
        "env_var" => {
            drop(conn);
            let mut names = HashSet::new();
            let mut fields = vec![];
            for field in method["vars"].as_array().context("No credential fields")? {
                let name = required(field, "name")?;
                ensure!(
                    providers::valid_name(name) && names.insert(name) && fields.len() < 16,
                    "Invalid credential field"
                );
                let label = field["label"]
                    .as_str()
                    .or(field["displayName"].as_str())
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && v.len() <= 256)
                    .unwrap_or(name);
                fields.push(json!({"name":name,"label":label,"secret":true}));
            }
            ensure!(!fields.is_empty(), "No credential fields");
            job.wait(
                host,
                json!({"type":"credentials","id":id(),"fields":fields}),
            )?;
            let answer = job.answer().await?;
            let mut profile = job.profile.clone();
            inject(&mut profile, &answer["values"])?;
            conn = Client::open_with(host, &job.profile, &profile, cwd, false).await?;
            save = Some(answer["values"].to_string());
        }
        _ => bail!("Unsupported ACP login method"),
    }
    job.verifying(host)?;
    let mut result = conn.verify(host, &job.instance, cwd).await?;
    if let Some(text) = save {
        ensure!(!job.stop.is_cancelled(), "Sign-in cancelled");
        host.database
            .read(|db| vault::set(host, db, &key(&job.profile), &text))?;
        result["canLogout"] = json!(true);
    }
    Ok(result)
}

struct Child(Box<dyn portable_pty::Child + Send + Sync>);
impl Drop for Child {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn terminal(job: &mut Job, host: &Host, cwd: &Path, method: &Value) -> Result<()> {
    let profile = &job.profile;
    let exe = providers::binary("acpRegistry", profile).context("Agent missing")?;
    let mut cmd = CommandBuilder::new(&exe);
    cmd.cwd(cwd);
    for args in [&profile["commandArgs"], &method["args"]] {
        if let Some(args) = args.as_array() {
            ensure!(args.len() <= 160, "Too many login arguments");
            for arg in args {
                cmd.arg(
                    arg.as_str()
                        .filter(|v| v.len() <= 4096 && !v.contains('\0'))
                        .context("Invalid login argument")?,
                );
            }
        }
    }
    let mut env = std::process::Command::new(&exe);
    providers::environment("acpRegistry", profile, &mut env)?;
    for (k, v) in env.get_envs() {
        if let Some(v) = v {
            cmd.env(k, v);
        }
    }
    if let Some(changes) = method["env"].as_object() {
        ensure!(changes.len() <= 64, "Too many login variables");
        for (k, v) in changes {
            ensure!(providers::valid_name(k), "Invalid login variable");
            cmd.env(
                k,
                v.as_str()
                    .filter(|v| v.len() <= 4096 && !v.contains('\0'))
                    .context("Invalid login environment")?,
            );
        }
    }
    for key in [
        "T3CODE_HOME",
        "T3CODE_MCP_TOKEN",
        "T3CODE_DEV_AUTH_TOKEN",
        "ELECTRON_RUN_AS_NODE",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("TERM", "xterm-256color");
    let pair = native_pty_system().openpty(PtySize {
        cols: 80,
        rows: 24,
        ..Default::default()
    })?;
    let mut child = Child(pair.slave.spawn_command(cmd)?);
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let (tx, mut rx) = mpsc::channel(32);
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let (input, mut writes) = mpsc::channel::<Vec<u8>>(16);
    std::thread::spawn(move || {
        while let Some(buf) = writes.blocking_recv() {
            if writer.write_all(&buf).and_then(|_| writer.flush()).is_err() {
                break;
            }
        }
    });
    let id = id();
    let mut output = String::new();
    let mut offset = 0usize;
    let mut eof = false;
    let mut partial = Vec::new();
    job.wait(
        host,
        json!({"type":"terminal","id":id,"output":"","outputOffset":0}),
    )?;
    loop {
        tokio::select! {
            msg=rx.recv(),if !eof=>{
                let Some(bytes)=msg else{eof=true;continue;};
                partial.extend_from_slice(&bytes);
                let end=std::str::from_utf8(&partial).err().filter(|e|e.error_len().is_none()).map(|e|e.valid_up_to()).unwrap_or(partial.len());
                output.push_str(&String::from_utf8_lossy(&partial[..end]));
                partial.drain(..end);
                let drop=output.ceil_char_boundary(output.len().saturating_sub(16384));
                offset+=output[..drop].encode_utf16().count();
                output.drain(..drop);
                job.wait(host,json!({"type":"terminal","id":id,"output":output,"outputOffset":offset}))?;
            }
            reply=job.answer()=>{
                let response=reply?;
                if let Some(size)=response.get("size"){
                    let cols=size["cols"].as_u64().unwrap_or(80).clamp(1,500)as u16;
                    let rows=size["rows"].as_u64().unwrap_or(24).clamp(1,200)as u16;
                    pair.master.resize(PtySize{cols,rows,..Default::default()})?;
                }
                let data=response["data"].as_str().unwrap_or_default();
                let bytes=if response["binary"]==true{data.encode_utf16().map(u8::try_from).collect::<Result<_,_>>()?}else{data.as_bytes().to_vec()};
                input.try_send(bytes).map_err(|_|anyhow::anyhow!("Login terminal is busy"))?;
            }
            _=tokio::time::sleep(Duration::from_millis(75))=>{
                if let Some(status)=child.0.try_wait()?{ensure!(status.success(),"Provider login failed");return Ok(());}
            }
        }
    }
}
