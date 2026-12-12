use super::*;
use std::{
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

const FRAME_LIMIT: u64 = 16 * 1024 * 1024;

pub struct Process {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    line: Vec<u8>,
}

impl Process {
    pub fn start(turn: &Turn, name: &str, args: &[&str]) -> Result<Self> {
        Self::launch(&turn.driver, &turn.profile, &turn.cwd, name, args)
    }

    pub(crate) fn launch(
        driver: &str,
        profile: &Value,
        cwd: &std::path::Path,
        name: &str,
        args: &[&str],
    ) -> Result<Self> {
        let path = crate::config::providers::binary(driver, profile)
            .with_context(|| format!("Install {name} and sign in before sending a message."))?;
        let mut command = Command::new(path);
        let extra = crate::policy::launch_args(driver, profile)?;
        // Codex app-server has subcommand-specific flags; retain argv[1].
        let split = usize::from(driver == "codex" && args.first() == Some(&"app-server"));
        command
            .current_dir(cwd)
            .args(&args[..split])
            .args(extra)
            .args(&args[split..])
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("T3CODE_HOME")
            .env_remove("T3CODE_DEV_AUTH_TOKEN")
            .env_remove("T3CODE_MCP_TOKEN")
            .env_remove("ELECTRON_RUN_AS_NODE");
        // Do not let the other provider implicitly select the caller's account.
        if name == "claude" {
            command
                .env_remove("OPENAI_API_KEY")
                .env_remove("CODEX_API_KEY");
        }
        if name == "codex" {
            command
                .env_remove("ANTHROPIC_API_KEY")
                .env_remove("CLAUDE_CODE_OAUTH_TOKEN");
        }
        crate::config::providers::environment(driver, profile, command.as_std_mut())?;
        if name == "claude" && args.first() == Some(&"auth") {
            command.env("BROWSER", "true");
        }
        crate::process::isolate(command.as_std_mut());
        let mut child = command
            .spawn()
            .with_context(|| format!("Failed to start {name}"))?;
        let stdin = child.stdin.take().context("Provider requires stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("Provider requires stdout")?);
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout,
            line: Vec::new(),
        })
    }

    pub async fn send(&mut self, value: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&value)?;
        ensure!(
            bytes.len() <= 40 * 1024 * 1024,
            "Provider request too large"
        );
        bytes.push(b'\n');
        self.raw(&bytes).await
    }

    pub(crate) async fn raw(&mut self, bytes: &[u8]) -> Result<()> {
        let stdin = self.stdin.as_mut().context("Provider closed")?;
        stdin.write_all(bytes).await?;
        stdin.flush().await?;
        Ok(())
    }

    pub(crate) async fn next_line(&mut self, limit: u64) -> Result<Option<String>> {
        let n = (&mut self.stdout)
            .take(limit + 1 - self.line.len() as u64)
            .read_until(b'\n', &mut self.line)
            .await?;
        if n == 0 {
            return Ok(None);
        }
        ensure!(self.line.len() as u64 <= limit, "Provider output too large");
        Ok(Some(String::from_utf8(std::mem::take(&mut self.line))?))
    }

    pub(crate) async fn finish(mut self, limit: u64) -> Result<Vec<u8>> {
        drop(self.stdin.take());
        let mut data = vec![];
        (&mut self.stdout)
            .take(limit + 1)
            .read_to_end(&mut data)
            .await?;
        ensure!(
            data.len() as u64 <= limit && self.child.wait().await?.success(),
            "Provider command failed"
        );
        Ok(data)
    }

    pub async fn next(&mut self) -> Result<Value> {
        loop {
            let size = (&mut self.stdout)
                .take(FRAME_LIMIT + 1 - self.line.len() as u64)
                .read_until(b'\n', &mut self.line)
                .await?;
            if size == 0 {
                let exit = self
                    .child
                    .try_wait()?
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "stdout closed".to_owned());
                bail!(
                    "Provider closed before completing this turn ({exit}). Check the provider installation and login."
                );
            }
            ensure!(
                self.line.len() as u64 <= FRAME_LIMIT,
                "Provider frame too large"
            );
            let mut line = std::mem::take(&mut self.line);
            if line.iter().all(u8::is_ascii_whitespace) {
                line.clear();
                continue;
            }
            return serde_json::from_slice(&line).context("Invalid JSON from provider");
        }
    }

    fn terminate_group(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id().and_then(|pid| i32::try_from(pid).ok()) {
            use nix::{
                sys::signal::{Signal, killpg},
                unistd::Pid,
            };
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }

    pub async fn done(mut self) {
        drop(self.stdin.take());
        if tokio::time::timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            self.terminate_group();
            let _ = self.child.kill().await;
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.terminate_group();
    }
}

pub struct Text {
    turn: Turn,
    key: String,
    value: String,
    last: Instant,
}

impl Text {
    pub fn new(turn: &Turn) -> Self {
        Self {
            turn: turn.clone(),
            key: id(),
            value: String::new(),
            last: Instant::now(),
        }
    }

    pub async fn append(&mut self, chunk: &str) -> Result<()> {
        let first = self.value.is_empty();
        ensure!(
            self.value.len() + chunk.len() <= 4 * 1024 * 1024,
            "Provider text exceeds limit"
        );
        self.value.push_str(chunk);
        if first || self.last.elapsed() >= Duration::from_millis(65) {
            self.turn
                .assistant(&self.key, self.value.clone(), true)
                .await?;
            self.last = Instant::now();
        }
        Ok(())
    }

    pub async fn finish(&mut self, complete: Option<&str>) -> Result<()> {
        let text = complete.filter(|s| !s.is_empty()).unwrap_or(&self.value);
        if !text.is_empty() {
            ensure!(
                text.len() <= 4 * 1024 * 1024,
                "Provider response exceeds limit"
            );
            self.turn
                .assistant(&self.key, text.to_owned(), false)
                .await?;
        }
        self.value.clear();
        self.key = id();
        Ok(())
    }
}

pub fn excerpt(s: &str) -> String {
    s.chars().take(64 * 1024).collect()
}
