use std::collections::HashSet;

/// A caller's explicit selection uses the same boundaries as the legacy host.
pub(super) fn mentions(prompt: &str) -> Vec<&str> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut code = 0;
    let mut chars = prompt.char_indices().peekable();
    let mut previous = ' ';
    while let Some((offset, ch)) = chars.next() {
        if ch == '`' {
            let mut count = 1;
            while chars.next_if(|(_, c)| *c == '`').is_some() {
                count += 1;
            }
            if code == count {
                code = 0;
            } else if code == 0 {
                code = count;
            }
        } else if ch == '$' && code == 0 && (previous.is_whitespace() || previous == '(') {
            let tail = &prompt[offset + 1..];
            let end = tail
                .bytes()
                .take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-/".contains(b))
                .count();
            let id = &tail[..end];
            if tail[end..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || "),.!?;:]".contains(c))
                && valid_id(id)
                && seen.insert(id)
            {
                ids.push(id);
            }
        }
        previous = ch;
    }
    ids
}

fn valid_id(id: &str) -> bool {
    id.split('/').count() <= 2
        && id.split('/').all(|part| {
            part.len() <= 64 && part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_explicit_mentions_and_ignores_code_and_prices() {
        assert_eq!(
            mentions("($athena-data-quality), $lab/plan! `$inline`\n```text\n$code\n```\n$25 foo$wrong \\$escaped $bad/value/x $lab/plan $next"),
            ["athena-data-quality", "lab/plan", "next"]
        );
    }
}
