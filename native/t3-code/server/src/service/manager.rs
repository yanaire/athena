use super::unit::{LAUNCH_ID, Platform::*, SYSTEMD_ID, TASK};
use super::*;
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

pub(super) fn uid() -> Result<u32> {
    #[cfg(unix)]
    {
        Ok(nix::unistd::Uid::effective().as_raw())
    }
    #[cfg(not(unix))]
    {
        bail!("Expected a Unix user account")
    }
}

fn run(executable: &str, args: &[&str]) -> Result<bool> {
    let program = if let Some(dir) = mock("BIN") {
        PathBuf::from(dir).join(executable)
    } else {
        PathBuf::from(executable)
    };
    let mut child = Command::new(&program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| {
            format!("Cannot run {executable}. Check that the service manager is installed.")
        })?;
    if let Some(status) = child.wait_timeout(Duration::from_secs(35))? {
        return Ok(status.success());
    }
    let _ = child.kill();
    let _ = child.wait();
    bail!("{executable} did not finish within 35 seconds")
}
fn require(executable: &str, args: &[&str]) -> Result<()> {
    ensure!(
        run(executable, args)?,
        "Failed to run {executable} {}. Check that you are logged in and this user has service access.",
        args.join(" ")
    );
    Ok(())
}
fn domain() -> Result<String> {
    Ok(format!("gui/{}", uid()?))
}
fn target() -> Result<String> {
    Ok(format!("{}/{LAUNCH_ID}", domain()?))
}
pub(super) fn present(platform: Platform) -> Result<bool> {
    match platform {
        Darwin => run("launchctl", &["print", &target()?]),
        Linux => run("systemctl", &["--user", "is-active", "--quiet", SYSTEMD_ID]),
        Windows => run("schtasks.exe", &["/Query", "/TN", TASK]),
    }
}
fn reload() -> Result<()> {
    require("systemctl", &["--user", "daemon-reload"])
}
pub(super) fn install(plan: &Plan, was_live: bool) -> Result<()> {
    let path = plan.unit();
    let path = path_str(&path)?;
    match plan.platform {
        Darwin => {
            if was_live {
                require("launchctl", &["bootout", &target()?])?;
            }
            require("launchctl", &["enable", &target()?])?;
            require("launchctl", &["bootstrap", &domain()?, path])
        }
        Linux => {
            reload()?;
            require("systemctl", &["--user", "enable", SYSTEMD_ID])?;
            require("systemctl", &["--user", "restart", SYSTEMD_ID])
        }
        Windows => {
            if was_live {
                let _ = run("schtasks.exe", &["/End", "/TN", TASK]);
            }
            require(
                "schtasks.exe",
                &["/Create", "/TN", TASK, "/XML", path, "/F"],
            )?;
            require("schtasks.exe", &["/Run", "/TN", TASK])
        }
    }
}

pub(super) fn start(plan: &Plan, restart: bool, live: bool) -> Result<()> {
    match plan.platform {
        Darwin if live && !restart => Ok(()),
        Darwin => install(plan, live),
        Linux => {
            require("systemctl", &["--user", "enable", SYSTEMD_ID])?;
            require(
                "systemctl",
                &[
                    "--user",
                    if restart { "restart" } else { "start" },
                    SYSTEMD_ID,
                ],
            )
        }
        Windows => {
            if restart {
                let _ = run("schtasks.exe", &["/End", "/TN", TASK]);
            }
            require("schtasks.exe", &["/Change", "/TN", TASK, "/ENABLE"])?;
            require("schtasks.exe", &["/Run", "/TN", TASK])
        }
    }
}
pub(super) fn stop(plan: &Plan, uninstall: bool, live: bool) -> Result<()> {
    match plan.platform {
        Darwin => {
            if live {
                require("launchctl", &["bootout", &target()?])?;
            }
            if !uninstall {
                require("launchctl", &["disable", &target()?])?;
            }
            Ok(())
        }
        Linux => require("systemctl", &["--user", "disable", "--now", SYSTEMD_ID]),
        Windows => {
            if live {
                require("schtasks.exe", &["/Change", "/TN", TASK, "/DISABLE"])?;
                let _ = run("schtasks.exe", &["/End", "/TN", TASK]);
                if uninstall {
                    require("schtasks.exe", &["/Delete", "/TN", TASK, "/F"])?;
                }
            }
            Ok(())
        }
    }
}
pub(super) fn removed(plan: &Plan) -> Result<()> {
    if plan.platform == Linux {
        reload()?;
    }
    Ok(())
}
