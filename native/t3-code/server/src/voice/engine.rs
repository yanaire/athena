use super::*;
use std::{path::PathBuf, process::Stdio, time::Instant};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
    sync::{Mutex, MutexGuard},
};
use tokio_util::sync::CancellationToken;

type Response = (Value, Vec<f32>);

/// A lease takes the current process out of its slot. Only a successful
/// final reply puts it back. Dropping an HTTP or websocket request during
/// a frame write therefore kills a half-used child instead of reusing it.
#[derive(Default)]
pub struct Slot(Mutex<Option<Process>>);
pub struct Lease<'a> {
    slot: MutexGuard<'a, Option<Process>>,
    process: Process,
}
struct Process {
    id: String,
    acceleration: String,
    _child: Child,
    input: ChildStdin,
    output: ChildStdout,
    _lib: store::LibraryDir,
    cancel: CancellationToken,
    last: Instant,
    capabilities: Value,
}
fn exe() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let filename = format!("t3-audio{}", std::env::consts::EXE_SUFFIX);
    let next = exe.with_file_name(&filename);
    if cfg!(debug_assertions)
        && !next.is_file()
        && exe
            .parent()
            .and_then(|d| d.file_name())
            .is_some_and(|n| n == "deps")
    {
        return Ok(exe.parent().unwrap().with_file_name(filename));
    }
    #[cfg(test)]
    if !next.is_file() {
        // Cargo can put unit tests under <profile>/build/<crate>/<hash>/out
        // instead of deps, including when the workspace shares a target dir.
        if let Some(build) = exe.ancestors().find(|dir| dir.ends_with("build")) {
            let helper = build.with_file_name(&filename);
            if helper.is_file() {
                return Ok(helper);
            }
        }
    }
    ensure!(
        next.is_file(),
        "Install the t3-audio helper next to the Rust T3 executable"
    );
    Ok(next)
}

impl Process {
    async fn new(host: &Shared, id: &str, speak: bool, acceleration: &str) -> Result<Self> {
        let model = store::model(id, speak)?;
        let cloned = host.clone();
        let (lib, path, espeak, vad) = tokio::task::spawn_blocking(move || -> Result<_> {
            let file = model.get("file").unwrap_or(model);
            let path = store::verified(&cloned, file)?;
            let espeak = model
                .get("espeakData")
                .map(|f| store::verified(&cloned, f))
                .transpose()?;
            Ok((
                store::extract(&cloned, speak)?,
                path,
                espeak,
                if speak {
                    None
                } else {
                    store::detector(&cloned)
                },
            ))
        })
        .await??;
        let mut command = tokio::process::Command::new(exe()?);
        command
            .env_clear()
            .current_dir(lib.library.parent().unwrap())
            .arg(if speak { "speak" } else { "transcribe" })
            .arg(&lib.library)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let cache = host.state.join("speech/cache");
        for name in [
            "WINDIR",
            "SystemRoot",
            "LANG",
            "LC_ALL",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.env("HOME", &cache);
        if let Some(data) = espeak {
            command
                .env("AUDIOCPP_ESPEAK_DATA", data)
                .env("AUDIOCPP_ESPEAK_CACHE", &cache);
        }
        let mut child = command
            .spawn()
            .context("Could not launch the private T3 audio worker")?;
        let mut p = Process {
            id: id.to_string(),
            acceleration: acceleration.to_string(),
            input: child.stdin.take().unwrap(),
            output: child.stdout.take().unwrap(),
            _child: child,
            _lib: lib,
            cancel: host.shutdown.clone(),
            last: Instant::now(),
            capabilities: Value::Null,
        };
        if !speak {
            let (info, _) = p.invoke(&json!({"op":"devices"}), &[]).await?;
            *host.voice.devices.lock().unwrap() = info["devices"].clone();
        }
        let backend = if acceleration == "cpu" {
            json!("cpu")
        } else {
            store::runtime(speak)?["backend"].clone()
        };
        let (caps,_)=p.invoke(&json!({"op":"load","path":path,"vad":vad,"acceleration":acceleration,"backend":backend,"align":id=="word-timing"}),&[]).await?;
        p.capabilities = caps;
        Ok(p)
    }

    async fn invoke(&mut self, msg: &Value, pcm: &[f32]) -> Result<Response> {
        let header = serde_json::to_vec(msg)?;
        ensure!(
            header.len() <= 1024 * 1024 && pcm.len() <= MAX_SAMPLES,
            "Voice request is too large"
        );
        let request = async {
            self.input.write_u32_le(header.len() as u32).await?;
            self.input.write_u32_le(pcm.len() as u32).await?;
            self.input.write_all(&header).await?;
            for block in pcm.chunks(16384) {
                let bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
                self.input.write_all(&bytes).await?;
            }
            self.input.flush().await?;
            let len = self.output.read_u32_le().await.context(
                "The audio worker exited unexpectedly. Try the CPU backend or reload the model.",
            )?;
            let samples = self.output.read_u32_le().await?;
            ensure!(
                len <= 1024 * 1024 && samples <= 8_000_000,
                "Invalid audio worker frame"
            );
            let mut bytes = vec![0; len as usize];
            self.output.read_exact(&mut bytes).await?;
            let reply: Value = serde_json::from_slice(&bytes)?;
            if let Some(error) = reply["error"].as_str() {
                bail!("{error}");
            }
            let mut output = vec![0; samples as usize * 4];
            self.output.read_exact(&mut output).await?;
            let audio = output
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            Ok((reply, audio))
        };
        tokio::select! {
            _=self.cancel.cancelled()=>bail!("Closing audio worker"),
            result=tokio::time::timeout(Duration::from_secs(300),request)=>result.context("Speech engine timed out")?,
        }
    }
}

impl Slot {
    pub fn state(&self, id: &str, accel: &str) -> &'static str {
        let Ok(guard) = self.0.try_lock() else {
            return "busy";
        };
        if guard
            .as_ref()
            .is_some_and(|p| p.id == id && p.acceleration == accel)
        {
            "loaded"
        } else {
            "unloaded"
        }
    }
    pub fn unload(&self) -> Result<()> {
        let mut slot = self.0.try_lock().context("Speech engine busy")?;
        *slot = None;
        Ok(())
    }
    pub fn retire(&self, seconds: u64) {
        if let Ok(mut slot) = self.0.try_lock()
            && slot
                .as_ref()
                .is_some_and(|p| p.last.elapsed().as_secs() >= seconds)
        {
            *slot = None;
        }
    }
    pub async fn open(
        &self,
        host: &Shared,
        id: &str,
        speak: bool,
        accel: &str,
    ) -> Result<Lease<'_>> {
        let mut slot = self.0.try_lock().context("Speech engine busy")?;
        let process = match slot
            .take()
            .filter(|p| p.id == id && p.acceleration == accel)
        {
            Some(worker) => worker,
            None => Process::new(host, id, speak, accel).await?,
        };
        Ok(Lease { slot, process })
    }
}
impl Lease<'_> {
    pub fn caps(&self) -> &Value {
        &self.process.capabilities
    }
    pub async fn call(&mut self, input: &Value, pcm: &[f32]) -> Result<Response> {
        self.process.invoke(input, pcm).await
    }
    pub fn release(mut self, seconds: u64) {
        if seconds > 0 {
            self.process.last = Instant::now();
            *self.slot = Some(self.process);
        }
    }
}

pub fn timeout(settings: &Value) -> u64 {
    match settings["speechModelUnloadTimeout"].as_str() {
        Some("never") => u64::MAX,
        Some("immediately") => 0,
        Some("min_2") => 120,
        Some("min_5") => 300,
        Some("min_10") => 600,
        Some("hour_1") => 3600,
        _ => 900,
    }
}
pub fn acceleration(settings: &Value) -> &str {
    settings["speechAcceleration"].as_str().unwrap_or("auto")
}

pub fn language(available: &Value, wanted: &str) -> Option<String> {
    if wanted == "auto" || wanted.is_empty() {
        return None;
    }
    let langs = available
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let wanted = wanted.to_ascii_lowercase().replace('_', "-");
    let base = wanted.split('-').next().unwrap_or(&wanted);
    langs
        .clone()
        .find(|v| v.eq_ignore_ascii_case(&wanted))
        .or_else(|| langs.clone().find(|v| v.eq_ignore_ascii_case(base)))
        .or_else(|| {
            langs.into_iter().find(|v| {
                v.split('-')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(base))
            })
        })
        .map(str::to_owned)
}
