//! Only the plain Git text format is eligible. Binary, renamed, combined,
//! mode-only and incomplete patches keep the old, always-visible viewer.
fn count(s: &str, sign: char) -> Option<u64> {
    let range = s.strip_prefix(sign)?;
    let (start, len) = range.split_once(',').unwrap_or((range, "1"));
    let start = start.parse::<u64>().ok()?;
    let len = len.parse::<u64>().ok()?;
    start.checked_add(len)?;
    (start > 0 || len == 0).then_some(len)
}

fn hunk(s: &str) -> Option<(u64, u64)> {
    let mut parts = s.strip_prefix("@@ ")?.split(' ');
    let old = count(parts.next()?, '-')?;
    let new = count(parts.next()?, '+')?;
    (parts.next()? == "@@").then_some((old, new))
}

fn file_name(s: &str, prefix: &str, path: &str, missing: bool) -> bool {
    if missing {
        return s == "/dev/null";
    }
    s.strip_prefix(prefix)
        .and_then(|s| s.strip_prefix(path))
        .is_some_and(|tail| matches!(tail, "" | "\t"))
}

fn mode(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| matches!(b, b'0'..=b'7'))
}

fn index(s: &str) -> bool {
    let mut words = s.split(' ');
    let Some((a, b)) = words.next().and_then(|s| s.split_once("..")) else {
        return false;
    };
    [a, b]
        .iter()
        .all(|s| (4..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        && words.next().is_none_or(mode)
        && words.next().is_none()
}

pub(super) fn valid(lines: &[&str], path: &str, kind: &str, added: u64, removed: u64) -> bool {
    check(lines, kind, added, removed, |old, new| {
        file_name(old, "a/", path, kind == "new") && file_name(new, "b/", path, kind == "deleted")
    })
}

// A mode-only, empty or binary file need not have a hunk. Keep this
// separate from the text-only validator used for folding All files.
pub(in super::super) fn summary(lines: &[&str], kind: &str, old: &str, new: &str) -> bool {
    let mut it = lines.iter().copied().peekable();
    let paired = match kind {
        "new" => it
            .next()
            .and_then(|line| line.strip_prefix("new file mode "))
            .is_some_and(mode),
        "deleted" => it
            .next()
            .and_then(|line| line.strip_prefix("deleted file mode "))
            .is_some_and(mode),
        "change" => {
            if it.peek().is_some_and(|s| s.starts_with("old mode ")) {
                if !it
                    .next()
                    .and_then(|s| s.strip_prefix("old mode "))
                    .is_some_and(mode)
                    || !it
                        .next()
                        .and_then(|s| s.strip_prefix("new mode "))
                        .is_some_and(mode)
                {
                    return false;
                }
                if it.peek().is_none() {
                    return true;
                }
            }
            true
        }
        _ => false,
    };
    if !paired
        || !it
            .next()
            .and_then(|s| s.strip_prefix("index "))
            .is_some_and(index)
    {
        return false;
    }
    match it.next() {
        Some(binary) => {
            binary == format!("Binary files {old} and {new} differ") && it.next().is_none()
        }
        None => matches!(kind, "new" | "deleted"),
    }
}

pub(in super::super) fn check(
    lines: &[&str],
    kind: &str,
    added: u64,
    removed: u64,
    names: impl FnOnce(&str, &str) -> bool,
) -> bool {
    if !matches!(kind, "new" | "deleted" | "change") {
        return false;
    }
    let mut it = lines.iter().copied().peekable();
    if let Some(&line) = it.peek() {
        let prefix = match kind {
            "new" => "new file mode ",
            "deleted" => "deleted file mode ",
            _ => "old mode ",
        };
        if let Some(value) = line.strip_prefix(prefix) {
            if !mode(value) {
                return false;
            }
            it.next();
            if kind == "change"
                && !it
                    .next()
                    .and_then(|s| s.strip_prefix("new mode "))
                    .is_some_and(mode)
            {
                return false;
            }
        }
    }
    if let Some(text) = it.peek().and_then(|s| s.strip_prefix("index ")) {
        if !index(text) {
            return false;
        }
        it.next();
    }
    let (Some(old), Some(new)) = (
        it.next().and_then(|s| s.strip_prefix("--- ")),
        it.next().and_then(|s| s.strip_prefix("+++ ")),
    ) else {
        return false;
    };
    if !names(old, new) {
        return false;
    }
    // Hunk counts prevent grouping a cut-off body into a seemingly complete file.
    let (mut plus, mut minus) = (0, 0);
    let (mut old, mut new) = (0, 0);
    let mut marker = false;
    for line in it {
        if old == 0 && new == 0 && line.starts_with("@@ ") {
            let Some(range) = hunk(line) else {
                return false;
            };
            (old, new) = range;
            if old == 0 && new == 0 {
                return false;
            }
            marker = false;
            continue;
        }
        if marker && line == r"\ No newline at end of file" {
            marker = false;
            continue;
        }
        match line.as_bytes().first() {
            Some(b' ') if old > 0 && new > 0 => {
                old -= 1;
                new -= 1;
            }
            Some(b'+') if new > 0 => {
                new -= 1;
                plus += 1;
            }
            Some(b'-') if old > 0 => {
                old -= 1;
                minus += 1;
            }
            _ => return false,
        }
        marker = true;
    }
    old == 0 && new == 0 && plus == added && minus == removed && (plus > 0 || minus > 0)
}
