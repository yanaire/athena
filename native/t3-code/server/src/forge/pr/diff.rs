//! HTTP diff slices use the same project, repository and account checks as
//! the PR actions. Never pass a requested filename to an external command.
use super::*;
use std::fmt::Write;

const PAGE: usize = 30;
const FULL: usize = 8 * 1024 * 1024;
const FILE: usize = 32 * 1024 * 1024;

fn quote(path: &str) -> String {
    if !path
        .bytes()
        .any(|c| c.is_ascii_control() || matches!(c, b'"' | b'\\'))
    {
        return path.into();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => {
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
fn unquote(path: &str) -> Option<String> {
    let path = path.trim_end_matches(['\t', '\r']);
    if !path.starts_with('"') {
        return Some(path.into());
    }
    let mut raw = path.strip_prefix('"')?.strip_suffix('"')?.bytes();
    let mut out = vec![];
    while let Some(c) = raw.next() {
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let ch = match raw.next()? {
            b'a' => 7,
            b'b' => 8,
            b't' => 9,
            b'n' => 10,
            b'v' => 11,
            b'f' => 12,
            b'r' => 13,
            b'"' => b'"',
            b'\\' => b'\\',
            a @ b'0'..=b'3' => {
                let mut digit = || raw.next()?.checked_sub(b'0').filter(|d| *d < 8);
                ((a - b'0') << 6) | (digit()? << 3) | digit()?
            }
            _ => return None,
        };
        out.push(ch);
    }
    String::from_utf8(out).ok()
}
fn matches_file(section: &str, path: &str) -> bool {
    let mut old = None;
    for line in section.lines().take_while(|line| !line.starts_with("@@")) {
        if let Some(file) = line.strip_prefix("rename to ") {
            return unquote(file).as_deref() == Some(path);
        }
        if let Some(file) = line.strip_prefix("--- ") {
            old = unquote(file);
        }
        if let Some(file) = line.strip_prefix("+++ ") {
            let current = unquote(file);
            return if current.as_deref() == Some("/dev/null") {
                old.as_deref().and_then(|p| p.strip_prefix("a/")) == Some(path)
            } else {
                current.as_deref().and_then(|p| p.strip_prefix("b/")) == Some(path)
            };
        }
    }
    // Binary and mode-only diffs can lack both file headers.
    section.lines().next()
        == Some(&format!(
            "diff --git {} {}",
            quote(&format!("a/{path}")),
            quote(&format!("b/{path}"))
        ))
}
fn single<'a>(patch: &'a str, path: &str) -> Option<&'a str> {
    let mut prev = None;
    for start in patch
        .match_indices("diff --git ")
        .filter_map(|(at, _)| (at == 0 || patch.as_bytes()[at - 1] == b'\n').then_some(at))
        .chain(std::iter::once(patch.len()))
    {
        if let Some(last) = prev
            && matches_file(&patch[last..start], path)
        {
            return Some(&patch[last..start]);
        }
        prev = Some(start);
    }
    None
}

fn assemble(files: &[Value], more: Option<usize>) -> Result<Value> {
    let mut patch = String::new();
    let mut omitted = Vec::new();
    for row in files {
        let kind = s(row, "changeType");
        let old = s(row, "previousPath");
        let path = s(row, "path");
        let a = quote(&format!("a/{old}"));
        let b = quote(&format!("b/{path}"));
        let hunks = s(row, "patch");
        writeln!(patch, "diff --git {a} {b}")?;
        match kind {
            "new" => patch.push_str("new file mode 100644\n"),
            "deleted" => patch.push_str("deleted file mode 100644\n"),
            "rename-pure" | "rename-changed" => writeln!(
                patch,
                "similarity index {}%\nrename from {}\nrename to {}",
                if kind == "rename-pure" { 100 } else { 0 },
                quote(old),
                quote(path)
            )?,
            _ => {}
        }
        writeln!(
            patch,
            "--- {}\n+++ {}",
            if kind == "new" { "/dev/null" } else { &a },
            if kind == "deleted" { "/dev/null" } else { &b }
        )?;
        if hunks.is_empty() || hunks.len() > FULL || patch.len().saturating_add(hunks.len()) > FULL
        {
            if !hunks.is_empty()
                || kind == "change"
                || count(row, "additions") > 0
                || count(row, "deletions") > 0
            {
                omitted.push(picked(row, &["path", "additions", "deletions"]));
            }
        } else {
            patch.push_str(hunks);
            if !hunks.ends_with('\n') {
                patch.push('\n');
            }
        }
    }
    let mut reply = json!({"patch":patch,"truncated":!omitted.is_empty(),"nextCursor":more.map(|page|page.to_string())});
    if !omitted.is_empty() {
        reply["omittedFileStats"] = Value::Array(omitted);
    }
    Ok(reply)
}
fn read_raw(route: &Route, n: u64, commit: Option<&str>, limit: usize) -> Result<String> {
    let url = match (route.api.remote.provider.as_str(), commit) {
        ("github", None) => route.path(n),
        ("github", Some(sha)) => format!("commits/{sha}"),
        ("gitlab", None) => format!("merge_requests/{n}/raw_diffs"),
        ("bitbucket", None) => format!("pullrequests/{n}/diff"),
        ("bitbucket", Some(sha)) => format!("diff/{sha}"),
        ("forgejo", None) => format!("pulls/{n}.diff"),
        ("forgejo", Some(sha)) => format!("git/commits/{sha}.diff"),
        _ => bail!("No raw diff available"),
    };
    let body = route.api.patch(&url, limit)?;
    let patch = String::from_utf8_lossy(&body);
    ensure!(
        patch.trim().is_empty() || patch.starts_with("diff --git "),
        "No unified patch returned"
    );
    Ok(patch.into_owned())
}

impl Host {
    pub(crate) fn pull_diff(&self, input: &Value) -> Result<Value> {
        let route = self.route(input)?;
        let n = positive(&input["number"])?;
        ensure!(is_supported(&route), "Pull requests unavailable");
        let commit = input
            .get("commit")
            .map(|_| required(input, "commit"))
            .transpose()?;
        if commit.is_some() {
            files::revisions(&route, n, commit)?;
        }
        let path = input
            .get("path")
            .map(|_| required(input, "path"))
            .transpose()?;
        if let Some(file) = path {
            crate::files::relative(file)?;
        }
        let cursor = if path.is_some() {
            None
        } else {
            input
                .get("cursor")
                .map(|_| required(input, "cursor"))
                .transpose()?
        };
        let page = cursor
            .unwrap_or("1")
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1000).contains(n))
            .context("Invalid diff page")?;
        let mut readable = commit.is_some() && route.is("github");
        if cursor.is_none() && (commit.is_none() || path.is_some() || !route.is("github")) {
            let full = read_raw(&route, n, commit, FILE);
            readable = route.is("github") && full.is_ok();
            if let Ok(patch) = full
                && (path.is_some() || patch.len() <= FULL)
            {
                let result = if let Some(file) = path {
                    single(&patch, file).context("File not found in diff")?
                } else {
                    &patch
                };
                return Ok(json!({"patch":result,"truncated":false,"nextCursor":null}));
            }
            if path.is_some() && !route.is("gitlab") {
                bail!("Cannot load this file's diff");
            }
            ensure!(
                !route.is("bitbucket") && !route.is("forgejo"),
                "No unified diff available"
            );
        }
        let query = format!("per_page={PAGE}&page={page}");
        let resource = match (route.api.remote.provider.as_str(), commit) {
            ("gitlab", Some(sha)) => format!("repository/commits/{sha}/diff"),
            ("gitlab", None) => format!("merge_requests/{n}/diffs"),
            ("github", Some(sha)) => format!("commits/{sha}"),
            (_, None) => format!("pulls/{n}/files"),
            _ => bail!("No commit diff available"),
        };
        let response = route.api.repo(&format!("{resource}?{query}"))?;
        let rows = response
            .as_array()
            .or_else(|| response["files"].as_array())
            .context("Missing file list")?;
        let mut files = files::normalize(rows);
        if let Some(file) = path {
            files.retain(|v| v["path"] == file);
            ensure!(!files.is_empty(), "File not found in diff");
        }
        let next = (path.is_none() && rows.len() >= PAGE && page < 1000).then_some(page + 1);
        let mut reply = assemble(&files, next)?;
        if page == 1 && readable {
            reply["withheldFilesReadable"] = json!(true);
        }
        Ok(reply)
    }
}
