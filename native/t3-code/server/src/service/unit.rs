use super::*;
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD as B64};
use serde::{Deserialize, Serialize};

pub(super) const LAUNCH_ID: &str = "com.t3tools.t3code.rust.service";
pub(super) const SYSTEMD_ID: &str = "t3-code-rust.service";
pub(super) const TASK: &str = "T3 Code Rust Host";
const TAG: &str = "T3_CODE_RUST_V1 ";
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Platform {
    Darwin,
    Linux,
    Windows,
}
impl Platform {
    pub fn current() -> Result<Self> {
        let mut os = env::consts::OS.to_string();
        if let Some(platform) = mock("OS") {
            os = platform;
        }
        match os.as_str() {
            "macos" => Ok(Self::Darwin),
            "linux" => Ok(Self::Linux),
            "windows" => Ok(Self::Windows),
            _ => bail!("No service manager is available on this platform"),
        }
    }
    pub fn path(self, home: &Path) -> PathBuf {
        match self {
            Self::Darwin => home
                .join("Library/LaunchAgents")
                .join(format!("{LAUNCH_ID}.plist")),
            Self::Linux => env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join("systemd/user")
                .join(SYSTEMD_ID),
            Self::Windows => env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join("AppData/Local"))
                .join("T3 Code Rust/Host.xml"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Plan {
    pub platform: Platform,
    pub version: String,
    pub cli: PathBuf,
    pub profile: PathBuf,
    pub home: PathBuf,
}
fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn systemd(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    )
}
impl Plan {
    pub fn current(profile: &Path) -> Result<Self> {
        let platform = Platform::current()?;
        let home = env::home_dir()
            .context("Cannot locate home folder")?
            .canonicalize()?;
        let cli = env::current_exe()?.with_file_name(format!("t3{}", env::consts::EXE_SUFFIX));
        let profile = if profile.exists() {
            profile.canonicalize()?
        } else {
            std::path::absolute(profile)?
        };
        let plan = Self {
            platform,
            version: env!("CARGO_PKG_VERSION").into(),
            cli,
            profile,
            home,
        };
        for path in [
            &plan.profile,
            &plan.cli,
            &plan.home,
            &plan.unit(),
            &plan.log(),
        ] {
            ensure!(
                !path_str(path)?.chars().any(char::is_control),
                "Service paths must not contain line breaks or control characters"
            );
        }
        Ok(plan)
    }
    pub fn unit(&self) -> PathBuf {
        self.platform.path(&self.home)
    }
    pub fn log(&self) -> PathBuf {
        self.profile.join("logs/host-service.log")
    }
    pub fn server(&self) -> PathBuf {
        self.cli
            .with_file_name(format!("t3-server{}", env::consts::EXE_SUFFIX))
    }
    pub fn decode(data: &str) -> Result<Self> {
        let tag = data
            .lines()
            .find_map(|line| {
                line.strip_prefix("# ")
                    .or_else(|| line.strip_prefix("<!-- "))?
                    .strip_prefix(TAG)
            })
            .and_then(|text| text.split_ascii_whitespace().next())
            .context("There is already an unmanaged service file at this location")?;
        let plan: Self =
            serde_json::from_slice(&B64.decode(tag).context("Invalid service marker")?)
                .context("Invalid service marker")?;
        ensure!(
            data == plan.render()?,
            "The service definition was modified outside T3 Code. Preserve it and resolve the difference before reinstalling."
        );
        Ok(plan)
    }
    pub fn render(&self) -> Result<String> {
        let marker = format!("{TAG}{}", B64.encode(serde_json::to_vec(self)?));
        let cli = path_str(&self.cli)?;
        let base = path_str(&self.profile)?;
        let log = self.log();
        let log = path_str(&log)?;
        Ok(match self.platform {
            Platform::Darwin => format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- {marker} -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{LAUNCH_ID}</string>
  <key>ProgramArguments</key><array>
    <string>{cli}</string><string>--base-dir</string><string>{base}</string>
    <string>service</string><string>run</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Background</string>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>ExitTimeOut</key><integer>25</integer>
  <key>Umask</key><integer>63</integer>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict></plist>
"#,
                cli = xml(cli),
                base = xml(base),
                log = xml(log)
            ),
            Platform::Linux => format!(
                r#"# {marker}
[Unit]
Description=T3 Code Rust host
After=network.target

[Service]
Type=simple
ExecStart={cli} --base-dir {base} service run
Restart=always
RestartSec=5s
KillMode=mixed
TimeoutStopSec=25s
UMask=0077
StandardOutput=append:{log}
StandardError=inherit

[Install]
WantedBy=default.target
"#,
                cli = systemd(cli),
                base = systemd(base),
                log = log.replace('%', "%%").replace('\\', "\\\\")
            ),
            Platform::Windows => {
                ensure!(
                    !base.contains('"') && !cli.contains('"'),
                    "Invalid Windows path"
                );
                let quoted = if base.ends_with('\\') {
                    format!("{base}\\")
                } else {
                    base.to_string()
                };
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- {marker} -->
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
 <RegistrationInfo><Description>T3 Code Rust host</Description></RegistrationInfo>
 <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
 <Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
 <Settings>
  <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
  <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
  <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
  <StartWhenAvailable>true</StartWhenAvailable>
  <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  <RestartOnFailure><Interval>PT1M</Interval><Count>100</Count></RestartOnFailure>
 </Settings>
 <Actions Context="Author"><Exec><Command>{cli}</Command><Arguments>--base-dir &quot;{base}&quot; service run</Arguments></Exec></Actions>
</Task>
"#,
                    cli = xml(cli),
                    base = xml(&quoted)
                )
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn templates_keep_profile_paths_as_single_arguments_and_reject_edited_definitions() {
        for platform in [Platform::Darwin, Platform::Linux, Platform::Windows] {
            let plan = Plan {
                platform,
                cli: "/Apps/T3 & Code/t3".into(),
                profile: "/path/a&b 10%$var".into(),
                home: "/user".into(),
                version: "1.0.2".into(),
            };
            let data = plan.render().unwrap();
            assert_eq!(Plan::decode(&data).unwrap(), plan);
            assert!(Plan::decode(&(data.clone() + "modified")).is_err());
            if platform == Platform::Linux {
                assert!(data.contains("\"/path/a&b 10%%$$var\""));
            } else {
                assert!(data.contains("/path/a&amp;b 10%$var"));
            }
        }
    }
}
