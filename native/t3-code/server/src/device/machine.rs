use super::*;
use std::{
    env,
    process::{Command, Stdio},
    time::Instant,
};

pub(super) struct Machine {
    pub cfg: Value,
    pub state: PathBuf,
    pub stop: CancellationToken,
}
fn sdk() -> Option<PathBuf> {
    for env_name in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(p) = env::var_os(env_name)
            .map(PathBuf::from)
            .filter(|v| v.is_dir() && v.is_absolute())
        {
            return Some(p);
        }
    }
    let home = env::home_dir()?;
    [
        "Library/Android/sdk",
        "Android/Sdk",
        "AppData/Local/Android/Sdk",
    ]
    .iter()
    .map(|dir| home.join(dir))
    .find(|p| p.is_dir())
}
pub(super) fn locate(name: &str) -> Option<PathBuf> {
    crate::config::executable(name).or_else(|| {
        let directory = match name {
            "adb" => "platform-tools",
            "emulator" => "emulator",
            _ => return None,
        };
        let tool = sdk()?
            .join(directory)
            .join(format!("{name}{}", env::consts::EXE_SUFFIX));
        tool.is_file().then_some(tool)
    })
}
// SSH and adb shell both join their arguments through a remote shell.
// Quote at each boundary separately and never accept a command from RPC.
pub(super) fn shell_word(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._:=@-+".contains(&b))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
pub(super) fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|v| shell_word(v)).collect()
}
pub(super) fn ssh(cfg: &Value) -> Result<Command> {
    let target = required(cfg, "target")?;
    ensure!(
        target.len() <= 300
            && !target.starts_with('-')
            && target
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"--@._[]:".contains(&v)),
        "Invalid SSH host"
    );
    let mut cmd = Command::new(locate("ssh").context("SSH unavailable")?);
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=9",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ClearAllForwardings=yes",
    ]);
    if let Some(port) = cfg["port"].as_u64() {
        ensure!((1..=65535).contains(&port), "Invalid SSH port");
        cmd.arg("-p").arg(port.to_string());
    }
    if let Some(identity) = cfg["identityFile"].as_str().filter(|s| !s.is_empty()) {
        ensure!(
            identity.len() <= 2048 && !identity.chars().any(char::is_control),
            "Invalid SSH key path"
        );
        cmd.arg("-i").arg(identity);
    }
    cmd.arg("--").arg(target);
    Ok(cmd)
}
impl Machine {
    pub fn new(host: &Host, cfg: &Value) -> Result<Self> {
        ensure!(matches!(s(cfg, "kind"), "local" | "ssh"), "Invalid machine");
        Ok(Self {
            state: host.state.clone(),
            cfg: cfg.clone(),
            stop: host.shutdown.clone(),
        })
    }
    pub fn remote(&self) -> bool {
        self.cfg["kind"] == "ssh"
    }
    pub fn command(&self, tool: &str, args: &[&str]) -> Result<Command> {
        ensure!(
            !tool.is_empty()
                && args.len() < 140
                && args.iter().all(|a| !a.contains('\0') && a.len() <= 120_000),
            "Invalid device arguments"
        );
        if self.remote() {
            let mut cmd = ssh(&self.cfg)?;
            let mut parts = vec![shell_word(tool)];
            parts.extend(words(args));
            cmd.arg(parts.join(" "));
            Ok(cmd)
        } else {
            let mut cmd = Command::new(if Path::new(tool).is_absolute() {
                PathBuf::from(tool)
            } else {
                locate(tool).with_context(|| format!("{tool} unavailable"))?
            });
            cmd.args(args);
            if let Some(root) = sdk() {
                cmd.env("ANDROID_HOME", root);
            }
            Ok(cmd)
        }
    }
    pub fn run(&self, tool: &str, args: &[&str], stdin: &[u8], seconds: u64) -> Result<Vec<u8>> {
        let mut cmd = self.command(tool, args)?;
        process::controlled(
            &mut cmd,
            stdin,
            &[0],
            seconds,
            24 * 1024 * 1024,
            "device command",
            Some(&self.stop),
        )
    }
    pub fn text(&self, tool: &str, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run(tool, args, &[], 15)?)
            .trim()
            .to_owned())
    }
    pub fn adb(&self, serial: &str, args: &[&str]) -> Result<String> {
        self.text("adb", &[&["-s", serial][..], args].concat())
    }
    pub fn shell(&self, serial: &str, args: &[&str]) -> Result<String> {
        let parts = words(args);
        let mut command = vec!["shell"];
        command.extend(parts.iter().map(String::as_str));
        self.adb(serial, &command)
    }
    pub fn sim(&self, serial: &str, args: &[&str]) -> Result<String> {
        let (name, rest) = args.split_first().context("Missing simctl operation")?;
        self.text("xcrun", &[&["simctl", *name, serial][..], rest].concat())
    }
    fn ios(&self) -> Result<Vec<Value>> {
        let value: Value = serde_json::from_slice(&self.run(
            "xcrun",
            &["simctl", "list", "devices", "--json"],
            &[],
            35,
        )?)?;
        let devices = value["devices"]
            .as_object()
            .context("Invalid simulator list")?;
        let mut found = Vec::new();
        for (runtime, list) in devices {
            let Some((_, version)) = runtime.rsplit_once("iOS-") else {
                continue;
            };
            for device in list.as_array().into_iter().flatten().take(512) {
                if device["isAvailable"] == false || device["availabilityError"].is_string() {
                    continue;
                }
                let (key, name) = (required(device, "udid")?, required(device, "name")?);
                if !identifier(key) {
                    continue;
                }
                found.push(json!({"hostId":self.cfg["id"],"platform":"ios","id":key,"name":name,"version":version.replace('-',"."),
                    "booted":device["state"]=="Booted","physical":false}));
            }
        }
        Ok(found)
    }
    fn android(&self) -> Result<Vec<Value>> {
        let results = self.text("adb", &["devices", "-l"])?;
        let mut found = Vec::new();
        let mut running = HashSet::new();
        for line in results.lines().take(129) {
            let mut parts = line.split_whitespace();
            let Some(serial) = parts.next() else { continue };
            if parts.next() != Some("device") || !identifier(serial) {
                continue;
            }
            let metadata = parts
                .find_map(|part| part.strip_prefix("model:"))
                .map(|m| m.replace('_', " "));
            let props = self.shell(serial, &["getprop"]).unwrap_or_default();
            let values = props
                .lines()
                .filter_map(|line| {
                    line.trim()
                        .strip_prefix('[')?
                        .strip_suffix(']')?
                        .split_once("]: [")
                })
                .collect::<HashMap<_, _>>();
            let emulator = serial.starts_with("emulator-")
                || ["ro.kernel.qemu", "ro.boot.qemu"]
                    .iter()
                    .any(|key| values.get(key) == Some(&"1"));
            let avd = emulator
                .then(|| self.adb(serial, &["emu", "avd", "name"]).ok())
                .flatten()
                .and_then(|out| {
                    out.lines()
                        .find(|v| !v.is_empty() && *v != "OK" && v.len() <= 240)
                        .map(str::to_owned)
                });
            if let Some(name) = avd.as_ref() {
                running.insert(name.clone());
            }
            let name = avd
                .as_deref()
                .or(values.get("ro.product.model").copied())
                .or(metadata.as_deref())
                .unwrap_or(serial);
            let version = values
                .get("ro.build.version.release")
                .copied()
                .unwrap_or_default();
            found.push(json!({"hostId":self.cfg["id"],"platform":"android","id":serial,"name":name,"version":version,"booted":true,"physical":!emulator}));
        }
        if let Ok(list) = self.text("emulator", &["-list-avds"]) {
            for name in list
                .lines()
                .map(str::trim)
                .filter(|v| identifier(v) && !running.contains(*v))
                .take(256)
            {
                found.push(json!({"hostId":self.cfg["id"],"id":name,"platform":"android","name":name,"version":"","booted":false,"physical":false}));
            }
        }
        Ok(found)
    }
    pub fn scan(&self, inspect: bool) -> Result<Scan> {
        if self.remote() {
            self.text("true", &[]).context("SSH host unavailable")?;
        }
        let (ios, android) = if inspect {
            (
                self.text("xcrun", &["--find", "simctl"])
                    .map(|_| Vec::new()),
                self.text("adb", &["version"]).map(|_| Vec::new()),
            )
        } else {
            std::thread::scope(|scope| {
                let ios = scope.spawn(|| self.ios());
                let android = self.android();
                (
                    ios.join()
                        .unwrap_or_else(|_| Err(anyhow!("Simulator discovery stopped"))),
                    android,
                )
            })
        };
        let mut summary = summary(&self.cfg, ios.is_ok(), android.is_ok());
        tools::inspect(self, &mut summary);
        let status = if ios.is_err() && android.is_err() {
            json!({"status":"failed","detail":"No usable Xcode simulator or Android SDK found"})
        } else {
            json!({"status":"ready"})
        };
        let mut devices = ios.unwrap_or_default();
        devices.extend(android.unwrap_or_default());
        Ok(Scan {
            summary,
            devices,
            status,
        })
    }
    pub fn boot(&self, mut device: Value) -> Result<Value> {
        let serial = required(&device, "id")?;
        if device["platform"] == "ios" {
            self.sim(serial, &["boot"])?;
            self.run("xcrun", &["simctl", "bootstatus", serial, "-b"], &[], 150)?;
            device["booted"] = json!(true);
            return Ok(device);
        }
        let name = required(&device, "name")?;
        ensure!(identifier(name), "Invalid emulator name");
        if self.remote() {
            let mut cmd = ssh(&self.cfg)?;
            cmd.arg(format!(
                "nohup emulator -avd {} -no-snapshot-save </dev/null >/dev/null 2>&1 &",
                shell_word(name)
            ));
            process::output(&mut cmd, &[], &[0], 12, 4096, "emulator launch")?;
        } else {
            let mut cmd = self.command("emulator", &["-avd", name, "-no-snapshot-save"])?;
            process::isolate(&mut cmd);
            let mut child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(150) && !self.stop.is_cancelled() {
            if let Some(running) = self
                .android()?
                .into_iter()
                .find(|r| r["name"] == name && r["booted"] == true && r["physical"] == false)
                && self
                    .shell(s(&running, "id"), &["getprop", "sys.boot_completed"])
                    .is_ok_and(|v| v == "1")
            {
                return Ok(running);
            }
            std::thread::sleep(Duration::from_millis(800));
        }
        bail!("Emulator launch timed out")
    }
    pub fn shutdown(&self, device: &Value) -> Result<()> {
        let serial = required(device, "id")?;
        if device["platform"] == "ios" {
            self.sim(serial, &["shutdown"])?;
        } else {
            self.adb(serial, &["emu", "kill"])?;
        }
        Ok(())
    }
    pub fn screenshot(&self, device: &Value) -> Result<Vec<u8>> {
        let serial = required(device, "id")?;
        ensure!(flag(device, "booted"), "Device is not running");
        if device["platform"] == "android" {
            return self.run(
                "adb",
                &["-s", serial, "exec-out", "screencap", "-p"],
                &[],
                14,
            );
        }
        if self.remote() {
            let output=self.run("sh",&["-c",r#"f=$(mktemp -t t3shot) || exit 1; trap 'rm -f "$f"' EXIT; xcrun simctl io "$1" screenshot --type=png "$f" >/dev/null && cat "$f""#,"t3shot",serial],&[],20)?;
            return Ok(output);
        }
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("capture.png");
        self.sim(
            serial,
            &[
                "io",
                "screenshot",
                "--type=png",
                file.to_str().context("Invalid capture path")?,
            ],
        )?;
        ensure!(
            file.metadata()?.len() < 24 * 1024 * 1024,
            "Screenshot too large"
        );
        Ok(std::fs::read(file)?)
    }
}
pub(super) fn identifier(id: &str) -> bool {
    (1..=256).contains(&id.len()) && !id.starts_with('-') && !id.chars().any(char::is_control)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_are_escaped_at_both_shell_boundaries() {
        assert_eq!(shell_word("hello"), "hello");
        assert_eq!(shell_word("a '& b"), "'a '\\''& b'");
        assert!(!identifier("-s"));
        assert!(!identifier("a\nb"));
        assert!(ssh(&json!({"target":"-oProxyCommand=anything"})).is_err());
        assert!(ssh(&json!({"target":"login@host;id"})).is_err());
    }
}
