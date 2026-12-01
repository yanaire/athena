//! Transport-independent policy for native HTTP clients.

use crate::EngineError;
use ipnet::IpNet;
use percent_encoding::percent_decode_str;
use std::{
    env,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File},
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
};
use url::Url;

const MAX_CA_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct NetworkPolicy {
    http_proxy: Option<ProxyConfig>,
    https_proxy: Option<ProxyConfig>,
    no_proxy: Vec<Bypass>,
    use_env_proxy: bool,
    extra_ca_cert_paths: Vec<PathBuf>,
}

#[derive(Clone)]
pub struct ProxyConfig {
    address: Url,
    basic_auth: Option<(String, String)>,
}

#[derive(Clone)]
enum Bypass {
    All,
    Address(IpAddr),
    Network(IpNet),
    Domain(String),
}

impl fmt::Debug for NetworkPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkPolicy")
            .field("http_proxy", &self.http_proxy)
            .field("https_proxy", &self.https_proxy)
            .field("no_proxy_count", &self.no_proxy.len())
            .field("use_env_proxy", &self.use_env_proxy)
            .field("extra_ca_cert_count", &self.extra_ca_cert_paths.len())
            .finish()
    }
}

impl fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("scheme", &self.address.scheme())
            .field("has_basic_auth", &self.basic_auth.is_some())
            .finish_non_exhaustive()
    }
}

pub fn proxy_auth_unsupported() -> EngineError {
    EngineError::new(
        "proxy_auth_unsupported",
        "Kerberos/SPNEGO and NTLM proxy authentication are unsupported in native Athena; use an explicit HTTP/HTTPS proxy with Basic auth or direct connectivity.",
    )
}

pub fn detect_unsupported_proxy_auth(
    status: u16,
    proxy_authenticate_headers: &[&str],
) -> Option<EngineError> {
    (status == 407
        && proxy_authenticate_headers
            .iter()
            .any(|value| unsupported_challenge(value.as_bytes())))
    .then(proxy_auth_unsupported)
}

fn unsupported_challenge(challenge: &[u8]) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    challenge
        .split(|&byte| {
            if escaped {
                escaped = false;
            } else if quoted && byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = !quoted;
            } else if byte == b',' && !quoted {
                return true;
            }
            false
        })
        .any(|part| {
            let part = part.trim_ascii_start();
            let end = part
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(part.len());
            [b"Negotiate".as_slice(), b"Kerberos", b"SPNEGO", b"NTLM"]
                .iter()
                .any(|scheme| part[..end].eq_ignore_ascii_case(scheme))
                && !part[end..].trim_ascii_start().starts_with(b"=")
        })
}

fn invalid_network() -> EngineError {
    EngineError::new(
        "invalid_network_config",
        "Use an HTTP or HTTPS proxy address with optional URL-encoded Basic credentials.",
    )
}

pub fn invalid_extra_ca() -> EngineError {
    EngineError::new(
        "invalid_extra_ca",
        "Each extra CA certificate path must identify a readable PEM or DER certificate file of at most 4 MiB.",
    )
}

impl ProxyConfig {
    fn parse(value: &str) -> Result<Self, EngineError> {
        let (scheme, authority) = value.split_once("://").ok_or_else(invalid_network)?;
        if scheme.split('+').any(|part| {
            ["negotiate", "kerberos", "spnego", "ntlm"]
                .iter()
                .any(|unsupported| part.eq_ignore_ascii_case(unsupported))
        }) {
            return Err(proxy_auth_unsupported());
        }
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        if value.len() > 4096
            || authority.is_empty()
            || authority.contains('/')
            || authority.matches('@').count() > 1
            || value
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return Err(invalid_network());
        }
        let mut address = Url::parse(value).map_err(|_| invalid_network())?;
        if !matches!(address.scheme(), "http" | "https")
            || address.host().is_none()
            || address.port() == Some(0)
            || address.path() != "/"
            || address.query().is_some()
            || address.fragment().is_some()
        {
            return Err(invalid_network());
        }
        // Check the input authority as well since URL parsing normalizes empty userinfo.
        let basic_auth = if authority.contains('@') {
            let username = decode_credential(address.username())?;
            let password = decode_credential(address.password().unwrap_or_default())?;
            if username.is_empty() || username.contains(':') {
                return Err(invalid_network());
            }
            address.set_password(None).map_err(|_| invalid_network())?;
            address.set_username("").map_err(|_| invalid_network())?;
            Some((username, password))
        } else {
            None
        };
        Ok(Self {
            address,
            basic_auth,
        })
    }

    pub fn address(&self) -> &Url {
        &self.address
    }

    pub fn basic_auth(&self) -> Option<(&str, &str)> {
        self.basic_auth
            .as_ref()
            .map(|(user, password)| (user.as_str(), password.as_str()))
    }
}

fn decode_credential(value: &str) -> Result<String, EngineError> {
    let bytes = value.as_bytes();
    if bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'%'
            && !bytes
                .get(index + 1..index + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
    }) {
        return Err(invalid_network());
    }
    let decoded = percent_decode_str(value)
        .decode_utf8()
        .map_err(|_| invalid_network())?;
    if decoded.chars().any(char::is_control) {
        return Err(invalid_network());
    }
    Ok(decoded.into_owned())
}

impl NetworkPolicy {
    pub fn new(
        http_proxy: Option<&str>,
        https_proxy: Option<&str>,
        no_proxy: Option<&str>,
        extra_ca_cert_paths: Vec<PathBuf>,
    ) -> Result<Self, EngineError> {
        let parse_proxy = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ProxyConfig::parse)
                .transpose()
        };
        let use_env_proxy = http_proxy.is_some() || https_proxy.is_some() || no_proxy.is_some();
        let http_proxy = parse_proxy(http_proxy)?;
        let https_proxy = parse_proxy(https_proxy)?;
        let no_proxy = no_proxy
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| {
                if value == "*" {
                    Bypass::All
                } else if let Ok(network) = value.parse() {
                    Bypass::Network(network)
                } else if let Some(address) = ip(value) {
                    Bypass::Address(address)
                } else {
                    Bypass::Domain(value.trim_matches('.').to_ascii_lowercase())
                }
            })
            .collect();
        let extra_ca_cert_paths = extra_ca_cert_paths
            .into_iter()
            .map(|path| {
                let path = fs::canonicalize(path).map_err(|_| invalid_extra_ca())?;
                check_ca_file(fs::metadata(&path).map_err(|_| invalid_extra_ca())?)?;
                Ok(path)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            http_proxy,
            https_proxy,
            no_proxy,
            use_env_proxy,
            extra_ca_cert_paths,
        })
    }

    pub fn from_env() -> Result<Self, EngineError> {
        Self::from_environment(|name| env::var_os(name))
    }

    fn from_environment(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, EngineError> {
        let inherit = get("ATHENA_USE_ENV_PROXY").as_deref() == Some(OsStr::new("1"));
        let read = |name, system: &[&str]| {
            get(name)
                .or_else(|| {
                    if inherit {
                        system.iter().find_map(|key| get(key))
                    } else {
                        None
                    }
                })
                .map(|value| value.into_string().map_err(|_| invalid_network()))
                .transpose()
        };
        let http_system: &[&str] = if inherit && get("REQUEST_METHOD").is_some() {
            &["http_proxy", "ALL_PROXY", "all_proxy"]
        } else {
            &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        };
        let http = read("ATHENA_HTTP_PROXY", http_system)?;
        let https = read(
            "ATHENA_HTTPS_PROXY",
            &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"],
        )?;
        let no_proxy = read("ATHENA_NO_PROXY", &["NO_PROXY", "no_proxy"])?;
        let ca = get("ATHENA_EXTRA_CA_CERTS").unwrap_or_default();
        let paths = if ca.is_empty() {
            Vec::new()
        } else {
            env::split_paths(&ca).collect()
        };
        let mut policy = Self::new(
            http.as_deref(),
            https.as_deref(),
            no_proxy.as_deref(),
            paths,
        )?;
        policy.use_env_proxy |= inherit;
        Ok(policy)
    }

    pub fn http_proxy(&self) -> Option<&ProxyConfig> {
        self.http_proxy.as_ref()
    }

    pub fn https_proxy(&self) -> Option<&ProxyConfig> {
        self.https_proxy.as_ref()
    }

    pub fn proxy_for(&self, url: &Url) -> Option<&ProxyConfig> {
        let proxy = match url.scheme() {
            "http" => self.http_proxy()?,
            "https" => self.https_proxy()?,
            _ => return None,
        };
        let host = url.host_str()?.trim_end_matches('.');
        let address = ip(host);
        if is_loopback_host(host)
            || self.no_proxy.iter().any(|rule| match rule {
                Bypass::All => true,
                Bypass::Address(expected) => address == Some(*expected),
                Bypass::Network(net) => address.is_some_and(|ip| net.contains(&ip)),
                Bypass::Domain(domain) => domain_matches(host, domain),
            })
        {
            None
        } else {
            Some(proxy)
        }
    }

    pub fn use_env_proxy(&self) -> bool {
        self.use_env_proxy
    }

    pub fn extra_ca_cert_paths(&self) -> &[PathBuf] {
        &self.extra_ca_cert_paths
    }
}

fn ip(host: &str) -> Option<IpAddr> {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .ok()
}

pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    ip(host).is_some_and(|addr| addr.to_canonical().is_loopback())
        || domain_matches(&host.to_ascii_lowercase(), "localhost")
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn check_ca_file(metadata: fs::Metadata) -> Result<(), EngineError> {
    if !metadata.is_file() || !(1..=MAX_CA_BYTES).contains(&metadata.len()) {
        return Err(invalid_extra_ca());
    }
    Ok(())
}

pub fn read_extra_ca_cert(path: &Path) -> Result<Vec<u8>, EngineError> {
    check_ca_file(fs::metadata(path).map_err(|_| invalid_extra_ca())?)?;
    let file = File::open(path).map_err(|_| invalid_extra_ca())?;
    check_ca_file(file.metadata().map_err(|_| invalid_extra_ca())?)?;
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_CA_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid_extra_ca())?;
    let metadata = file.metadata().map_err(|_| invalid_extra_ca())?;
    if bytes.is_empty() || bytes.len() as u64 != metadata.len() {
        return Err(invalid_extra_ca());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_settings_override_opt_in_environment() {
        let inherited = |name: &str| match name {
            "HTTP_PROXY" => Some("http://environment.example".into()),
            "ALL_PROXY" => Some("https://fallback.example".into()),
            "NO_PROXY" => Some("environment-bypass.example".into()),
            _ => None,
        };
        let target = Url::parse("http://public.example").unwrap();
        let direct = NetworkPolicy::from_environment(inherited).unwrap();
        assert!(!direct.use_env_proxy());
        assert!(direct.proxy_for(&target).is_none());
        let policy = NetworkPolicy::from_environment(|name| match name {
            "ATHENA_USE_ENV_PROXY" => Some("1".into()),
            "ATHENA_HTTP_PROXY" => Some("http://explicit.example:3128".into()),
            "ATHENA_NO_PROXY" => Some(".local.example,198.51.100.0/24".into()),
            _ => inherited(name),
        })
        .unwrap();
        assert!(policy.use_env_proxy());
        assert_eq!(
            policy.proxy_for(&target).unwrap().address().host_str(),
            Some("explicit.example")
        );
        assert_eq!(
            policy.https_proxy().unwrap().address().host_str(),
            Some("fallback.example")
        );
        for url in [
            "http://localhost./",
            "http://test.localhost/",
            "http://127.31.9.4/",
            "https://[::1]/",
            "https://[::ffff:127.0.0.2]/",
            "http://www.local.example/",
            "https://198.51.100.12/",
        ] {
            assert!(
                policy.proxy_for(&Url::parse(url).unwrap()).is_none(),
                "{url}"
            );
        }
        assert!(policy
            .proxy_for(&Url::parse("https://otherlocal.example/").unwrap())
            .is_some());
    }

    #[test]
    fn proxy_challenge_parser_distinguishes_schemes_from_parameters() {
        for value in [
            "Basic realm=\"sample\", nTlM token",
            "Negotiate",
            "Kerberos",
        ] {
            assert!(detect_unsupported_proxy_auth(407, &[value]).is_some());
        }
        for value in [
            "Basic realm=\"test, NTLM\"",
            "Basic realm=test, NTLM = test",
        ] {
            assert!(detect_unsupported_proxy_auth(407, &[value]).is_none());
        }
        assert!(detect_unsupported_proxy_auth(401, &["Negotiate"]).is_none());
    }

    #[test]
    fn proxy_credentials_are_validated_decoded_and_redacted() {
        let proxy = ProxyConfig::parse("https://alice:mock%40pass@proxy.example:3128").unwrap();
        assert_eq!(proxy.basic_auth(), Some(("alice", "mock@pass")));
        let debug = format!("{proxy:?}");
        for value in ["alice", "mock", "proxy.example"] {
            assert!(!debug.contains(value));
        }
        assert_eq!(proxy.address().as_str(), "https://proxy.example:3128/");
        for value in [
            "http://alice%3Abob:mock@proxy.example",
            "http://alice:mock%0D@proxy.example",
            "http://alice:mock%ZZ@proxy.example",
            "http://:mock@proxy.example",
            "http:///proxy.example",
            "http://proxy.example/path",
        ] {
            let err = ProxyConfig::parse(value).unwrap_err();
            assert_eq!(err.code, "invalid_network_config");
            assert!(!format!("{err:?}").contains("mock"));
        }
        for value in ["negotiate", "Kerberos", "NTLM", "http+SPNEGO"] {
            let err = ProxyConfig::parse(&format!("{value}://proxy.example")).unwrap_err();
            assert_eq!(err.code, "proxy_auth_unsupported");
        }
    }
}
