fn ascii_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    input
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))?;
    input.get(prefix.len()..)
}

fn labeled_credential(rest: &str) -> Option<(usize, usize)> {
    const LABELS: &[&str] = &[
        "authorization",
        "password",
        "passwd",
        "api_key",
        "api-key",
        "apikey",
        "access_token",
        "accesstoken",
        "refresh_token",
        "refreshtoken",
        "client_secret",
        "clientsecret",
        "private_key",
        "privatekey",
        "token",
        "secret",
    ];
    for label in LABELS {
        let Some(tail) = ascii_prefix(rest, label) else {
            continue;
        };
        let tail = tail
            .strip_prefix(['"', '\''])
            .unwrap_or(tail)
            .trim_start_matches([' ', '\t']);
        let Some(tail) = tail.strip_prefix(['=', ':']) else {
            continue;
        };
        let mut value = tail.trim_start_matches([' ', '\t']);
        for scheme in ["bearer ", "basic ", "token ", "negotiate "] {
            if let Some(credential) = ascii_prefix(value, scheme) {
                value = credential;
                break;
            }
        }
        let start = rest.len() - value.len();
        let length = match value.as_bytes().first() {
            Some(quote @ (b'"' | b'\'')) => {
                let mut escaped = false;
                value
                    .as_bytes()
                    .iter()
                    .enumerate()
                    .skip(1)
                    .find_map(|(i, byte)| {
                        if *byte == b'\n' || *byte == b'\r' {
                            return Some(i);
                        }
                        if escaped {
                            escaped = false;
                            return None;
                        }
                        if *byte == b'\\' {
                            escaped = true;
                            return None;
                        }
                        (*byte == *quote).then_some(i + 1)
                    })
                    .unwrap_or(value.len())
            }
            _ => value
                .split(|c: char| c.is_whitespace() || "&,;}]".contains(c))
                .next()
                .unwrap_or_default()
                .trim_end_matches('.')
                .len(),
        };
        if length != 0 {
            return Some((start, length));
        }
    }
    None
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-_.~/+=".contains(&byte)
}

// Credential metadata is never imported. Recognizable tokens in otherwise
// public text are also replaced; the original bytes stay in the private backup.
pub(in crate::migration) fn redact_credentials(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut offset = 0;
    let bytes = text.as_bytes();
    while offset < bytes.len() {
        let rest = &text[offset..];
        if let Some(size) = private_pem(rest) {
            output.push_str("[redacted credential]");
            offset += size;
            continue;
        }
        let boundary = offset == 0 || !bytes[offset - 1].is_ascii_alphanumeric();
        if let Some((start, end)) = boundary.then(|| url_userinfo(rest)).flatten() {
            output.push_str(&rest[..start]);
            output.push_str("[redacted credential]");
            offset += end;
            continue;
        }
        if let Some((start, length)) = boundary.then(|| labeled_credential(rest)).flatten() {
            output.push_str(&rest[..start]);
            output.push_str("[redacted credential]");
            offset += start + length;
            continue;
        }
        let prefixed = boundary
            && [
                "sk-",
                "ghp_",
                "gho_",
                "github_pat_",
                "xoxb-",
                "xoxp-",
                "AIza",
                "AKIA",
            ]
            .iter()
            .any(|prefix| rest.starts_with(prefix));
        if prefixed {
            let length = rest.bytes().take_while(|byte| token_byte(*byte)).count();
            let length = rest[..length].trim_end_matches('.').len();
            if length >= 16 {
                output.push_str("[redacted credential]");
                offset += length;
                continue;
            }
        }
        if boundary
            && rest
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer "))
        {
            let token = &rest[7..];
            let length = token.bytes().take_while(|byte| token_byte(*byte)).count();
            let length = token[..length].trim_end_matches('.').len();
            if length >= 8 {
                output.push_str(&rest[..7]);
                output.push_str("[redacted credential]");
                offset += 7 + length;
                continue;
            }
        }
        let next = rest.chars().next().expect("offset is within the text");
        output.push(next);
        offset += next.len_utf8();
    }
    output
}

fn url_userinfo(value: &str) -> Option<(usize, usize)> {
    for scheme in [
        "https://",
        "http://",
        "ssh://",
        "postgresql://",
        "mongodb://",
    ] {
        let Some(rest) = ascii_prefix(value, scheme) else {
            continue;
        };
        let authority = rest
            .split(|c: char| c.is_whitespace() || "/?#".contains(c))
            .next()?;
        let (userinfo, _) = authority.rsplit_once('@')?;
        if userinfo.is_empty() {
            return None;
        }
        return Some((scheme.len(), scheme.len() + userinfo.len()));
    }
    None
}

fn private_pem(value: &str) -> Option<usize> {
    let suffix = value.strip_prefix("-----BEGIN ")?;
    let (label, body) = suffix.split_once("-----")?;
    if label.len() > 32
        || !label.ends_with("PRIVATE KEY")
        || !label.bytes().all(|b| b.is_ascii_uppercase() || b == b' ')
    {
        return None;
    }
    let end = format!("-----END {label}-----");
    Some(body.find(&end).map_or(value.len(), |end_start| {
        value.len() - body.len() + end_start + end.len()
    }))
}
