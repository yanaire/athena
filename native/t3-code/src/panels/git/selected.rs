//! Select only a whole, verifiable section of the native --no-renames preview.
//! Never split a header on " b/": this can be part of a legitimate path.
use super::*;
use folds::patch;

fn label(side: char, path: &str) -> String {
    // Native Git uses core.quotePath=false. Non-ASCII and spaces remain
    // literal, but Git still C-quotes controls, double quotes and backslashes.
    if !path
        .bytes()
        .any(|b| b.is_ascii_control() || matches!(b, b'"' | b'\\'))
    {
        return format!("{side}/{path}");
    }
    let mut name = format!("\"{side}/");
    for c in path.chars() {
        match c {
            '\x07' => name.push_str("\\a"),
            '\x08' => name.push_str("\\b"),
            '\t' => name.push_str("\\t"),
            '\n' => name.push_str("\\n"),
            '\x0b' => name.push_str("\\v"),
            '\x0c' => name.push_str("\\f"),
            '\r' => name.push_str("\\r"),
            '"' => name.push_str("\\\""),
            '\\' => name.push_str("\\\\"),
            c if c.is_ascii_control() => name.push_str(&format!("\\{:03o}", c as u8)),
            _ => name.push(c),
        }
    }
    name.push('"');
    name
}

pub(super) fn lines<'a>(
    data: &'a Value,
    r: &Review,
    root: &str,
) -> Option<(Vec<&'a str>, u64, u64)> {
    let [source] = rows(data, "sources") else {
        return None;
    };
    if s(data, "cwd").is_empty()
        || s(data, "cwd") != root
        || data.get("incomplete").is_some_and(|v| v != false)
        || !match (r.tab, s(source, "kind")) {
            (0, "working-tree") | (1, "branch-range") => true,
            (2, "commit") => !r.selected_sha.is_empty() && source["headRef"] == r.selected_sha,
            _ => false,
        }
    {
        return None;
    }
    section(source, &r.file)
}

fn section<'a>(source: &'a Value, path: &str) -> Option<(Vec<&'a str>, u64, u64)> {
    let raw = s(source, "diff");
    if source["truncated"] != false
        || source["patchesDeferred"] != false
        || !raw.ends_with('\n')
        || path.contains('\0')
        || path.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return None;
    }
    let mut matches = rows(source, "files").iter().filter(|f| f["path"] == path);
    let file = matches.next()?;
    if matches.next().is_some() || !file["previousPath"].is_null() {
        return None;
    }
    let added = file["additions"].as_u64()?;
    let removed = file["deletions"].as_u64()?;
    let kind = s(file, "changeType");
    let left = label('a', path);
    let right = label('b', path);
    let header = format!("diff --git {left} {right}");
    let mut selected = false;
    let mut lines = Vec::new();
    for line in raw.lines() {
        if line.starts_with("diff --git ") {
            selected = line == header;
            if selected && !lines.is_empty() {
                return None;
            }
        }
        if selected {
            lines.push(line);
        }
    }
    let body = lines.get(1..)?;
    let old = if kind == "new" { "/dev/null" } else { &left };
    let new = if kind == "deleted" {
        "/dev/null"
    } else {
        &right
    };
    let valid = if added == 0 && removed == 0 {
        patch::summary(body, kind, old, new)
    } else {
        patch::check(body, kind, added, removed, |a, b| {
            a.strip_suffix('\t').unwrap_or(a) == old && b.strip_suffix('\t').unwrap_or(b) == new
        })
    };
    valid.then_some((lines, added, removed))
}

#[cfg(test)]
mod tests;
