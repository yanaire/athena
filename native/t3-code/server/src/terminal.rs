//! PTYs belong to the host, independent of any particular websocket. Each
//! subscriber takes a consistent snapshot before switching to ordered deltas.
use crate::{Host, Shared, flag, id, now, required, rpc::Stream};
use anyhow::{Context, Result, bail, ensure};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
};
use tokio::sync::{broadcast, watch};

const HISTORY_LIMIT: usize = 512 * 1024;
type Key = (String, String);

pub struct Terminals {
    sessions: Mutex<BTreeMap<Key, Arc<Session>>>,
    changed: watch::Sender<()>,
    manager: String,
    pub(crate) output: watch::Sender<()>,
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            sessions: Mutex::default(),
            changed: watch::channel(()).0,
            manager: id(),
            output: watch::channel(()).0,
        }
    }
}

struct Session {
    state: Mutex<State>,
    events: broadcast::Sender<Value>,
    output: watch::Sender<()>,
    changed: watch::Sender<()>,
}

struct Process {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writes: mpsc::SyncSender<Vec<u8>>,
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct State {
    summary: Value,
    process: Option<Process>,
    history: String,
    byte_offset: u64,
    generation: String,
    sequence: u64,
    size: PtySize,
}

fn key(input: &Value) -> Result<Key> {
    let terminal = required(input, "terminalId")?;
    ensure!(terminal.len() <= 128, "Invalid terminal id");
    Ok((required(input, "threadId")?.to_owned(), terminal.to_owned()))
}

fn size(input: &Value) -> Result<PtySize> {
    let cols = input["cols"].as_u64().unwrap_or(100);
    let rows = input["rows"].as_u64().unwrap_or(30);
    ensure!(
        (1..=1000).contains(&cols) && (1..=500).contains(&rows),
        "Invalid PTY size"
    );
    Ok(PtySize {
        rows: rows as u16,
        cols: cols as u16,
        ..Default::default()
    })
}

fn suffix(text: &str, limit: usize) -> &str {
    let start = text.ceil_char_boundary(text.len().saturating_sub(limit));
    if start == 0 {
        return text;
    }
    // Avoid replaying a partial terminal escape (including OSC hyperlinks)
    // after truncating the history. Prefer the next complete line.
    let tail = &text[start..];
    if let Some((_, line)) = tail.split_once('\n') {
        line
    } else {
        tail
    }
}

impl State {
    fn snapshot(&self, input: &Value) -> Value {
        let mut snap = self.summary.clone();
        let limit = input["maxHistoryBytes"]
            .as_u64()
            .unwrap_or(HISTORY_LIMIT as u64)
            .min(HISTORY_LIMIT as u64) as usize;
        snap["history"] = json!(suffix(&self.history, limit));
        snap["sequence"] = json!(self.sequence);
        snap["sessionGeneration"] = json!(self.generation);
        snap["supportsConditionalWrites"] = json!(true);
        snap["cols"] = json!(self.size.cols);
        snap["rows"] = json!(self.size.rows);
        snap
    }

    fn emit(&mut self, session: &Session, mut event: Value) {
        self.sequence += 1;
        event["threadId"] = self.summary["threadId"].clone();
        event["terminalId"] = self.summary["terminalId"].clone();
        event["sequence"] = json!(self.sequence);
        self.summary["updatedAt"] = json!(now());
        let notify = event["type"] != "output";
        let _ = session.events.send(event);
        session.output.send_replace(());
        if notify {
            session.changed.send_replace(());
        }
    }

    fn output(&mut self, session: &Session, data: &str) {
        if data.is_empty() || self.process.is_none() {
            return;
        }
        self.history.push_str(data);
        self.byte_offset = self.byte_offset.saturating_add(data.len() as u64);
        if self.history.len() > HISTORY_LIMIT + 16 * 1024 {
            self.history = suffix(&self.history, HISTORY_LIMIT).to_owned();
        }
        self.emit(session, json!({"type":"output","data":data}));
        #[cfg(unix)]
        if let Some(pid) = self
            .process
            .as_ref()
            .and_then(|p| p.master.process_group_leader())
        {
            let busy = pid > 0 && Some(i64::from(pid)) != self.summary["pid"].as_i64();
            if self.summary["hasRunningSubprocess"] != busy {
                self.summary["hasRunningSubprocess"] = json!(busy);
                self.emit(session,json!({"type":"activity","label":self.summary["label"],"hasRunningSubprocess":busy}));
            }
        }
    }
}

fn decode(bytes: &mut Vec<u8>, eof: bool) -> String {
    let mut start = 0;
    let mut output = String::new();
    while start < bytes.len() {
        match std::str::from_utf8(&bytes[start..]) {
            Ok(s) => {
                output.push_str(s);
                start = bytes.len();
            }
            Err(e) => {
                let end = start + e.valid_up_to();
                output
                    .push_str(std::str::from_utf8(&bytes[start..end]).expect("valid UTF-8 prefix"));
                start = end;
                match e.error_len() {
                    Some(n) => {
                        output.push('\u{fffd}');
                        start += n;
                    }
                    None if eof => {
                        output.push('\u{fffd}');
                        start = bytes.len();
                    }
                    None => break,
                }
            }
        }
    }
    bytes.drain(..start);
    output
}

impl Session {
    fn start(host: &Host, input: &Value, changed: watch::Sender<()>) -> Result<Arc<Self>> {
        let cwd = host.roots.cwd(input)?;
        let worktree = input["worktreePath"]
            .as_str()
            .map(|p| host.roots.resolve(p.as_ref()))
            .transpose()?;
        let size = size(input)?;
        let pair = native_pty_system().openpty(size)?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let shell = env::var_os(if cfg!(windows) { "COMSPEC" } else { "SHELL" })
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
            .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "cmd.exe" } else { "/bin/sh" }));
        let mut cmd = CommandBuilder::new(&shell);
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if let Some(env) = input["env"].as_object() {
            ensure!(env.len() <= 128, "Too many terminal variables");
            for (key, value) in env {
                let value = value.as_str().context("Invalid environment value")?;
                ensure!(
                    !key.is_empty()
                        && key.len() <= 128
                        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        && value.len() <= 32768
                        && !value.contains('\0'),
                    "Invalid environment"
                );
                cmd.env(key, value);
            }
        }
        let child = pair.slave.spawn_command(cmd)?;
        let pid = child.process_id();
        drop(pair.slave);
        let (writes, rx) = mpsc::sync_channel::<Vec<u8>>(32);
        let state = State {
            summary: json!({"threadId":input["threadId"],"terminalId":input["terminalId"],
                "cwd":cwd,"worktreePath":worktree,"status":"running","pid":pid,
                "exitCode":null,"exitSignal":null,"hasRunningSubprocess":false,
                "label":shell.file_name().unwrap_or_default().to_string_lossy(),"updatedAt":now()}),
            process: Some(Process {
                child,
                master: pair.master,
                writes,
            }),
            history: String::new(),
            byte_offset: 0,
            generation: id(),
            sequence: 0,
            size,
        };
        let session = Arc::new(Self {
            state: Mutex::new(state),
            events: broadcast::channel(128).0,
            changed,
            output: host.terminals.output.clone(),
        });
        thread::Builder::new()
            .name("t3code-pty-in".into())
            .spawn(move || {
                for buffer in rx {
                    if writer
                        .write_all(&buffer)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        let weak = Arc::downgrade(&session);
        thread::Builder::new()
            .name("t3code-pty-out".into())
            .spawn(move || {
                let mut buf = [0; 8192];
                let mut pending = Vec::new();
                loop {
                    let count = match reader.read(&mut buf) {
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => 0,
                        Ok(n) => n,
                    };
                    let Some(session) = weak.upgrade() else {
                        return;
                    };
                    pending.extend_from_slice(&buf[..count]);
                    let data = decode(&mut pending, count == 0);
                    let mut state = session.state.lock().unwrap();
                    state.output(&session, &data);
                    if count == 0 {
                        let Some(mut process) = state.process.take() else {
                            break;
                        };
                        let code = process.child.wait().ok().map(|s| s.exit_code());
                        state.summary["status"] = json!("exited");
                        state.summary["exitCode"] = json!(code);
                        state.summary["hasRunningSubprocess"] = json!(false);
                        state.summary["pid"] = Value::Null;
                        state.emit(
                            &session,
                            json!({"type":"exited","exitCode":code,"exitSignal":null}),
                        );
                        break;
                    }
                }
            })?;
        Ok(session)
    }

    fn close(&self) {
        let mut s = self.state.lock().unwrap();
        s.process.take();
        s.emit(self, json!({"type":"closed"}));
    }

    fn subscribe(&self, input: &Value) -> (Value, broadcast::Receiver<Value>) {
        let s = self.state.lock().unwrap();
        (
            json!({"type":"snapshot","snapshot":s.snapshot(input)}),
            self.events.subscribe(),
        )
    }
}

impl Host {
    fn terminal(&self, method: &str, input: &Value) -> Result<Arc<Session>> {
        let key = key(input)?;
        let mut sessions = self.terminals.sessions.lock().unwrap();
        let open = matches!(method, "terminal.attach" | "terminal.open");
        if let Some(session) = sessions.get(&key) {
            // Reconnecting viewers replay their original launch options.
            // An exit while hidden must not turn that replay into a new PTY.
            let restart = method == "terminal.open"
                || (method == "terminal.attach"
                    && !flag(input, "resume")
                    && flag(input, "restartIfNotRunning"));
            if !restart || session.state.lock().unwrap().process.is_some() {
                return Ok(session.clone());
            }
        }
        ensure!(open, "Unknown terminal");
        ensure!(
            !self.shutdown.is_cancelled() && (sessions.len() < 64 || sessions.contains_key(&key)),
            "Terminal limit reached"
        );
        let session = Session::start(self, input, self.terminals.changed.clone())?;
        if let Some(old) = sessions.insert(key, session.clone()) {
            old.close();
        }
        self.terminals.changed.send_replace(());
        self.terminals.output.send_replace(());
        Ok(session)
    }

    /// All local panes take cursors from the same PTY history. Only transmit
    /// appended bytes unless the generation changed or replay fell behind.
    pub(crate) fn local_terminals(&self, input: &Value) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let map = self.terminals.sessions.lock().unwrap();
        let mut list = Vec::new();
        for ((tid, terminal), session) in map.iter().filter(|((tid, _), _)| tid == thread) {
            let _ = tid;
            let state = session.state.lock().unwrap();
            let cursor = &input["cursors"][terminal];
            let offset = cursor["offset"]
                .as_u64()
                .and_then(|n| state.byte_offset.checked_sub(n))
                .and_then(|diff| state.history.len().checked_sub(diff as usize))
                .filter(|n| {
                    cursor["generation"] == state.generation && state.history.is_char_boundary(*n)
                });
            let mut v = state.summary.clone();
            v["offset"] = json!(state.byte_offset);
            v["generation"] = json!(state.generation);
            v["reset"] = json!(offset.is_none());
            v["delta"] = json!(&state.history[offset.unwrap_or(0)..]);
            v["cols"] = json!(state.size.cols);
            v["rows"] = json!(state.size.rows);
            list.push(v);
        }
        Ok(json!({"terminals":list}))
    }

    pub(crate) fn observe_terminal(&self, input: &Value) -> Result<Value> {
        let session = self.terminal("terminal.observe", input)?;
        Ok(session.state.lock().unwrap().snapshot(input))
    }

    pub fn terminal_request(&self, method: &str, input: &Value) -> Result<Value> {
        if method == "terminal.close" {
            let thread = required(input, "threadId")?;
            let terminal = input["terminalId"].as_str();
            self.terminals.sessions.lock().unwrap().retain(|(t, k), v| {
                if t == thread && terminal.is_none_or(|target| target == k) {
                    v.close();
                    false
                } else {
                    true
                }
            });
            return Ok(Value::Null);
        }
        let session = self.terminal(method, input)?;
        let mut state = session.state.lock().unwrap();
        match method {
            "terminal.open" => return Ok(state.snapshot(input)),
            "terminal.write" => {
                if let Some(pid) = input["expectedPid"].as_u64() {
                    ensure!(state.summary["pid"] == pid, "Process changed");
                }
                let data = input["data"].as_str().context("Missing input")?;
                ensure!(data.encode_utf16().count() <= 65536, "Input is too large");
                let bytes = if flag(input, "binary") {
                    data.chars()
                        .map(|c| u8::try_from(c as u32))
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    data.as_bytes().to_vec()
                };
                state
                    .process
                    .as_ref()
                    .context("Terminal stopped")?
                    .writes
                    .try_send(bytes)
                    .context("Terminal input queue full")?;
            }
            "terminal.resize" => {
                let size = size(input)?;
                state
                    .process
                    .as_ref()
                    .context("Terminal stopped")?
                    .master
                    .resize(size)?;
                state.size = size;
                let activity = json!({"type":"activity","hasRunningSubprocess":state.summary["hasRunningSubprocess"],
                    "label":state.summary["label"],"cols":size.cols,"rows":size.rows});
                state.emit(&session, activity);
            }
            "terminal.clear" => {
                state.history.clear();
                state.byte_offset = 0;
                state.generation = id();
                state.emit(&session, json!({"type":"cleared"}));
            }
            _ => bail!("Unknown terminal operation"),
        }
        Ok(Value::Null)
    }
}

pub async fn events(host: Shared, method: &str, input: &Value, stream: &Stream) -> Result<Value> {
    if method == "subscribeTerminalMetadata" {
        let mut rx = host.terminals.changed.subscribe();
        loop {
            rx.borrow_and_update();
            let terminals = host
                .terminals
                .sessions
                .lock()
                .unwrap()
                .values()
                .map(|s| s.state.lock().unwrap().summary.clone())
                .collect::<Vec<_>>();
            stream.one(json!({"type":"snapshot","managerId":host.terminals.manager,"terminals":terminals})).await?;
            rx.changed().await?;
        }
    }
    let (method, params) = (method.to_string(), input.clone());
    let session = tokio::task::spawn_blocking(move || host.terminal(&method, &params)).await??;
    loop {
        let (snap, mut rx) = session.subscribe(input);
        stream.one(snap).await?;
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let closed = event["type"] == "closed";
                    stream.one(event).await?;
                    if closed {
                        return Ok(Value::Null);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => break,
                Err(_) => return Ok(Value::Null),
            }
        }
    }
}

impl Terminals {
    pub(crate) fn uses(&self, root: &std::path::Path) -> Result<bool> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| anyhow::anyhow!("Terminal state unavailable"))?;
        for live in sessions.values() {
            let state = live
                .state
                .lock()
                .map_err(|_| anyhow::anyhow!("Terminal state unavailable"))?;
            if state.process.is_some()
                && ["cwd", "worktreePath"].iter().any(|key| {
                    state.summary[*key]
                        .as_str()
                        .is_some_and(|path| std::path::Path::new(path).starts_with(root))
                })
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Terminals {
    pub(crate) fn roots(&self) -> BTreeMap<u32, Value> {
        let mut roots = BTreeMap::new();
        if let Ok(sessions) = self.sessions.lock() {
            for ((thread, key), live) in sessions.iter() {
                if let Ok(state) = live.state.lock()
                    && state.process.is_some()
                    && let Some(pid) = state.summary["pid"].as_u64()
                {
                    roots.insert(pid as u32, json!({"threadId":thread,"terminalId":key}));
                }
            }
        }
        roots
    }
}

#[cfg(all(test, unix))]
mod resume_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_utf8_and_binary() {
        let mut data = vec![b'X', 0xed, 0x95];
        assert_eq!(decode(&mut data, false), "X");
        data.extend_from_slice(&[0x9c, 0xff, b'Y']);
        assert_eq!(decode(&mut data, false), "한�Y");
        assert!(data.is_empty());
    }
}
