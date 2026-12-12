use super::*;
use std::{io::IsTerminal, time::Duration};
use t3_server::ConnectControl;
#[derive(Subcommand)]
pub(super) enum Connect {
    /// Authorize this profile without starting a remote tunnel.
    Login {
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        no_open: bool,
        #[arg(long)]
        replace: bool,
    },
    /// Link this host. Publish-only mode has no managed tunnel.
    Link {
        #[arg(long)]
        publish_only: bool,
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        no_open: bool,
        /// Install the pinned relay client if needed for a managed tunnel.
        #[arg(long)]
        install: bool,
    },
    /// Enable or disable activity cards on linked mobile clients.
    Publish {
        #[arg(long)]
        disable: bool,
    },
    Status,
    Install,
    Poll,
    Cancel,
    Unlink,
    Logout,
    Check,
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(windows)]
    let mut command = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    use std::process::Stdio;
    let _ = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut child| {
            std::thread::spawn(move || {
                let _ = child.wait();
            })
        });
}
pub(super) async fn login(
    api: &ConnectControl,
    headless: bool,
    no_open: bool,
    replace: bool,
) -> Result<Value> {
    let headless = headless
        || !no_open && (!std::io::stdin().is_terminal() || env::var_os("SSH_CONNECTION").is_some());
    let prompt = api
        .call(
            "desktop.connect.login-start",
            json!({"headless":headless,"replace":replace}),
        )
        .await?;
    if prompt["status"] == "authorized" {
        return Ok(prompt);
    }
    let input = json!({"id":prompt["id"]});
    if let Some(code) = prompt["userCode"].as_str() {
        eprintln!(
            "Authorize T3 Connect at {} using code {code}",
            s(&prompt, "verificationUri")
        );
    } else {
        let url = s(&prompt, "url");
        eprintln!("Open this URL to authorize T3 Connect\n{url}");
        if !no_open {
            open_browser(url);
        }
    }
    let mut info = prompt;
    loop {
        let delay = info["retryAfterMs"]
            .as_u64()
            .unwrap_or(1000)
            .clamp(50, 300_000);
        tokio::select! {
            _=tokio::signal::ctrl_c()=>{
                let _=api.call("desktop.connect.login-abort",input).await;
                anyhow::bail!("Sign-in cancelled");
            }
            _=tokio::time::sleep(Duration::from_millis(delay))=>{}
        }
        info = api
            .call("desktop.connect.login-check", input.clone())
            .await?;
        if info["status"] != "pending" {
            return Ok(info);
        }
    }
}
pub(super) async fn installer(api: &ConnectControl, acquire: bool) -> Result<()> {
    if api.call("cloud.getRelayClientStatus", json!({})).await?["status"] != "available" {
        ensure!(
            acquire,
            "Install the relay client with t3 connect install or use --install"
        );
        api.call("cloud.installRelayClient", json!({})).await?;
    }
    Ok(())
}
impl Client {
    pub(super) async fn connect(
        &self,
        address: Option<String>,
        relay_url: Option<String>,
        action: Option<Connect>,
    ) -> Result<()> {
        // Reject before opening a profile, looking for the relay installer
        // or prompting for sign-in. Status and leaving Connect stay usable.
        if address.is_some()
            || !matches!(
                &action,
                None | Some(Connect::Status | Connect::Unlink | Connect::Logout)
            )
        {
            t3_server::policy::check_connect()?;
        }
        let api = ConnectControl::open(&self.profile).await?;
        let output = if let Some(email) = address {
            let email = read_text(&email)?;
            installer(&api, true).await?;
            api.call(
                "desktop.connect.enroll",
                json!({"address":email.trim(),"relayUrl":relay_url}),
            )
            .await?
        } else {
            match action.unwrap_or(Connect::Status) {
                Connect::Login {
                    headless,
                    no_open,
                    replace,
                } => login(&api, headless, no_open, replace).await?,
                Connect::Link {
                    publish_only,
                    headless,
                    no_open,
                    install,
                } => {
                    if !publish_only {
                        installer(&api, install).await?;
                    }
                    login(&api, headless, no_open, false).await?;
                    api.call("desktop.connect.link", json!({"publishOnly":publish_only}))
                        .await?
                }
                Connect::Publish { disable } => {
                    api.call("desktop.connect.publish", json!({"disable":disable}))
                        .await?
                }
                other => {
                    let method = match other {
                        Connect::Status => "desktop.connect.overview",
                        Connect::Install => "cloud.installRelayClient",
                        Connect::Check => "desktop.connect.reachability",
                        Connect::Unlink => "desktop.connect.disconnect",
                        Connect::Logout => "desktop.connect.logout",
                        Connect::Poll => "desktop.connect.poll",
                        Connect::Cancel => "desktop.connect.cancel",
                        _ => unreachable!(),
                    };
                    api.call(method, json!({})).await?
                }
            }
        };
        if !self.json {
            if output["relay"] == "check-account" {
                eprintln!(
                    "Local link removed. Check that the environment has also been removed in your Connect account."
                );
            }
            if output["desiredLinkMode"].is_string() {
                eprintln!("Run t3 serve with this profile to complete the link.");
            }
            if output["publishAgentActivity"] == true
                && output["linked"] == false
                && output["authorized"] == false
            {
                eprintln!(
                    "Run t3 connect login and t3 connect link --publish-only to authorize publishing."
                );
            }
        }
        self.data(&output);
        Ok(())
    }
}
