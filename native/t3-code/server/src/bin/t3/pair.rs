use super::*;
use qrcode::{QrCode, render::unicode::Dense1x2};

#[derive(clap::Args)]
pub(super) struct Args {
    /// Lifetime of this single-use link (for example 5m, 1h or "15 minutes").
    #[arg(long,default_value="5m",value_parser=duration)]
    ttl: u64,
    #[arg(long, default_value = "t3 pair")]
    label: String,
    /// Grant only the selected permissions. Repeat for multiple scopes.
    #[arg(long)]
    scope: Vec<String>,
    /// Enable a persistent private Tailscale Serve mapping for the host.
    #[arg(long)]
    tailscale: bool,
    #[arg(long,requires="tailscale",value_parser=clap::value_parser!(u16).range(1..))]
    tailscale_serve_port: Option<u16>,
    /// Print the loopback URL even when the host is listening on the LAN.
    #[arg(long, conflicts_with = "tailscale")]
    local: bool,
}
fn duration(input: &str) -> Result<u64, String> {
    let err = "Use a positive duration such as 5m, 1h or 15 minutes";
    let raw = input.trim();
    let split = raw
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .ok_or(err)?;
    let amount = raw[..split].parse::<f64>().map_err(|_| err)?;
    let factor = match raw[split..].trim().to_ascii_lowercase().as_str() {
        "ms" | "millisecond" | "milliseconds" => 1,
        "s" | "sec" | "second" | "seconds" => 1000,
        "m" | "min" | "minute" | "minutes" => 60_000,
        "h" | "hr" | "hour" | "hours" => 3_600_000,
        "d" | "day" | "days" => 86_400_000,
        "w" | "week" | "weeks" => 604_800_000,
        _ => return Err(err.into()),
    };
    let ms = (amount * f64::from(factor)).round();
    if !ms.is_finite() || ms < 1.0 || ms >= i64::MAX as f64 {
        return Err(err.into());
    }
    Ok(ms as u64)
}
impl Client {
    pub(super) async fn pair(&self, input: Args) -> Result<()> {
        // Check before asking a running owner to create a persistent route.
        t3_server::policy::check_client("remote")?;
        let mut args = json!({"ttlMs":input.ttl,"label":input.label,"local":input.local});
        let mut scopes = Vec::new();
        for scope in input.scope {
            if !scopes.contains(&scope) {
                scopes.push(scope);
            }
        }
        if !scopes.is_empty() {
            args["scopes"] = json!(scopes);
        }
        if input.tailscale {
            args["tailscalePort"] = json!(input.tailscale_serve_port.unwrap_or(443));
        }
        let response = self.call("host.pair", args).await?;
        let url = response["pairingUrl"]
            .as_str()
            .context("Missing pairing URL")?;
        if self.json {
            println!("{response}");
            return Ok(());
        }
        let qr = QrCode::new(url.as_bytes())?
            .render::<Dense1x2>()
            .light_color(Dense1x2::Dark)
            .dark_color(Dense1x2::Light)
            .build();
        println!(
            "{}\n{qr}\n{url}\nToken: {}\nExpires: {}",
            s(&response, "label"),
            s(&response, "credential"),
            s(&response, "expiresAt")
        );
        match s(&response, "network") {
            "local" => eprintln!(
                "This URL works on this machine only. Use a LAN host or --tailscale for other devices."
            ),
            "lan" => eprintln!("Use only on a trusted network. The local connection uses HTTP."),
            "tailscale" => eprintln!(
                "Tailscale Serve stays enabled. Remove this path with tailscale serve --https={} --set-path=/ off",
                input.tailscale_serve_port.unwrap_or(443)
            ),
            _ => {}
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_cli_duration_units() {
        for (value, ms) in [
            ("1h", 3600000),
            ("0.5 minutes", 30000),
            ("15 minutes", 900000),
            ("1ms", 1),
            ("2 days", 172800000),
        ] {
            assert_eq!(duration(value).unwrap(), ms);
        }
        for bad in [
            "",
            "1",
            "0m",
            "1.1.2h",
            "-1h",
            "Infinity minutes",
            "1hour 20s",
            "0.02ms",
        ] {
            assert!(duration(bad).is_err());
        }
    }
}
