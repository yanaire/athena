//! A host that stops accepting remote clients must not accidentally reuse
//! another application's Tailscale Serve forward. Inspect the reserved port
//! before listen; never rewrite shared or ambiguous forwarding rules.
use super::*;
use std::io::ErrorKind;

const INVALID: &str = "Unexpected Tailscale Serve configuration";

// Never include the local daemon's raw diagnostics in a user-facing error.
// Missing permissions and unknown failures do not mean forwarding is off.
pub(super) fn offline(stderr: &[u8]) -> bool {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let has = |values: &[&str]| values.iter().any(|value| message.contains(value));
    !has(&[
        "access denied",
        "permission denied",
        "operation not permitted",
        "must be root",
    ]) && (has(&[
        "not logged in",
        "logged out",
        "need login",
        "needs login",
        "doesn't appear to be running",
        "tailscaled.service not running",
        "tailscale is stopped",
        "tailscaled: the system cannot find the file specified",
    ]) || message.contains("failed to connect to local tailscale")
        && has(&[
            "connection refused",
            "no such file or directory",
            "cannot find the file",
        ]))
}

fn reaches(target: &str, port: u16) -> Result<bool> {
    if target.starts_with("unix:") {
        return Ok(false);
    }
    if let Ok(number) = target.parse::<u16>() {
        return Ok(number == port);
    }
    let (scheme, address) = target.split_once("://").unwrap_or(("http", target));
    let authority = address.split(['/', '?', '#']).next().context(INVALID)?;
    let authority = authority.rsplit('@').next().context(INVALID)?;
    let default = if scheme.starts_with("https") { 443 } else { 80 };
    let (name, number) = match authority.rsplit_once(':') {
        Some((name, suffix)) if !suffix.contains(']') => (
            name,
            if suffix.is_empty() {
                default
            } else {
                suffix.parse::<u16>().context(INVALID)?
            },
        ),
        _ => (authority, default),
    };
    if number != port {
        return Ok(false);
    }
    // A name could resolve to the loopback address. Don't resolve it or
    // change a shared route on the assumption that it belongs to this app.
    Ok(match name.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(address) => {
            address.is_unspecified()
                || address.to_canonical() == IpAddr::V4(Ipv4Addr::LOCALHOST)
                || address.to_canonical().is_unspecified()
        }
        Err(_) => true,
    })
}

fn section<'a>(node: &'a Value, key: &str) -> Result<impl Iterator<Item = &'a Value>> {
    ensure!(node.is_object(), INVALID);
    let entries = node
        .get(key)
        .map(|v| v.as_object().context(INVALID))
        .transpose()?;
    Ok(entries.into_iter().flat_map(|m| m.values()))
}

fn forwarded(status: &Value, port: u16) -> Result<bool> {
    if status.is_null() {
        return Ok(false);
    }
    for config in std::iter::once(status)
        .chain(section(status, "Services")?)
        .chain(section(status, "Foreground")?)
    {
        for handler in section(config, "TCP")? {
            ensure!(handler.is_object(), INVALID);
            if let Some(target) = handler.get("TCPForward")
                && reaches(target.as_str().context(INVALID)?, port)?
            {
                return Ok(true);
            }
        }
        for site in section(config, "Web")? {
            for handler in section(site, "Handlers")? {
                ensure!(handler.is_object(), INVALID);
                if let Some(target) = handler.get("Proxy")
                    && reaches(target.as_str().context(INVALID)?, port)?
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

pub(super) async fn check_serve(port: u16) -> Result<()> {
    let policy = crate::policy::current()?;
    let blocked = policy.denied("remote clients");
    let state = match status().await {
        Ok(value) => value,
        Err(e)
            if e.downcast_ref::<std::io::Error>().is_some_and(|err| {
                matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
            }) =>
        {
            return Ok(());
        }
        Err(_) => bail!("{blocked} Check Tailscale Serve before starting this listener."),
    };
    ensure!(
        !forwarded(&state, port).context(blocked.clone())?,
        "{blocked} Remove the Tailscale Serve route to port {port} or choose another local port."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_private_port_forwards_without_affecting_unrelated_routes() {
        let config = |to: &str| json!({"Web":{"box:443":{"Handlers":{"/app":{"Proxy":to}}}}});
        for to in [
            "3773",
            "http://127.0.0.1:3773",
            "localhost:3773",
            "[::ffff:7f00:1]:3773",
            "https+insecure://other.local:03773/path",
            "0.0.0.0:3773",
            "[::]:3773",
        ] {
            assert!(forwarded(&config(to), 3773).unwrap());
            assert!(forwarded(&json!({"Services":{"s":config(to)}}), 3773).unwrap());
        }
        let tcp = json!({"Foreground":{"a":{"TCP":{"9000":{"TCPForward":"localhost:3773"}}}}});
        assert!(forwarded(&tcp, 3773).unwrap());
        assert!(!forwarded(&tcp, 3774).unwrap());
        for to in ["8080", "127.0.0.2:3773", "unix:/run/app.sock", "[::1]:3773"] {
            assert!(!forwarded(&config(to), 3773).unwrap());
        }
        assert!(!forwarded(&Value::Null, 3773).unwrap());
        assert!(forwarded(&json!({"Web":[true]}), 3773).is_err());
        assert!(forwarded(&json!({"TCP":{"80":{"TCPForward":42}}}), 3773).is_err());
    }
}
