//! Inspect administration policy without opening the user database or starting a host.
use super::{Client, Result, Subcommand, Value, json, s};
use std::{path::PathBuf, time::Duration};
use t3_server::policy::{inspect, manageable_settings, templates};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Show the installed policy and whether this profile's host loaded it.
    #[command(alias = "inspect")]
    Show,
    /// Validate a draft policy before deployment.
    Check { file: PathBuf },
    /// List manageable settings with their defaults.
    Settings,
    /// Export Windows Group Policy templates and a macOS configuration profile.
    Templates {
        directory: PathBuf,
        /// Policy to include in the macOS profile; otherwise use a sample.
        #[arg(long)]
        policy: Option<PathBuf>,
    },
}

fn describe(report: &Value) -> String {
    let info = &report["managedPolicy"];
    if info.is_null() {
        return "No managed policy on this machine. Every setting belongs to the user.".into();
    }
    let mut lines = vec![format!(
        "Managed by {} ({}, fingerprint {}).",
        s(info, "organization"),
        s(info, "source"),
        s(info, "fingerprint")
    )];
    if let Some(link) = report["summary"]["supportUrl"].as_str() {
        lines.push(format!("Support: {link}"));
    }
    lines.push(String::new());
    if let Some(settings) = report["settings"].as_object().filter(|v| !v.is_empty()) {
        lines.push("Settings:".into());
        for (name, rule) in settings {
            let kind = if rule["locked"] == true {
                "locked"
            } else {
                "default"
            };
            lines.push(format!("  {name} = {} ({kind})", rule["value"]));
        }
    } else {
        lines.push("No managed settings.".into());
    }
    if let Some(limits) = report["summary"].get("limits") {
        lines.push(format!("\nLimits:\n{limits:#}"));
    }
    lines.join("\n")
}

// Only use the private control channel. Older hosts may not report a
// fingerprint; a failed query is not evidence that a restart is unnecessary.
fn running(status: &Value, installed: &Value) -> String {
    let server = format!(
        "The running server (pid {}, started {})",
        status["pid"],
        status["startedAt"].as_str().unwrap_or("unknown")
    );
    let Some(loaded) = status.get("managedPolicy") else {
        return format!(
            "{server} does not report which policy it loaded. Restart it to apply the installed policy."
        );
    };
    if loaded["fingerprint"] == installed["fingerprint"] {
        return if loaded.is_null() {
            format!("{server} runs without a policy, as installed.")
        } else {
            format!("{server} loaded this policy.")
        };
    }
    let what = if loaded.is_null() {
        "no policy".into()
    } else {
        format!(
            "{}'s policy from {} (fingerprint {})",
            s(loaded, "organization"),
            s(loaded, "source"),
            s(loaded, "fingerprint")
        )
    };
    format!("{server} loaded {what}. Restart T3 Code to apply the installed policy.")
}

impl Client {
    pub(super) async fn policy(&self, action: Action) -> Result<()> {
        match action {
            Action::Check { file } => {
                let report = inspect(Some(&file))?;
                self.print(&report, || describe(&report));
            }
            Action::Show => {
                let mut report = inspect(None)?;
                let message = match tokio::time::timeout(
                    Duration::from_secs(3),
                    self.call("host.status", json!({})),
                )
                .await
                {
                    Ok(Ok(status)) => {
                        let message = running(&status, &report["managedPolicy"]);
                        let same = status
                            .get("managedPolicy")
                            .map(|v| v["fingerprint"] == report["managedPolicy"]["fingerprint"]);
                        report["runningServer"] = json!({"pid":status["pid"],"startedAt":status["startedAt"],"loaded":status["managedPolicy"],"matches":same});
                        message
                    }
                    _ if matches!(
                        self.profile.join("local-control.json").try_exists(),
                        Ok(false)
                    ) =>
                    {
                        report["runningServer"] = Value::Null;
                        "No T3 Code server is running from this T3 home. The installed policy applies when one starts.".into()
                    }
                    _ => {
                        report["runningServer"] = json!({"matches": null,"unavailable":true});
                        "Cannot verify the running server. Restart T3 Code to apply the installed policy.".into()
                    }
                };
                self.print(&report, || format!("{}\n\n{message}", describe(&report)));
            }
            Action::Settings => {
                let settings = manageable_settings();
                self.print(&settings, || {
                    settings
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(key, value)| {
                            if value == "(no default)" {
                                format!("{key} = (no default)")
                            } else {
                                format!("{key} = {value}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                });
            }
            Action::Templates { directory, policy } => {
                let files = templates(&directory, policy.as_deref())?;
                let paths: Vec<_> = files.iter().map(|path| path.to_string_lossy()).collect();
                self.print(&json!({"files":paths}), || paths.join("\n"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_legacy_unmanaged_matching_and_stale_hosts() {
        let policy = json!({"organization":"Lab","fingerprint":"1234","source":"file"});
        let status = json!({"pid":1, "managedPolicy":policy});
        let none = json!({"pid":1, "managedPolicy":null});
        assert!(running(&json!({"pid":1}), &policy).contains("does not report"));
        assert!(running(&status, &policy).contains("loaded this policy"));
        assert!(running(&none, &Value::Null).contains("without a policy"));
        assert!(running(&none, &policy).contains("loaded no policy. Restart"));
        assert!(running(&status, &Value::Null).contains("Lab's policy from file"));
        assert!(running(&status, &json!({"fingerprint":"5678"})).contains("Restart"));
    }
}
