//! Local draft syntax from composerTrigger.ts, markdownLinks.ts and composer-logic.ts.
//! No file access or MIME/attachment conversion.
use std::ops::Range;

pub(super) struct Trigger<'a> {
    pub query: &'a str,
    range: Range<usize>,
}

pub(super) fn whitespace(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

pub(super) fn detect(text: &str, caret: usize) -> Option<Trigger<'_>> {
    // egui counts Unicode scalars; never use a byte/UTF-16 offset as its caret.
    let end = match text.char_indices().nth(caret) {
        Some((i, _)) => i,
        None if caret == text.chars().count() => text.len(),
        None => return None,
    };
    let left = &text[..end];
    let token = left.rsplit(whitespace).next()?;
    Some(Trigger {
        query: token.strip_prefix('@')?,
        range: left.len() - token.len()..end,
    })
}

impl Trigger<'_> {
    pub(super) fn bounded(&self) -> &str {
        let mut units = 0;
        for (offset, c) in self.query.char_indices() {
            units += c.len_utf16();
            if units > 256 {
                return &self.query[..offset];
            }
        }
        self.query
    }

    pub(super) fn replacement(self, text: &str, path: &str) -> (Range<usize>, String, usize) {
        let start = self.range.start;
        let end = self.range.end + usize::from(text[self.range.end..].starts_with(' '));
        let replacement = format!("{} ", link(path));
        let caret = text[..start].chars().count() + replacement.chars().count();
        (start..end, replacement, caret)
    }
}

// The native search contract returns slash-normalized workspace-relative paths.
// Never interpret external destinations, embedded line positions or elided IDs.
pub(super) fn safe(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains([':', '\\'])
        && !path.chars().any(|c| {
            c.is_control()
                || matches!(c,
            '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' |
            '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        && path.split('/').all(|s| {
            !s.is_empty()
                && !matches!(s, "…" | "~")
                && s.trim() == s
                && !s.bytes().all(|b| b == b'.')
        })
}

fn recognized(path: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '\u{300}'..='\u{36f}');
    let name = |c: char| word(c) || " .$+()[]".contains(c);
    if path.contains('/') {
        return path.chars().all(|c| name(c) || matches!(c, '@' | '/'));
    }
    path.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && !stem.ends_with(' ')
            && stem.chars().all(name)
            && !ext.is_empty()
            && ext.chars().all(word)
    }) || matches!(
        path,
        "Makefile"
            | "makefile"
            | "GNUmakefile"
            | "Dockerfile"
            | "Containerfile"
            | "Justfile"
            | "justfile"
            | "Rakefile"
            | "Gemfile"
            | "Procfile"
            | "Brewfile"
            | "Caddyfile"
            | "Vagrantfile"
            | "Jenkinsfile"
            | "Podfile"
            | "Fastfile"
            | "BUILD"
            | "WORKSPACE"
            | "LICENSE"
            | "LICENCE"
            | "COPYING"
            | "NOTICE"
            | "AUTHORS"
            | "CONTRIBUTORS"
            | "CHANGELOG"
            | "README"
            | "CODEOWNERS"
    )
}

pub(super) fn link(path: &str) -> String {
    let mut out = String::from("[");
    for c in path.rsplit('/').next().unwrap_or_default().chars() {
        match c {
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            '\\' | '*' | '_' | '~' | '&' | '\x60' | '<' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push_str(if recognized(path) { "](" } else { "](./" });
    const HEX: &[u8] = b"0123456789ABCDEF";
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b";,/=+$@-_.!~*'".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(HEX[usize::from(byte >> 4)] as char);
            out.push(HEX[usize::from(byte & 15)] as char);
        }
    }
    out.push(')');
    out
}

// The composer recognizes a file token only before whitespace. Compare
// the terminal literal with our own serializer; never resolve a path, open
// a link, or reinterpret percent-escapes from recalled text.
pub(super) fn terminal_file(text: &str) -> bool {
    if text.len() > 8192 {
        return false;
    }
    let Some(token) = text.rsplit(whitespace).next() else {
        return false;
    };
    let prefix = &text[..text.len() - token.len()];
    if prefix.contains(['[', ']', '\x60', '\r', '\n', '\\', '<', '>'])
        || prefix.starts_with(['#', '~'])
    {
        return false;
    }
    let simple = |path: &str| {
        safe(path)
            && path.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '가'..='힣')
            })
            && path
                .rsplit('/')
                .next()
                .and_then(|name| name.rsplit_once('.'))
                .is_some_and(|(stem, ext)| {
                    !stem.is_empty()
                        && !ext.is_empty()
                        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
                })
    };
    if let Some(path) = token.strip_prefix('@') {
        return simple(path);
    }
    // Accept balanced emphasis and sentence punctuation from
    // composerInlineTokens.ts. Leave the delimiters in the draft.
    let wrap = ["~~", "**", "*"]
        .into_iter()
        .find(|s| token.starts_with(s))
        .unwrap_or("");
    let source = &token[wrap.len()..];
    let Some((label, rest)) = source.strip_prefix('[').and_then(|s| s.split_once("](")) else {
        return false;
    };
    let Some((target, tail)) = rest.split_once(')') else {
        return false;
    };
    if label.is_empty()
        || label.len() > 512
        || !tail
            .strip_prefix(wrap)
            .is_some_and(|s| s.chars().all(|c| ".,!?;:)".contains(c)))
    {
        return false;
    }
    // A Hangul basename can be percent-encoded in the destination.
    // Compare its encoded spelling instead of decoding arbitrary input.
    let parent = target
        .rsplit_once('/')
        .map_or("", |(p, _)| &target[..p.len() + 1]);
    let candidate = format!("{parent}{}", label.replace("\\_", "_"));
    simple(&candidate) && source[..source.len() - tail.len()] == link(&candidate)
}
