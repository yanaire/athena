//! Keep user-defined entries in service.env, including comments and quoted
//! multiline values. Only rewrite the keys that the owner requested.
use super::*;
use std::collections::BTreeMap;

pub(super) struct Settings {
    pub original: Option<String>,
    pub path: PathBuf,
    pub data: String,
    pub entries: BTreeMap<String, String>,
}

fn read(text: &str) -> Result<BTreeMap<String, String>> {
    dotenvy::from_read_iter(text.as_bytes())
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| anyhow::anyhow!("Invalid service.env. Check names and quoting."))
}
fn start(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let line = line
        .strip_prefix("export")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .unwrap_or(line);
    let (key, rest) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    Some((key, rest.trim_start()))
}
fn quoted(rest: &str) -> Option<char> {
    rest.chars()
        .next()
        .filter(|ch| matches!(ch, '\'' | '"' | '\x60'))
}
fn closes(rest: &str, q: char) -> bool {
    let mut escaped = false;
    for c in rest.chars() {
        if !escaped && c == q {
            return true;
        }
        escaped = !escaped && c == '\\';
    }
    false
}
fn update(text: &str, key: &str, value: Option<&str>) -> String {
    let mut result = String::new();
    let mut pending = value;
    let mut lines = text.split_inclusive('\n');
    while let Some(line) = lines.next() {
        let mut full = line.to_owned();
        let Some((name, rest)) = start(line) else {
            result.push_str(line);
            continue;
        };
        if let Some(q) = quoted(rest)
            && !closes(&rest[1..], q)
        {
            for part in lines.by_ref() {
                full.push_str(part);
                if closes(part, q) {
                    break;
                }
            }
        }
        if name == key {
            if let Some(v) = pending.take() {
                result.push_str(&format!("{key}={v}\n"));
            }
        } else {
            result.push_str(&full);
        }
    }
    if let Some(v) = pending {
        if !result.is_empty() && !result.ends_with('\n') {
            result.push('\n');
        }
        result.push_str(&format!("{key}={v}\n"));
    }
    result
}
fn quote(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        "Invalid service setting"
    );
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$");
    Ok(format!("\"{escaped}\""))
}

impl Settings {
    pub fn open(profile: &Path) -> Result<Self> {
        let path = profile.join("service.env");
        let original = read_small(&path)?;
        let data = original.clone().unwrap_or_default();
        Ok(Self {
            entries: read(&data)?,
            data,
            path,
            original,
        })
    }
    pub fn change(&mut self, input: &Value) -> Result<()> {
        let mut next = self.data.clone();
        if let Some(lan) = input["lan"].as_bool() {
            next = update(&next, "T3CODE_HOST", None);
            next = update(
                &next,
                "T3CODE_LAN",
                Some(if lan { "true" } else { "false" }),
            );
        } else if !self.entries.contains_key("T3CODE_HOST")
            && !self.entries.contains_key("T3CODE_LAN")
        {
            next = update(&next, "T3CODE_LAN", Some("false"));
        }
        if let Some(host) = input["host"].as_str() {
            next = update(&next, "T3CODE_LAN", None);
            next = update(&next, "T3CODE_HOST", Some(&quote(host)?));
        }
        if let Some(port) = input["port"].as_u64() {
            ensure!(port <= 65535, "Invalid service port");
            next = update(&next, "T3CODE_PORT", Some(&port.to_string()));
        }
        if let Some(project) = input["project"].as_str() {
            let folder = Path::new(project)
                .canonicalize()
                .context("Selected project missing")?;
            ensure!(folder.is_dir(), "Expected a project folder");
            next = update(
                &next,
                "T3CODE_SERVICE_PROJECT",
                Some(&quote(path_str(&folder)?)?),
            );
        }
        // Public metadata is needed on startup for the same OAuth issuer.
        // Never copy shell credentials or login tokens into the unit.
        if input["connect"] == true {
            for key in [
                "T3CODE_RELAY_URL",
                "T3CODE_HOSTED_APP_URL",
                "T3CODE_CLERK_CLI_OAUTH_CLIENT_ID",
                "T3CODE_CLERK_PUBLISHABLE_KEY",
            ] {
                if let Ok(value) = env::var(key)
                    && !value.is_empty()
                {
                    next = update(&next, key, Some(&quote(&value)?));
                }
            }
        }
        self.entries = read(&next)?;
        self.data = next;
        self.lan()?;
        self.port()?;
        Ok(())
    }
    pub fn port(&self) -> Result<u16> {
        self.entries.get("T3CODE_PORT").map_or(Ok(0), |text| {
            text.parse().context("Invalid T3CODE_PORT in service.env")
        })
    }
    pub fn lan(&self) -> Result<Option<std::net::Ipv4Addr>> {
        use std::net::Ipv4Addr;
        if let Some(host) = self.entries.get("T3CODE_HOST") {
            if host == "localhost" {
                return Ok(None);
            }
            let address: Ipv4Addr = host
                .parse()
                .context("T3CODE_HOST must be localhost or an IPv4 address")?;
            if address == Ipv4Addr::LOCALHOST {
                return Ok(None);
            }
            ensure!(
                address.is_private() || address.is_unspecified(),
                "Choose a private IPv4 address"
            );
            return Ok(Some(address));
        }
        match self.entries.get("T3CODE_LAN").map(String::as_str) {
            None | Some("false" | "0" | "no") => Ok(None),
            Some("true" | "1" | "yes") => Ok(Some(Ipv4Addr::UNSPECIFIED)),
            _ => bail!("Set T3CODE_LAN to true or false in service.env"),
        }
    }
    pub fn changed(&self) -> bool {
        self.original.as_ref() != Some(&self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_multiline_values_and_discards_duplicate_managed_flags() {
        let text = "# header\nOTHER=\"first\nT3CODE_LAN=do-not-touch\nlast\"\nexport T3CODE_LAN = true\nT3CODE_LAN=false\nP=4";
        let next = update(text, "T3CODE_LAN", Some("false"));
        assert_eq!(
            next,
            "# header\nOTHER=\"first\nT3CODE_LAN=do-not-touch\nlast\"\nT3CODE_LAN=false\nP=4"
        );
        let map = read(&next).unwrap();
        assert_eq!(map["OTHER"], "first\nT3CODE_LAN=do-not-touch\nlast");
        assert_eq!(map["T3CODE_LAN"], "false");
    }
    #[test]
    fn quotes_project_paths_without_expansion() {
        for path in [
            r#"C:\Code With Spaces\dev"#,
            r#"/var/tmp/a 'b' \"\p"#,
            "/tmp/$HOME # & (a)",
        ] {
            let text = update("", "T3CODE_SERVICE_PROJECT", Some(&quote(path).unwrap()));
            assert_eq!(read(&text).unwrap()["T3CODE_SERVICE_PROJECT"], path);
        }
    }
}
